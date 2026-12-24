//! Liquid Glass on the PC, as close to the Mac's `NSGlassEffectView` as we can draw it.
//!
//! liquid-rust (github.com/al1h3n/liquid-rust, MIT or Apache-2.0, pinned in Cargo.toml) draws Apple's glass on the
//! GPU: the backdrop refracted through a squircle bevel with dispersion, frost, a lit rim. Here it draws each glass
//! window over the screen copy its panel takes as it opens. The picture is read back once per window size and
//! Direct2D draws it under the window's own content, with the Mac's black gradient over it, so text, rows and
//! icons stay as they are. The device is made once at startup on its own thread (Vulkan, else DX12; a real GPU
//! only); until it is ready, with the setting off, or when anything on the GPU fails, the panels keep the frosted
//! glass.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use liquid_rust::{Appearance, Frame, Glass, Material, Rect, Renderer, Scene, Shape};
use windows::core::w;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};

use crate::shell::Pixels;

/// GDI's byte order, read as sRGB: the screen copy goes in and the window's picture comes out without a swizzle.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

/// How a window's glass is shaded from top to bottom, as on the Mac (`Tint` in crates/livae-mac/src/glass.rs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tint {
    /// The search capsule: dark behind the text, clear at the bottom so the refraction and the lit edge show.
    Capsule,
    /// The results card: a steady dark tint, rows readable over a busy desktop.
    Card,
    /// Windows full of text (the clipboard list, the toast, the year, the journal): dark at the bottom too.
    Frosted,
}

impl Tint {
    /// (position from the top, black alpha at full darkness): the Mac's stops.
    pub fn stops(self) -> &'static [(f32, f32)] {
        match self {
            Tint::Capsule => &[(0.0, 0.88), (0.55, 0.62), (1.0, 0.0)],
            Tint::Card => &[(0.0, 0.90), (1.0, 0.80)],
            Tint::Frosted => &[(0.0, 0.92), (1.0, 0.72)],
        }
    }
}

/// A window's glass: its corner radius in DIPs (half its height or more is a capsule) and its tint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub radius: f32,
    pub tint: Tint,
}

impl Look {
    pub const fn new(radius: f32, tint: Tint) -> Self {
        Self { radius, tint }
    }

    /// The glass outline in a `w` x `h` box (any unit): the corner's extent along each edge and its superellipse
    /// exponent, exactly as liquid-rust draws it (Apple's continuous corners; a circle for a capsule).
    pub fn corner(self, w: f32, h: f32) -> (f32, f32) {
        let budget = w.min(h) / 2.0;
        if self.radius >= budget - 0.01 {
            (budget, 2.0)
        } else {
            liquid_rust::smooth_corner(self.radius, liquid_rust::IOS_SMOOTHING, budget)
        }
    }

    fn shape(self, w: f32, h: f32) -> Shape {
        if self.radius >= w.min(h) / 2.0 - 0.01 { Shape::Capsule } else { Shape::Rounded(self.radius) }
    }
}

/// The outline of a `look` glass in a `w` x `h` box grown by `grow` on every side, as points clockwise from the top
/// edge, `per_corner` points on each corner.
pub fn outline(look: Look, w: f32, h: f32, grow: f32, per_corner: usize) -> Vec<(f32, f32)> {
    let (extent, n) = look.corner(w, h);
    let r = extent + grow;
    let (x0, y0, x1, y1) = (-grow, -grow, w + grow, h + grow);
    // Corner centres, each with the quadrant its arc runs through (from the top edge, clockwise).
    let corners = [((x1 - r, y0 + r), (1.0, -1.0), false), ((x1 - r, y1 - r), (1.0, 1.0), true), ((x0 + r, y1 - r), (-1.0, 1.0), false), ((x0 + r, y0 + r), (-1.0, -1.0), true)];
    let mut pts = Vec::with_capacity(4 * (per_corner + 1));
    for ((cx, cy), (sx, sy), down) in corners {
        for i in 0..=per_corner {
            let t = i as f32 / per_corner as f32 * std::f32::consts::FRAC_PI_2;
            // |x/r|^n + |y/r|^n = 1, walked from the vertical edge to the horizontal one or back.
            let a = if down { t } else { std::f32::consts::FRAC_PI_2 - t };
            let (c, s) = (a.cos().max(0.0), a.sin().max(0.0));
            pts.push((cx + sx * r * c.powf(2.0 / n), cy + sy * r * s.powf(2.0 / n)));
        }
    }
    pts
}

/// Apple's Clear glass as liquid-rust ships it (Mateus, 08.11.2026: "The clear preset that liquid rust ships with
/// is actually the better one ... It's actually what liquid glass is like."). Text stays readable through the
/// Mac's black gradients drawn over it (`Tint::stops`), never through extra frost on the glass.
fn material(_tint: Tint) -> Material {
    Material::clear()
}

/// The system's settings, read at each render: Reduce Transparency (Transparency effects off), Increase Contrast
/// (a contrast theme) and Reduce Motion (Animation effects off).
fn appearance() -> Appearance {
    Appearance {
        dark: true,
        // Livae's text is light on every panel: the glass stays dark over light content too.
        adapt_to_content: false,
        reduce_transparency: !transparency_effects(),
        increase_contrast: high_contrast(),
        reduce_motion: !crate::motion::animations(),
        ..Appearance::default()
    }
}

/// Settings, Personalization, Colors, Transparency effects (on when the value is missing).
fn transparency_effects() -> bool {
    let (mut v, mut size) = (1u32, 4u32);
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let got = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, w!("EnableTransparency"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as _), Some(&mut size)) };
    got.is_err() || v != 0
}

fn high_contrast() -> bool {
    let mut hc = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    let ok = unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, Some(&mut hc as *mut HIGHCONTRASTW as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.is_ok();
    ok && hc.dwFlags.contains(HCF_HIGHCONTRASTON)
}

enum State {
    Off,
    Starting,
    Ready(Box<Gpu>),
    /// No usable GPU, or it failed: the frosted glass until Livae restarts.
    Failed,
}

static STATE: Mutex<State> = Mutex::new(State::Off);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Make the device on its own thread (the panels open frosted until it is ready). Does nothing when it is made,
/// being made, or failed.
pub fn start() {
    {
        let mut s = state();
        if !matches!(*s, State::Off) {
            return;
        }
        *s = State::Starting;
    }
    let spawned = std::thread::Builder::new().name("livae-glass".into()).spawn(|| {
        let t = Instant::now();
        let gpu = catch_unwind(Gpu::new).ok().flatten();
        crate::glass::perf("liquid_start", t);
        let mut s = state();
        // Turned off while it was being made: drop it.
        if matches!(*s, State::Starting) {
            *s = gpu.map_or(State::Failed, |g| State::Ready(Box::new(g)));
        }
    });
    if spawned.is_err() {
        *state() = State::Failed;
    }
}

/// Free the device (the setting was turned off).
pub fn stop() {
    let mut s = state();
    if !matches!(*s, State::Failed) {
        *s = State::Off;
    }
}

pub fn ready() -> bool {
    matches!(*state(), State::Ready(_))
}

/// For `--test` copies: wait up to `limit` for the device, so the first panel opens with the glass.
pub fn wait(limit: Duration) {
    let t = Instant::now();
    while matches!(*state(), State::Starting) && t.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The adapter and backend in use, or why there is none (for `--dump`).
pub fn describe() -> String {
    match &*state() {
        State::Off => "off".into(),
        State::Starting => "starting".into(),
        State::Ready(g) => format!("{} ({})", g.adapter, if g.broken.load(Ordering::SeqCst) { "broken" } else { "ready" }),
        State::Failed => "failed".into(),
    }
}

/// A screen copy on the GPU, for every window of one panel opening.
pub struct Content {
    id: u64,
    /// The device it was made on: a copy from before the setting was turned off and on again is not drawn.
    device: u64,
    view: wgpu::TextureView,
    size: (u32, u32),
}

/// Numbers each device made, and each screen copy uploaded.
static SERIAL: AtomicU64 = AtomicU64::new(1);

/// Put `px` (opaque BGRA) on the GPU, or None without a device.
pub fn upload(px: &Pixels) -> Option<Content> {
    let mut s = state();
    let State::Ready(gpu) = &mut *s else { return None };
    let made = catch_unwind(AssertUnwindSafe(|| {
        let size = wgpu::Extent3d { width: px.w, height: px.h, depth_or_array_layers: 1 };
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("livae screen copy"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * px.w), rows_per_image: Some(px.h) };
        gpu.queue.write_texture(texture.as_image_copy(), &px.data, layout, size);
        Content { id: SERIAL.fetch_add(1, Ordering::Relaxed), device: gpu.serial, view: texture.create_view(&Default::default()), size: (px.w, px.h) }
    }));
    match made {
        Ok(c) if !gpu.broken.load(Ordering::SeqCst) => Some(c),
        _ => {
            *s = State::Failed;
            None
        }
    }
}

/// The glass of one window: `look` over `rect` (x, y, width, height in pixels from the content's top-left) at
/// `scale` pixels per DIP. Returns the window's picture, the screen copy with the glass drawn into it (opaque
/// BGRA, the window's size), or None (no device, the window is not inside the copy, or the GPU failed).
pub fn render(content: &Content, rect: (i32, i32, u32, u32), look: Look, scale: f32) -> Option<Pixels> {
    let mut s = state();
    let State::Ready(gpu) = &mut *s else { return None };
    if content.device != gpu.serial {
        return None;
    }
    let t = Instant::now();
    let out = catch_unwind(AssertUnwindSafe(|| gpu.draw(content, rect, look, scale)));
    match out {
        Ok(Ok(px)) if !gpu.broken.load(Ordering::SeqCst) => {
            crate::glass::perf("liquid_render", t);
            px
        }
        // A GPU error, a lost device, a GPU that did not answer: frosted glass from now on.
        _ => {
            *s = State::Failed;
            None
        }
    }
}

/// The GPU failed or did not answer; the device is not used again.
struct Broken;

struct Gpu {
    serial: u64,
    adapter: String,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    /// Set by wgpu's error and device-lost callbacks instead of a panic.
    broken: Arc<AtomicBool>,
    /// The screen copy the renderer blurred last: another window over the same copy reuses that blur.
    blurred: u64,
    /// Kept between renders of the same size.
    target: Option<(wgpu::Texture, (u32, u32))>,
    /// Reusable GPU readback staging buffer grown on demand (avoids alloc/destroy per render).
    readback: Option<(wgpu::Buffer, u64)>,
}

impl Gpu {
    fn new() -> Option<Self> {
        let t = Instant::now();
        // Vulkan first: on an RTX 4070 Ti (08.11.2026) the device and its pipelines were ready in 0.2 s, 0.6 s the
        // first time before the driver cached the shaders; DX12, whose FXC compiler builds them, took 2.6 to 3.0 s.
        // DX12 when there is no Vulkan driver. Never WARP, Windows' software renderer: too slow for a panel that
        // must open at once.
        // `--test` copies: LIVAE_GLASS_BACKEND=dx12 tries DX12 alone (for comparisons).
        let order = match std::env::var("LIVAE_GLASS_BACKEND").ok().filter(|_| crate::config::test_mode()).as_deref() {
            Some("dx12") => vec![wgpu::Backends::DX12],
            _ => vec![wgpu::Backends::VULKAN, wgpu::Backends::DX12],
        };
        let adapter = order.into_iter().find_map(|backends| {
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends = backends;
            let instance = wgpu::Instance::new(desc);
            let options = wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() };
            let adapter = pollster::block_on(instance.request_adapter(&options)).ok()?;
            (adapter.get_info().device_type != wgpu::DeviceType::Cpu).then_some(adapter)
        })?;
        let info = adapter.get_info();
        // A resident app that draws a few windows: small memory blocks over speed.
        let desc = wgpu::DeviceDescriptor { label: Some("livae glass"), memory_hints: wgpu::MemoryHints::MemoryUsage, ..Default::default() };
        let (device, queue) = pollster::block_on(adapter.request_device(&desc)).ok()?;
        let broken = Arc::new(AtomicBool::new(false));
        let on_error = broken.clone();
        device.on_uncaptured_error(Arc::new(move |_| on_error.store(true, Ordering::SeqCst)));
        let on_lost = broken.clone();
        device.set_device_lost_callback(move |_, _| on_lost.store(true, Ordering::SeqCst));
        crate::glass::perf("liquid_device", t);
        let t = Instant::now();
        let renderer = Renderer::new(&device, FORMAT);
        crate::glass::perf("liquid_pipelines", t);
        let t = Instant::now();
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let mut gpu = Self { serial, adapter: format!("{} {:?}", info.name, info.backend), device, queue, renderer, broken, blurred: 0, target: None, readback: None };
        // One small glass now, so the first panel pays no first-use costs (pipelines, heaps, the readback path).
        let warm = Pixels { w: 96, h: 64, data: vec![255; 96 * 64 * 4] };
        let size = wgpu::Extent3d { width: warm.w, height: warm.h, depth_or_array_layers: 1 };
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        gpu.queue.write_texture(texture.as_image_copy(), &warm.data, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * warm.w), rows_per_image: Some(warm.h) }, size);
        let content = Content { id: 0, device: serial, view: texture.create_view(&Default::default()), size: (warm.w, warm.h) };
        gpu.draw(&content, (16, 16, 64, 32), Look::new(16.0, Tint::Capsule), 1.0).ok()??;
        gpu.blurred = u64::MAX;
        crate::glass::perf("liquid_warm", t);
        (!gpu.broken.load(Ordering::SeqCst)).then_some(gpu)
    }

    /// Ok(None): this window is not inside the copy (it keeps the frosted glass); Err: the GPU failed.
    fn draw(&mut self, content: &Content, (x, y, w, h): (i32, i32, u32, u32), look: Look, scale: f32) -> Result<Option<Pixels>, Broken> {
        let (cw, ch) = content.size;
        if x < 0 || y < 0 || w == 0 || h == 0 || x as u32 + w > cw || y as u32 + h > ch || scale <= 0.0 {
            return Ok(None);
        }
        let mut scene = Scene::new();
        // A still picture: every change lands at once, no spring.
        scene.physics = false;
        scene.appearance = appearance();
        let frame = Rect::new(x as f32 / scale, y as f32 / scale, w as f32 / scale, h as f32 / scale);
        scene.add(Glass::new(frame).shape(look.shape(frame.width, frame.height)).material(material(look.tint)));
        for _ in 0..8 {
            if !scene.update(1.0 / 120.0) {
                break;
            }
        }
        if self.target.as_ref().is_none_or(|(_, size)| *size != (cw, ch)) {
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("livae glass"),
                size: wgpu::Extent3d { width: cw, height: ch, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            self.target = Some((texture, (cw, ch)));
        }
        let Some((target, _)) = self.target.as_ref() else { return Err(Broken) };
        let view = target.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let frame = Frame { content: &content.view, target: &view, size: (cw, ch), scale, content_changed: self.blurred != content.id };
        self.renderer.render(&self.device, &self.queue, &mut encoder, &frame, &scene);
        self.blurred = content.id;
        let row = (4 * w).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let needed = u64::from(row) * u64::from(h);
        if self.readback.as_ref().is_none_or(|(_, cap)| *cap < needed) {
            let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("livae glass readback"),
                size: needed,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            self.readback = Some((buf, needed));
        }
        let Some((readback, _)) = self.readback.as_ref() else { return Err(Broken) };
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: target, mip_level: 0, origin: wgpu::Origin3d { x: x as u32, y: y as u32, z: 0 }, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: readback, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let mapped = Arc::new(AtomicBool::new(false));
        let done = mapped.clone();
        readback.map_async(wgpu::MapMode::Read, 0..needed, move |r| done.store(r.is_ok(), Ordering::SeqCst));
        // A GPU that does not answer within a second is treated as failed; the panels fall back to frost.
        self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(Duration::from_secs(1)) }).map_err(|_| Broken)?;
        if !mapped.load(Ordering::SeqCst) {
            return Err(Broken);
        }
        let data = readback.get_mapped_range(0..needed).map_err(|_| Broken)?;
        let mut px = Vec::with_capacity((4 * w * h) as usize);
        for r in 0..h as usize {
            let start = r * row as usize;
            px.extend_from_slice(&data[start..start + 4 * w as usize]);
        }
        drop(data);
        readback.unmap();
        Ok(Some(Pixels { w, h, data: px }))
    }
}
