//! 60 fps native Metal Rangefinder visual for Look-away breaks (macOS).
//!
//! Renders a full-bleed monochrome smoked-glass silhouette clipped tightly to the user's real face
//! polygon with micro-scanlines and full-white optical Rangefinder instrumentation (4-corner tracking
//! brackets, 29 sparse 3D anchors, outer eye-horizon ticks, glabella crosshair, pinpoint pupil pips,
//! and a 3D nose orientation triad). Fades smoothly to calm near-black as soon as the user looks
//! away so the display never lures attention back during eye rest.
//!
//! Uses a completion-tracked 3-texture ring (`MTLCommandBuffer::addCompletedHandler`) so CPU texture
//! uploads never race with in-flight GPU sampling. Zero extra ML models and zero retained frames.

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use block2::RcBlock;
use livae_core::rangefinder::{is_valid_mesh, RangefinderSmoother, RangefinderUpdate, LUMA_H, LUMA_W};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, DefinedClass, MainThreadOnly};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
use objc2_core_foundation::CGSize;
use objc2_foundation::{MainThreadMarker, NSRect, NSString};
use objc2_metal::{
    MTLClearColor, MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue,
    MTLCreateSystemDefaultDevice, MTLDevice, MTLFunction, MTLLibrary, MTLLoadAction, MTLOrigin,
    MTLPixelFormat, MTLPrimitiveType, MTLRegion, MTLRenderCommandEncoder, MTLRenderPassDescriptor,
    MTLRenderPipelineDescriptor, MTLRenderPipelineState, MTLSize, MTLStoreAction, MTLTexture,
    MTLTextureDescriptor, MTLTextureUsage,
};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};

#[repr(C)]
#[derive(Clone, Copy)]
struct RangefinderUniforms {
    res: [f32; 2],
    scale_ui: f32,
    away_t: f32,
    cam_size: [f32; 2],
    stage_eye: [f32; 2],
    target_eye: [f32; 2],
    stage_scale: f32,
    face_present: f32,
    eye_l: [f32; 2],
    eye_r: [f32; 2],
    nose: [f32; 2],
    triad_x: [f32; 2],
    triad_y: [f32; 2],
    triad_z: [f32; 2],
    bbox: [f32; 4],
    anchors: [[f32; 4]; 29],
}

const METAL_SHADER_SRC: &str = r#"
#include <metal_stdlib>
using namespace metal;

static inline float sd_segment(float2 p, float2 a, float2 b) {
    float2 pa = p - a, ba = b - a;
    float h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

static inline float line_alpha(float d, float half_w) {
    return 1.0 - smoothstep(half_w - 0.65, half_w + 0.65, d);
}

struct RangefinderUniforms {
    float2 res;
    float scale_ui;
    float away_t;
    float2 cam_size;
    float2 stage_eye;
    float2 target_eye;
    float stage_scale;
    float face_present;
    float2 eye_l;
    float2 eye_r;
    float2 nose;
    float2 triad_x;
    float2 triad_y;
    float2 triad_z;
    float4 bbox;
    float4 anchors[29];
};

struct FullscreenOut {
    float4 position [[position]];
    float2 uv;
};

vertex FullscreenOut fs_vert(uint vid [[vertex_id]]) {
    float2 pos[3] = { float2(-1.0, -1.0), float2(3.0, -1.0), float2(-1.0, 3.0) };
    FullscreenOut o;
    o.position = float4(pos[vid], 0.0, 1.0);
    o.uv = pos[vid] * 0.5 + 0.5;
    o.uv.y = 1.0 - o.uv.y;
    return o;
}

fragment float4 rangefinder_frag(
    FullscreenOut in [[stage_in]],
    constant RangefinderUniforms& u [[buffer(0)]],
    texture2d<float> luma_tex [[texture(0)]]
) {
    constexpr sampler s(mag_filter::linear, min_filter::linear, address::clamp_to_zero);
    float2 px = in.position.xy;
    float su = u.scale_ui;

    float2 cam_mir = u.stage_eye + (px - u.target_eye) / max(u.stage_scale, 1e-3);
    float2 uv = float2(1.0 - cam_mir.x / max(u.cam_size.x, 1.0), cam_mir.y / max(u.cam_size.y, 1.0));
    float lum = 0.0;
    if (uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0) {
        lum = luma_tex.sample(s, uv).r;
    }

    // Smooth bottom fade behind the countdown typography
    float bot_fade = pow(clamp((u.res.y * 0.85 - px.y) / (u.res.y * 0.30), 0.0, 1.0), 1.15);
    // Fine horizontal optical micro-scanlines (every 3 logical points)
    float logical_y = floor(px.y / max(su, 0.5));
    float scan = (fmod(logical_y, 3.0) < 0.5) ? 0.91 : 1.0;

    float bg_dim = mix(1.0, 0.07, u.away_t);
    float v_bg = lum * bot_fade * scan * bg_dim;
    float3 col = float3(v_bg * 0.93, v_bg * 0.96, min(v_bg * 1.05, 1.0));

    // Full-white precision optics overlay (fades calmly to 0 on look-away)
    float ov_alpha = u.face_present * (1.0 - smoothstep(0.0, 0.72, u.away_t));
    if (ov_alpha > 0.002) {
        float white_acc = 0.0;

        // 1. Tracked 4-corner face-plane framing brackets
        float fx0 = u.bbox.x, fy0 = u.bbox.y, fx1 = u.bbox.z, fy1 = u.bbox.w;
        float leg = 22.0 * su;
        float bw = 0.62 * su;
        float d_br = min(
            min(sd_segment(px, float2(fx0, fy0), float2(fx0 + leg, fy0)),
                sd_segment(px, float2(fx0, fy0), float2(fx0, fy0 + leg))),
            min(sd_segment(px, float2(fx1, fy0), float2(fx1 - leg, fy0)),
                sd_segment(px, float2(fx1, fy0), float2(fx1, fy0 + leg)))
        );
        d_br = min(d_br, min(
            min(sd_segment(px, float2(fx0, fy1), float2(fx0 + leg, fy1)),
                sd_segment(px, float2(fx0, fy1), float2(fx0, fy1 - leg))),
            min(sd_segment(px, float2(fx1, fy1), float2(fx1 - leg, fy1)),
                sd_segment(px, float2(fx1, fy1), float2(fx1, fy1 - leg)))
        ));
        white_acc = max(white_acc, line_alpha(d_br, bw) * 0.28);

        // 2. Sparse 29 structural facial anchor micro-dots
        float dot_r = 1.45 * su;
        for (int i = 0; i < 29; i++) {
            float d = length(px - u.anchors[i].xy);
            float a = 1.0 - smoothstep(dot_r - 0.6, dot_r + 0.6, d);
            white_acc = max(white_acc, a * 0.44);
        }

        // 3. Outer rangefinder eye-horizon ticks + center glabella crosshair
        float2 eye_vec = u.eye_r - u.eye_l;
        float ipd = max(length(eye_vec), 1.0);
        float2 eu = eye_vec / ipd;
        float2 ev = float2(-eu.y, eu.x);
        float2 mid = 0.5 * (u.eye_l + u.eye_r);

        float d_tl = sd_segment(px, u.eye_l - eu * (70.0 * su), u.eye_l - eu * (34.0 * su));
        float d_tr = sd_segment(px, u.eye_r + eu * (34.0 * su), u.eye_r + eu * (70.0 * su));
        white_acc = max(white_acc, line_alpha(min(d_tl, d_tr), 0.65 * su) * 0.72);

        float d_gx = sd_segment(px, mid - eu * (10.0 * su), mid + eu * (10.0 * su));
        float d_gy = sd_segment(px, mid - ev * (10.0 * su), mid + ev * (10.0 * su));
        white_acc = max(white_acc, line_alpha(min(d_gx, d_gy), 0.58 * su) * 0.48);

        // 4. Pinpoint pure-white pupil pips
        float pip_r = 2.2 * su;
        float d_pl = length(px - u.eye_l);
        float d_pr = length(px - u.eye_r);
        white_acc = max(white_acc, (1.0 - smoothstep(pip_r - 0.6, pip_r + 0.6, min(d_pl, d_pr))) * 0.96);

        // 5. 3D nose-tip orientation triad
        float d_nx = sd_segment(px, u.nose, u.nose + u.triad_x);
        float d_ny = sd_segment(px, u.nose, u.nose + u.triad_y);
        float d_nz = sd_segment(px, u.nose, u.nose + u.triad_z);
        white_acc = max(white_acc, line_alpha(min(d_nx, d_ny), 0.62 * su) * 0.44);
        white_acc = max(white_acc, line_alpha(d_nz, 0.70 * su) * 0.88);
        float d_nc = length(px - u.nose);
        white_acc = max(white_acc, (1.0 - smoothstep(1.9 * su - 0.6, 1.9 * su + 0.6, d_nc)) * 0.92);

        col = mix(col, float3(0.96, 0.97, 0.985), clamp(white_acc * ov_alpha, 0.0, 1.0));
    }

    return float4(col, 1.0);
}
"#;

pub struct MetalRenderer {
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    layer: Retained<CAMetalLayer>,
    pipeline: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    /// Three completion-tracked textures: CPU only writes to a slot whose GPU in-flight count is 0.
    luma_ring: [Retained<ProtocolObject<dyn MTLTexture>>; 3],
    in_flight: Arc<[AtomicUsize; 3]>,
    active_tex: usize,
    pending_luma: Vec<u8>,
    luma_dirty: bool,
    has_valid_tex: bool,
    cleared: bool,
    last_drawable: (f64, f64),
    smoother: RangefinderSmoother,
}

impl MetalRenderer {
    fn new(layer: Retained<CAMetalLayer>) -> Option<Self> {
        let device = MTLCreateSystemDefaultDevice()?;
        let queue = device.newCommandQueue()?;
        layer.setDevice(Some(&device));
        layer.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
        layer.setFramebufferOnly(true);
        layer.setOpaque(true);

        let src_ns = NSString::from_str(METAL_SHADER_SRC);
        let library = device.newLibraryWithSource_options_error(&src_ns, None).ok()?;
        let pipeline = make_pipeline(&device, &library)?;
        let zeros = [0u8; LUMA_W * LUMA_H];
        let t0 = make_luma_texture(&device)?;
        let t1 = make_luma_texture(&device)?;
        let t2 = make_luma_texture(&device)?;
        upload_luma(&t0, &zeros);
        upload_luma(&t1, &zeros);
        upload_luma(&t2, &zeros);

        Some(Self {
            queue,
            layer,
            pipeline,
            luma_ring: [t0, t1, t2],
            in_flight: Arc::new([AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0)]),
            active_tex: 0,
            pending_luma: vec![0u8; LUMA_W * LUMA_H],
            luma_dirty: false,
            has_valid_tex: false,
            cleared: true,
            last_drawable: (0.0, 0.0),
            smoother: RangefinderSmoother::new(),
        })
    }

    fn push_update(&mut self, upd: RangefinderUpdate) {
        if upd.invalidated {
            // An intervening face loss occurred before UI drain: never sample the pre-loss texture again.
            self.has_valid_tex = false;
        }
        let valid = upd.mesh.as_ref().is_some_and(is_valid_mesh) && upd.luma_u8.len() == LUMA_W * LUMA_H;
        if valid {
            self.pending_luma.copy_from_slice(&upd.luma_u8);
            self.luma_dirty = true;
            self.cleared = false;
            self.smoother.push_mesh(upd.mesh.as_ref());
        } else {
            // Face lost or degenerate mesh: force clear-only blackout so no stale portrait can ever be sampled.
            self.pending_luma.fill(0);
            self.luma_dirty = false;
            self.cleared = true;
            self.has_valid_tex = false;
            self.smoother.push_mesh(None);
        }
    }

    fn clear_visual(&mut self) {
        self.pending_luma.fill(0);
        self.luma_dirty = false;
        self.cleared = true;
        self.has_valid_tex = false;
        self.smoother.clear();
    }

    fn try_upload_pending(&mut self) {
        // Upload pending CPU luma ONLY into a texture slot that no in-flight GPU command buffer references.
        if self.luma_dirty && !self.cleared {
            let candidate = [
                (self.active_tex + 1) % 3,
                (self.active_tex + 2) % 3,
                self.active_tex,
            ]
            .into_iter()
            .find(|&i| self.in_flight[i].load(Ordering::Acquire) == 0);
            if let Some(slot) = candidate {
                upload_luma(&self.luma_ring[slot], &self.pending_luma);
                self.active_tex = slot;
                self.luma_dirty = false;
                self.has_valid_tex = true;
            }
        }
    }

    fn should_clear_only(&self) -> bool {
        self.cleared || !self.has_valid_tex
    }

    fn draw(&mut self, drawable_w: f64, drawable_h: f64) {
        if drawable_w < 16.0 || drawable_h < 16.0 {
            return;
        }
        if (drawable_w, drawable_h) != self.last_drawable {
            self.layer.setDrawableSize(CGSize::new(drawable_w, drawable_h));
            self.last_drawable = (drawable_w, drawable_h);
        }
        self.try_upload_pending();

        let (w, h) = (drawable_w as f32, drawable_h as f32);
        let g = self.smoother.step(w, h);

        let mut anchors = [[0.0f32; 4]; 29];
        for (dst, src) in anchors.iter_mut().zip(g.anchors.iter()) {
            *dst = [src[0], src[1], 0.0, 0.0];
        }
        let uniforms = RangefinderUniforms {
            res: [w, h],
            scale_ui: g.scale_ui,
            away_t: g.away_t,
            cam_size: g.cam_size,
            stage_eye: g.stage_eye,
            target_eye: g.target_eye,
            stage_scale: g.stage_scale,
            face_present: g.face_present,
            eye_l: g.eye_l,
            eye_r: g.eye_r,
            nose: g.nose,
            triad_x: g.triad_x,
            triad_y: g.triad_y,
            triad_z: g.triad_z,
            bbox: g.bbox,
            anchors,
        };

        let clear_only = self.should_clear_only();
        let tex_idx = self.active_tex;

        autoreleasepool(|_| {
            let Some(drawable) = self.layer.nextDrawable() else { return };
            let Some(cmd) = self.queue.commandBuffer() else { return };

            let pass = MTLRenderPassDescriptor::new();
            let att = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
            att.setTexture(Some(&drawable.texture()));
            att.setLoadAction(MTLLoadAction::Clear);
            att.setStoreAction(MTLStoreAction::Store);
            att.setClearColor(MTLClearColor { red: 0.0, green: 0.0, blue: 0.0, alpha: 1.0 });

            let Some(enc) = cmd.renderCommandEncoderWithDescriptor(&pass) else { return };
            if !clear_only {
                enc.setRenderPipelineState(&self.pipeline);
                unsafe {
                    let u_ptr = NonNull::from(&uniforms).cast::<c_void>();
                    enc.setFragmentBytes_length_atIndex(u_ptr, std::mem::size_of::<RangefinderUniforms>(), 0);
                    enc.setFragmentTexture_atIndex(Some(&self.luma_ring[tex_idx]), 0);
                    enc.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
                }
            }
            enc.endEncoding();

            if !clear_only {
                self.in_flight[tex_idx].fetch_add(1, Ordering::AcqRel);
                let tracker = self.in_flight.clone();
                let done = RcBlock::new(move |_cb: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
                    tracker[tex_idx].fetch_sub(1, Ordering::Release);
                });
                unsafe { cmd.addCompletedHandler(RcBlock::as_ptr(&done)) };
            }
            cmd.presentDrawable(ProtocolObject::from_ref(&*drawable));
            cmd.commit();
        });
    }
}

fn make_pipeline(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
) -> Option<Retained<ProtocolObject<dyn MTLRenderPipelineState>>> {
    let vf: Retained<ProtocolObject<dyn MTLFunction>> = library.newFunctionWithName(&NSString::from_str("fs_vert"))?;
    let ff: Retained<ProtocolObject<dyn MTLFunction>> = library.newFunctionWithName(&NSString::from_str("rangefinder_frag"))?;
    let desc = MTLRenderPipelineDescriptor::new();
    desc.setVertexFunction(Some(&vf));
    desc.setFragmentFunction(Some(&ff));
    let att = unsafe { desc.colorAttachments().objectAtIndexedSubscript(0) };
    att.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
    device.newRenderPipelineStateWithDescriptor_error(&desc).ok()
}

fn make_luma_texture(device: &ProtocolObject<dyn MTLDevice>) -> Option<Retained<ProtocolObject<dyn MTLTexture>>> {
    let desc = unsafe {
        MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            MTLPixelFormat::R8Unorm,
            LUMA_W,
            LUMA_H,
            false,
        )
    };
    desc.setUsage(MTLTextureUsage::ShaderRead);
    device.newTextureWithDescriptor(&desc)
}

fn upload_luma(tex: &ProtocolObject<dyn MTLTexture>, data: &[u8]) {
    let region = MTLRegion {
        origin: MTLOrigin { x: 0, y: 0, z: 0 },
        size: MTLSize { width: LUMA_W, height: LUMA_H, depth: 1 },
    };
    unsafe {
        if let Some(ptr) = NonNull::new(data.as_ptr() as *mut c_void) {
            tex.replaceRegion_mipmapLevel_withBytes_bytesPerRow(region, 0, ptr, LUMA_W);
        }
    }
}

define_class!(
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeMetalVisualView"]
    #[ivars = RefCell<Option<MetalRenderer>>]
    pub struct MetalVisualView;

    impl MetalVisualView {
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            true
        }
    }
);

impl MetalVisualView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Option<Retained<Self>> {
        let this = Self::alloc(mtm).set_ivars(RefCell::new(None));
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        let layer = CAMetalLayer::new();
        view.setWantsLayer(true);
        view.setLayer(Some(&layer));
        let renderer = MetalRenderer::new(layer)?;
        *view.ivars().borrow_mut() = Some(renderer);
        Some(view)
    }

    pub fn push_update(&self, upd: RangefinderUpdate) {
        if let Some(r) = self.ivars().borrow_mut().as_mut() {
            r.push_update(upd);
        }
    }

    pub fn set_looking_away(&self, away: bool) {
        if let Some(r) = self.ivars().borrow_mut().as_mut() {
            r.smoother.set_looking_away(away);
        }
    }

    pub fn clear_visual(&self) {
        if let Some(r) = self.ivars().borrow_mut().as_mut() {
            r.clear_visual();
        }
    }

    pub fn telemetry(&self) -> (f32, f32, bool) {
        self.ivars()
            .borrow()
            .as_ref()
            .map_or((0.0, 0.0, false), |r| r.smoother.telemetry())
    }

    pub fn render_frame(&self) {
        let bounds = self.bounds();
        let backing = self.convertRectToBacking(bounds);
        if let Some(r) = self.ivars().borrow_mut().as_mut() {
            r.draw(backing.size.width.round(), backing.size.height.round());
        }
    }

    pub fn teardown(&self) {
        if let Some(r) = self.ivars().borrow_mut().as_mut() {
            r.clear_visual();
        }
        self.render_frame();
        self.setHidden(true);
        self.removeFromSuperview();
        *self.ivars().borrow_mut() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metal_rangefinder_pipeline_compiles_on_gpu() {
        let device = MTLCreateSystemDefaultDevice().expect("Metal device");
        let src = NSString::from_str(METAL_SHADER_SRC);
        let lib = device
            .newLibraryWithSource_options_error(&src, None)
            .expect("MSL shader source must compile cleanly");
        assert!(make_pipeline(&device, &lib).is_some());

        // Verify completion-handler tracking fires and returns in-flight count to 0.
        let queue = device.newCommandQueue().expect("command queue");
        let cmd = queue.commandBuffer().expect("command buffer");
        let tracker = Arc::new(AtomicUsize::new(1));
        let t_cb = tracker.clone();
        let done = RcBlock::new(move |_cb: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
            t_cb.fetch_sub(1, Ordering::Release);
        });
        unsafe { cmd.addCompletedHandler(RcBlock::as_ptr(&done)) };
        cmd.commit();
        cmd.waitUntilCompleted();
        assert_eq!(tracker.load(Ordering::Acquire), 0);

        // Verify face-loss forces clear-only blackout and busy slots never draw a stale portrait on reacquisition.
        let layer = CAMetalLayer::new();
        let mut r = MetalRenderer::new(layer).expect("renderer");
        assert!(r.should_clear_only());
        let mut lm = vec![[320.0, 240.0, 0.0]; 478];
        for (i, &idx) in livae_core::rangefinder::FACE_OVAL.iter().enumerate() {
            let theta = -std::f32::consts::FRAC_PI_2
                + (i as f32 / livae_core::rangefinder::FACE_OVAL.len() as f32) * std::f32::consts::TAU;
            lm[idx as usize] = [320.0 + 90.0 * theta.cos(), 240.0 + 120.0 * theta.sin(), 0.0];
        }
        lm[10] = [320.0, 120.0, 0.0];
        lm[152] = [320.0, 360.0, 0.0];
        lm[234] = [230.0, 240.0, 0.0];
        lm[454] = [410.0, 240.0, 0.0];
        lm[468] = [280.0, 220.0, 0.0];
        lm[473] = [360.0, 220.0, 0.0];
        lm[1] = [320.0, 260.0, -20.0];
        let valid_mesh = livae_core::gaze::FaceMeshFrame {
            landmarks: lm,
            frame_w: 640,
            frame_h: 480,
            head_yaw_deg: 0.0,
            head_pitch_deg: 0.0,
            head_roll_deg: 0.0,
            iris_left: [280.0, 220.0, 8.0],
            iris_right: [360.0, 220.0, 8.0],
        };
        r.push_update(RangefinderUpdate {
            mesh: Some(valid_mesh.clone()),
            luma_u8: vec![120u8; LUMA_W * LUMA_H],
            invalidated: false,
        });
        r.try_upload_pending();
        assert!(!r.should_clear_only());

        // Simulate all 3 texture slots in-flight when face is lost.
        for c in r.in_flight.iter() {
            c.store(1, Ordering::Release);
        }
        r.push_update(RangefinderUpdate {
            mesh: None,
            luma_u8: vec![0u8; LUMA_W * LUMA_H],
            invalidated: true,
        });
        r.try_upload_pending();
        assert!(r.should_clear_only(), "face loss must force clear-only pass even if all slots are busy");

        // Reacquisition while all 3 slots are still busy must stay clear-only (never sample pre-loss portrait).
        r.push_update(RangefinderUpdate {
            mesh: Some(valid_mesh.clone()),
            luma_u8: vec![160u8; LUMA_W * LUMA_H],
            invalidated: false,
        });
        r.try_upload_pending();
        assert!(r.should_clear_only(), "must not sample stale texture before fresh upload succeeds");

        // Once a slot completes, fresh upload succeeds and rendering resumes.
        r.in_flight[0].store(0, Ordering::Release);
        r.try_upload_pending();
        assert!(!r.should_clear_only());

        // Coalesced face-loss + reacquisition (invalidated = true, mesh = Some) while all 3 slots are busy
        // must STILL force clear-only until a slot frees for the fresh portrait.
        for c in r.in_flight.iter() {
            c.store(1, Ordering::Release);
        }
        r.push_update(RangefinderUpdate {
            mesh: Some(valid_mesh),
            luma_u8: vec![180u8; LUMA_W * LUMA_H],
            invalidated: true,
        });
        r.try_upload_pending();
        assert!(r.should_clear_only(), "coalesced invalidation must block sampling pre-loss texture");
        r.in_flight[1].store(0, Ordering::Release);
        r.try_upload_pending();
        assert!(!r.should_clear_only());
    }
}
