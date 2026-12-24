//! The graphics card's side: one device, the tree on it, and the four steps of a frame (`window.wgsl`). The picture is
//! read back, so each app draws it as it draws any other bitmap.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use wgpu::util::{BufferInitDescriptor, DeviceExt};

use crate::sky::{self, Grade, Moment, Pane, Sizes};
use crate::tree::{Tree, LEAF, WOOD};

/// A slab's tile of the tree's picture, in pixels.
pub const TILE: u32 = 1024;
const ATLAS: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const LIGHT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const OUT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

/// The card failed or did not answer; it is not asked again.
#[derive(Debug)]
pub struct Broken;

/// The textures of one frame size.
struct Sheet {
    sizes: Sizes,
    /// The light, each level half the one before, and each level as the next one's source.
    levels: Vec<(wgpu::TextureView, wgpu::BindGroup)>,
    whole: wgpu::BindGroup,
    out: wgpu::Texture,
    back: wgpu::Buffer,
}

pub struct Gpu {
    pub adapter: String,
    device: wgpu::Device,
    queue: wgpu::Queue,
    broken: Arc<AtomicBool>,
    told: wgpu::Buffer,
    told_group: wgpu::BindGroup,
    pictures: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    leaves: (wgpu::RenderPipeline, wgpu::Buffer, u32),
    wood: (wgpu::RenderPipeline, wgpu::Buffer, u32),
    light: wgpu::RenderPipeline,
    halve: wgpu::RenderPipeline,
    glass: wgpu::RenderPipeline,
    atlas: (wgpu::TextureView, wgpu::BindGroup),
    tree: ([f32; 3], [f32; 3]),
    /// A few sizes in turn: moving, still, another screen.
    sheets: Vec<Sheet>,
}

fn backends() -> Vec<wgpu::Backends> {
    if cfg!(windows) {
        vec![wgpu::Backends::VULKAN, wgpu::Backends::DX12]
    } else if cfg!(target_os = "macos") {
        vec![wgpu::Backends::METAL]
    } else {
        vec![wgpu::Backends::GL]
    }
}

impl Gpu {
    /// `software`: take a processor that only pretends to be a graphics card too (for checks; far too slow for a panel).
    pub fn new(software: bool) -> Option<Self> {
        let adapter = backends().into_iter().find_map(|b| {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = b;
            let options = wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() };
            let adapter = pollster::block_on(wgpu::Instance::new(desc).request_adapter(&options)).ok()?;
            (software || adapter.get_info().device_type != wgpu::DeviceType::Cpu).then_some(adapter)
        })?;
        let info = adapter.get_info();
        let limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
        let desc = wgpu::DeviceDescriptor { label: Some("livae light"), required_limits: limits, memory_hints: wgpu::MemoryHints::MemoryUsage, ..Default::default() };
        let (device, queue) = pollster::block_on(adapter.request_device(&desc)).ok()?;
        let broken = Arc::new(AtomicBool::new(false));
        let (on_error, on_lost) = (broken.clone(), broken.clone());
        device.on_uncaptured_error(Arc::new(move |e| {
            eprintln!("livae: light: {e}");
            on_error.store(true, Ordering::SeqCst);
        }));
        device.set_device_lost_callback(move |_, _| on_lost.store(true, Ordering::SeqCst));

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("window"), source: wgpu::ShaderSource::Wgsl(include_str!("window.wgsl").into()) });
        let uniform = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let pictures = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: groups, immediate_size: 0 });
        let (plain, sampled) = (layout(&[Some(&uniform)]), layout(&[Some(&uniform), Some(&pictures)]));
        // What a leaf or a branch lets through multiplies what lies behind it.
        let through = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add };
        let pipeline = |vs: &str, fs: &str, format, layout: &wgpu::PipelineLayout, floats: Option<(usize, &[wgpu::VertexAttribute])>| {
            let buffers = floats.map(|(n, attributes)| wgpu::VertexBufferLayout { array_stride: 4 * n as u64, step_mode: wgpu::VertexStepMode::Instance, attributes });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some(vs), compilation_options: Default::default(), buffers: &buffers.map(Some).into_iter().collect::<Vec<_>>() },
                primitive: wgpu::PrimitiveState { topology: if floats.is_some() { wgpu::PrimitiveTopology::TriangleStrip } else { wgpu::PrimitiveTopology::TriangleList }, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: floats.map(|_| wgpu::BlendState { color: through, alpha: through }), write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let leaf = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32x4];
        let wood = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32x3];
        let tree = Tree::grown();
        let bytes = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let vertices = |v: &[f32]| device.create_buffer_init(&BufferInitDescriptor { label: Some("tree"), contents: &bytes(v), usage: wgpu::BufferUsages::VERTEX });
        let leaves = (pipeline("leaf_vs", "leaf_fs", ATLAS, &plain, Some((LEAF, &leaf))), vertices(&tree.leaves), (tree.leaves.len() / LEAF) as u32);
        let wood = (pipeline("wood_vs", "wood_fs", ATLAS, &plain, Some((WOOD, &wood))), vertices(&tree.wood), (tree.wood.len() / WOOD) as u32);
        let light = pipeline("full_vs", "light_fs", LIGHT, &sampled, None);
        let halve = pipeline("full_vs", "half_fs", LIGHT, &sampled, None);
        let glass = pipeline("full_vs", "glass_fs", OUT, &sampled, None);

        let told = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 4 * sky::UNIFORMS as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let told_group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &uniform, entries: &[wgpu::BindGroupEntry { binding: 0, resource: told.as_entire_binding() }] });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let atlas = texture(&device, (4 * TILE, 2 * TILE), 1, ATLAS, usage).create_view(&Default::default());
        let atlas_group = picture(&device, &pictures, &sampler, &atlas);
        Some(Self {
            adapter: format!("{} {:?}", info.name, info.backend),
            device,
            queue,
            broken,
            told,
            told_group,
            pictures,
            sampler,
            leaves,
            wood,
            light,
            halve,
            glass,
            atlas: (atlas, atlas_group),
            tree: (tree.min, tree.max),
            sheets: Vec::new(),
        })
    }

    fn sheet(&mut self, sizes: Sizes) -> usize {
        if let Some(i) = self.sheets.iter().position(|s| s.sizes == sizes) {
            return i;
        }
        if self.sheets.len() == 4 {
            self.sheets.remove(0);
        }
        let (w, h) = sizes.light;
        let count = (32 - w.max(h).leading_zeros()).min(8);
        let light = texture(&self.device, (w, h), count, LIGHT, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
        let levels = (0..count)
            .map(|i| {
                let view = light.create_view(&wgpu::TextureViewDescriptor { base_mip_level: i, mip_level_count: Some(1), ..Default::default() });
                let group = picture(&self.device, &self.pictures, &self.sampler, &view);
                (view, group)
            })
            .collect();
        let whole = picture(&self.device, &self.pictures, &self.sampler, &light.create_view(&Default::default()));
        let out = texture(&self.device, sizes.out, 1, OUT, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
        let size = row(sizes.out.0) as u64 * sizes.out.1 as u64;
        let back = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        self.sheets.push(Sheet { sizes, levels, whole, out, back });
        self.sheets.len() - 1
    }

    /// The light of `m` on `pane`, `width` points wide: opaque BGRA, rows from the top.
    pub fn draw(&mut self, pane: Pane, width: f64, m: &Moment, g: &Grade) -> Result<(Sizes, Vec<u8>), Broken> {
        let told = sky::uniforms(pane, width, m, g, self.tree);
        self.queue.write_buffer(&self.told, 0, &told.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>());
        let at = self.sheet(sky::sizes(pane, width, g));
        let sheet = &self.sheets[at];
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let mut step = |view: &wgpu::TextureView, f: &mut dyn FnMut(&mut wgpu::RenderPass)| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store } })],
                ..Default::default()
            });
            pass.set_bind_group(0, &self.told_group, &[]);
            f(&mut pass);
        };
        step(&self.atlas.0, &mut |pass| {
            for (i, (pipeline, buffer, count)) in [&self.wood, &self.leaves].into_iter().enumerate() {
                // A bare tree has no leaves to draw.
                if i == 1 && told[22] <= 0.0 {
                    continue;
                }
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..4, 0..*count);
            }
        });
        step(&sheet.levels[0].0, &mut |pass| {
            pass.set_pipeline(&self.light);
            pass.set_bind_group(1, &self.atlas.1, &[]);
            pass.draw(0..3, 0..1);
        });
        for pair in sheet.levels.windows(2) {
            step(&pair[1].0, &mut |pass| {
                pass.set_pipeline(&self.halve);
                pass.set_bind_group(1, &pair[0].1, &[]);
                pass.draw(0..3, 0..1);
            });
        }
        step(&sheet.out.create_view(&Default::default()), &mut |pass| {
            pass.set_pipeline(&self.glass);
            pass.set_bind_group(1, &sheet.whole, &[]);
            pass.draw(0..3, 0..1);
        });
        let (w, h) = sheet.sizes.out;
        encoder.copy_texture_to_buffer(
            sheet.out.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &sheet.back, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row(w)), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let mapped = Arc::new(AtomicBool::new(false));
        let done = mapped.clone();
        sheet.back.map_async(wgpu::MapMode::Read, .., move |r| done.store(r.is_ok(), Ordering::SeqCst));
        let limit = Duration::from_secs(if cfg!(any(windows, target_os = "macos")) { 2 } else { 120 });
        self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(limit) }).map_err(|_| Broken)?;
        if !mapped.load(Ordering::SeqCst) || self.broken.load(Ordering::SeqCst) {
            return Err(Broken);
        }
        let data = sheet.back.get_mapped_range(..).map_err(|_| Broken)?;
        let mut px = Vec::with_capacity(4 * w as usize * h as usize);
        for line in data.chunks(row(w) as usize) {
            px.extend_from_slice(&line[..4 * w as usize]);
        }
        drop(data);
        sheet.back.unmap();
        Ok((sheet.sizes, px))
    }
}

/// A row of the read-back buffer, in bytes.
fn row(w: u32) -> u32 {
    (4 * w).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

fn texture(device: &wgpu::Device, (width, height): (u32, u32), mip_level_count: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn picture(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, view: &wgpu::TextureView) -> wgpu::BindGroup {
    let entries = [wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) }];
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries })
}
