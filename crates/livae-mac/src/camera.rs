//! macOS webcam capture for `BreakMode::LookAway`, via AVFoundation (`AVCaptureSession`).
//!
//! Strictly active only while a look-away break is on screen: started in `breaks::show` and torn down
//! immediately on `breaks::hide` / `close_now` / lock / sleep / quit so the green camera indicator LED turns
//! off at once. Frames are copied into a reusable RGB buffer at ~15 Hz, analyzed locally in `livae_core::gaze`,
//! and never retained or written to disk.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use livae_core::breaks::{self, GazeReason, GazeState};
use livae_core::gaze::{self, GazeEngine, LookAwayFilter, MonitorLayout};
use livae_core::rangefinder::{self, RangefinderUpdate};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput, AVCaptureOutput,
    AVCaptureSession, AVCaptureSessionPreset640x480, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA, CVPixelBufferGetBaseAddress,
    CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{ns_string, NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString, NSURL};

/// Target inference cadence during an active break (~15 Hz for fluid Rangefinder tracking).
const FRAME_INTERVAL: Duration = Duration::from_millis(66);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraAccess {
    Authorized,
    NotDetermined,
    Denied,
}

pub fn access() -> CameraAccess {
    let Some(video) = (unsafe { AVMediaTypeVideo }) else { return CameraAccess::Denied };
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(video) } {
        AVAuthorizationStatus::Authorized => CameraAccess::Authorized,
        AVAuthorizationStatus::NotDetermined => CameraAccess::NotDetermined,
        _ => CameraAccess::Denied,
    }
}

/// Ask macOS for Camera access on first prompt; afterwards open Privacy & Security -> Camera in System Settings.
pub fn allow(done: fn()) {
    match access() {
        CameraAccess::Authorized => done(),
        CameraAccess::NotDetermined => {
            let Some(video) = (unsafe { AVMediaTypeVideo }) else { return };
            let block = RcBlock::new(move |_granted: Bool| {
                DispatchQueue::main().exec_async(done);
            });
            unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &block) };
        }
        CameraAccess::Denied => {
            if let Some(url) = NSURL::URLWithString(ns_string!("x-apple.systempreferences:com.apple.preference.security?Privacy_Camera")) {
                objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(&url);
            }
        }
    }
}

struct WorkerState {
    stop: Arc<AtomicBool>,
    frame_seen: Arc<AtomicBool>,
    stalled: Arc<AtomicBool>,
    engine: GazeEngine,
    filter: LookAwayFilter,
    rgb: Vec<u8>,
    last_processed: Option<Instant>,
    last_sent: GazeState,
    on_state: Arc<dyn Fn(GazeState) + Send + Sync>,
    on_visual: Arc<dyn Fn(RangefinderUpdate) + Send + Sync>,
    pending_visual: Arc<Mutex<Option<RangefinderUpdate>>>,
    visual_queued: Arc<AtomicBool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "LivaeCameraDelegate"]
    #[ivars = Mutex<Option<WorkerState>>]
    struct CameraDelegate;

    unsafe impl NSObjectProtocol for CameraDelegate {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for CameraDelegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output_sample_buffer(
            &self,
            _output: &AVCaptureOutput,
            sample_buffer: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            let Ok(mut slot) = self.ivars().try_lock() else { return };
            let Some(w) = slot.as_mut() else { return };
            if w.stop.load(Ordering::Relaxed) {
                return;
            }
            let now_inst = Instant::now();
            if w.last_processed.is_some_and(|t| now_inst.duration_since(t) < FRAME_INTERVAL) {
                return;
            }
            w.last_processed = Some(now_inst);

            let Some(img_buf) = (unsafe { sample_buffer.image_buffer() }) else { return };
            let lock = unsafe { CVPixelBufferLockBaseAddress(&img_buf, CVPixelBufferLockFlags::ReadOnly) };
            if lock != 0 {
                return;
            }
            let width = CVPixelBufferGetWidth(&img_buf);
            let height = CVPixelBufferGetHeight(&img_buf);
            let stride = CVPixelBufferGetBytesPerRow(&img_buf);
            let base = CVPixelBufferGetBaseAddress(&img_buf) as *const u8;
            let copied = if !base.is_null() && width >= 16 && height >= 16 && stride >= width * 4 {
                w.rgb.resize(width * height * 3, 0);
                for y in 0..height {
                    let row = unsafe { std::slice::from_raw_parts(base.add(y * stride), width * 4) };
                    let dst = &mut w.rgb[y * width * 3..(y + 1) * width * 3];
                    for (px, out) in row.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<3>().0.iter_mut()) {
                        // BGRA -> RGB
                        out[0] = px[2];
                        out[1] = px[1];
                        out[2] = px[0];
                    }
                }
                true
            } else {
                false
            };
            let _ = unsafe { CVPixelBufferUnlockBaseAddress(&img_buf, CVPixelBufferLockFlags::ReadOnly) };
            if !copied {
                return;
            }
            w.frame_seen.store(true, Ordering::Relaxed);

            let (obs, mesh) = w.engine.analyze_rgb_visual(&w.rgb, width, height);
            let mesh = mesh.filter(rangefinder::is_valid_mesh);
            let state = w.filter.update(breaks::clock().0, obs);
            let recovered = w.stalled.swap(false, Ordering::SeqCst);
            if state != w.last_sent || recovered {
                w.last_sent = state;
                let cb = w.on_state.clone();
                let stop_cb = w.stop.clone();
                DispatchQueue::main().exec_async(move || {
                    if !stop_cb.load(Ordering::SeqCst) {
                        cb(state);
                    }
                });
            }

            let luma_u8 = rangefinder::build_rangefinder_luma(&w.rgb, width, height, mesh.as_ref());
            let invalidated = mesh.is_none();
            let update = RangefinderUpdate { mesh, luma_u8, invalidated };
            let stored = if let Ok(mut slot) = w.pending_visual.lock() {
                if w.stop.load(Ordering::SeqCst) {
                    *slot = None;
                    false
                } else {
                    rangefinder::coalesce_visual_update(&mut slot, update);
                    true
                }
            } else {
                false
            };
            if stored && !w.visual_queued.swap(true, Ordering::AcqRel) {
                let vcb = w.on_visual.clone();
                let stop_v = w.stop.clone();
                let slot_v = w.pending_visual.clone();
                let queued_v = w.visual_queued.clone();
                DispatchQueue::main().exec_async(move || {
                    queued_v.store(false, Ordering::SeqCst);
                    let latest = slot_v.lock().ok().and_then(|mut s| s.take());
                    if !stop_v.load(Ordering::SeqCst)
                        && let Some(u) = latest
                    {
                        vcb(u);
                    }
                });
            }
        }
    }
);

impl CameraDelegate {
    fn new(worker: WorkerState) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Mutex::new(Some(worker)));
        unsafe { msg_send![super(this), init] }
    }

    fn clear(&self) {
        if let Ok(mut slot) = self.ivars().lock() {
            *slot = None;
        }
    }
}

struct Running {
    session: Retained<AVCaptureSession>,
    delegate: Retained<CameraDelegate>,
    _queue: DispatchRetained<DispatchQueue>,
}

// Safety: `AVCaptureSession` is thread-safe for `stopRunning()` and `CameraDelegate` uses a `Mutex`.
unsafe impl Send for Running {}

fn stop_running_bg(r: Running) {
    std::thread::spawn(move || {
        let r = r;
        unsafe { r.session.stopRunning() };
        r.delegate.clear();
    });
}

/// Active camera tracking handle for one look-away break. Dropping stops the camera LED immediately.
pub struct Session {
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    stalled: Arc<AtomicBool>,
    running: Arc<Mutex<Option<Running>>>,
    pending_visual: Arc<Mutex<Option<RangefinderUpdate>>>,
    stall_filter: LookAwayFilter,
    last_frame_seen: Arc<AtomicBool>,
}

fn post_state(stop: &Arc<AtomicBool>, on_state: &Arc<dyn Fn(GazeState) + Send + Sync>, state: GazeState) {
    let cb = on_state.clone();
    let stop_cb = stop.clone();
    DispatchQueue::main().exec_async(move || {
        if !stop_cb.load(Ordering::SeqCst) {
            cb(state);
        }
    });
}

fn mock_camera() -> bool {
    crate::app::test_mode() && std::env::var_os("LIVAE_TEST_CAMERA").is_none()
}

impl Session {
    pub fn start(
        support_dir: PathBuf,
        layout: MonitorLayout,
        on_state: impl Fn(GazeState) + Send + Sync + 'static,
        on_visual: impl Fn(RangefinderUpdate) + Send + Sync + 'static,
    ) -> Self {
        let now = breaks::clock().0;
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let stalled = Arc::new(AtomicBool::new(false));
        let running = Arc::new(Mutex::new(None));
        let pending_visual = Arc::new(Mutex::new(None));
        let visual_queued = Arc::new(AtomicBool::new(false));
        let last_frame_seen = Arc::new(AtomicBool::new(false));
        let on_state: Arc<dyn Fn(GazeState) + Send + Sync> = Arc::new(on_state);
        let on_visual: Arc<dyn Fn(RangefinderUpdate) + Send + Sync> = Arc::new(on_visual);
        let mut stall_filter = LookAwayFilter::new(now, layout);

        // A `--test` copy never opens the real webcam unless `LIVAE_TEST_CAMERA` is set; `LIVAE_TEST_GAZE` picks any state.
        if mock_camera() {
            let state = match std::env::var("LIVAE_TEST_GAZE").ok().as_deref() {
                Some("away") => GazeState::LookingAway,
                Some("down") => GazeState::GlancingDown,
                Some("dark") => GazeState::Degraded(GazeReason::TooDark),
                Some("denied") => GazeState::Degraded(GazeReason::Denied),
                Some("starting") => GazeState::Starting,
                _ => GazeState::LookingAtScreen,
            };
            post_state(&stop, &on_state, state);
            return Self { stop, ready, stalled, running, pending_visual, stall_filter, last_frame_seen };
        }

        // Never pop a macOS TCC modal mid-break behind the screensaver overlay: permission is requested
        // when enabling Look away in Settings (or via Settings -> Breaks -> Camera -> Allow...).
        if access() != CameraAccess::Authorized {
            let state = stall_filter.on_error(GazeReason::Denied);
            post_state(&stop, &on_state, state);
            return Self { stop, ready, stalled, running, pending_visual, stall_filter, last_frame_seen };
        }

        if !gaze::models_ready(&support_dir) {
            gaze::ensure_models_async(support_dir, || {
                DispatchQueue::main().exec_async(|| crate::settings::refresh());
            });
            let state = stall_filter.on_error(GazeReason::ModelMissing);
            post_state(&stop, &on_state, state);
            return Self { stop, ready, stalled, running, pending_visual, stall_filter, last_frame_seen };
        }

        let stop_bg = stop.clone();
        let ready_bg = ready.clone();
        let stalled_bg = stalled.clone();
        let running_bg = running.clone();
        let seen_bg = last_frame_seen.clone();
        let cb_bg = on_state.clone();
        let vcb_bg = on_visual.clone();
        let pv_bg = pending_visual.clone();
        let vq_bg = visual_queued.clone();
        std::thread::spawn(move || {
            let engine = match GazeEngine::load(&support_dir) {
                Ok(e) => e,
                Err(reason) => {
                    if !stop_bg.load(Ordering::Relaxed) {
                        post_state(&stop_bg, &cb_bg, GazeState::Degraded(reason));
                    }
                    return;
                }
            };
            if stop_bg.load(Ordering::Relaxed) {
                return;
            }
            match open_av_session(engine, layout, breaks::clock().0, stop_bg.clone(), seen_bg, stalled_bg, cb_bg.clone(), vcb_bg, pv_bg, vq_bg) {
                Ok(r) => {
                    let mut cancelled = None;
                    if let Ok(mut slot) = running_bg.lock() {
                        if stop_bg.load(Ordering::SeqCst) {
                            cancelled = Some(r);
                        } else {
                            ready_bg.store(true, Ordering::SeqCst);
                            *slot = Some(r);
                        }
                    } else {
                        cancelled = Some(r);
                    }
                    if let Some(r) = cancelled {
                        unsafe { r.session.stopRunning() };
                        r.delegate.clear();
                    }
                }
                Err(reason) => {
                    if !stop_bg.load(Ordering::Relaxed) {
                        post_state(&stop_bg, &cb_bg, GazeState::Degraded(reason));
                    }
                }
            }
        });

        Self { stop, ready, stalled, running, pending_visual, stall_filter, last_frame_seen }
    }

    /// Called once a second by `breaks::tick` to detect a wedged/disconnected camera.
    pub fn check_stall(&mut self, now: f64) -> Option<GazeState> {
        if mock_camera() {
            return None;
        }
        if self.last_frame_seen.swap(false, Ordering::Relaxed) {
            // Keep stall timer alive whenever callbacks are flowing.
            self.stall_filter = LookAwayFilter::new(now - LookAwayFilter::WARMUP_SECS, MonitorLayout::default());
            return None;
        }
        let s = self.stall_filter.check_stall_with_ready(now, self.ready.load(Ordering::Relaxed));
        if matches!(s, GazeState::Degraded(GazeReason::Stalled)) {
            self.stalled.store(true, Ordering::SeqCst);
            Some(s)
        } else {
            None
        }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut slot) = self.pending_visual.lock() {
            *slot = None;
        }
        let taken = self.running.lock().ok().and_then(|mut slot| slot.take());
        if let Some(r) = taken {
            stop_running_bg(r);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn open_av_session(
    engine: GazeEngine,
    layout: MonitorLayout,
    now: f64,
    stop: Arc<AtomicBool>,
    frame_seen: Arc<AtomicBool>,
    stalled: Arc<AtomicBool>,
    on_state: Arc<dyn Fn(GazeState) + Send + Sync>,
    on_visual: Arc<dyn Fn(RangefinderUpdate) + Send + Sync>,
    pending_visual: Arc<Mutex<Option<RangefinderUpdate>>>,
    visual_queued: Arc<AtomicBool>,
) -> Result<Running, GazeReason> {
    let video = unsafe { AVMediaTypeVideo }.ok_or(GazeReason::Unavailable)?;
    let device = unsafe { AVCaptureDevice::defaultDeviceWithMediaType(video) }.ok_or(GazeReason::Unavailable)?;
    let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }.map_err(|_| GazeReason::Unavailable)?;

    let session = unsafe { AVCaptureSession::new() };
    unsafe { session.beginConfiguration() };
    let preset = unsafe { AVCaptureSessionPreset640x480 };
    if unsafe { session.canSetSessionPreset(preset) } {
        unsafe { session.setSessionPreset(preset) };
    }
    if !unsafe { session.canAddInput(&input) } {
        unsafe { session.commitConfiguration() };
        return Err(GazeReason::Unavailable);
    }
    unsafe { session.addInput(&input) };

    let output = unsafe { AVCaptureVideoDataOutput::new() };
    unsafe { output.setAlwaysDiscardsLateVideoFrames(true) };
    let key = unsafe { kCVPixelBufferPixelFormatTypeKey };
    let key_ns: &NSString = unsafe { &*(key as *const _ as *const NSString) };
    let val = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
    let settings = NSDictionary::<NSString, AnyObject>::from_slices(&[key_ns], &[&*val as &AnyObject]);
    unsafe { output.setVideoSettings(Some(&settings)) };
    if !unsafe { session.canAddOutput(&output) } {
        unsafe { session.commitConfiguration() };
        return Err(GazeReason::Unavailable);
    }
    unsafe { session.addOutput(&output) };

    let queue = DispatchQueue::new("com.mateus.livae.gaze", DispatchQueueAttr::SERIAL);
    let worker = WorkerState {
        stop,
        frame_seen,
        stalled,
        engine,
        filter: LookAwayFilter::new(now, layout),
        rgb: Vec::new(),
        last_processed: None,
        last_sent: GazeState::Starting,
        on_state,
        on_visual,
        pending_visual,
        visual_queued,
    };
    let delegate = CameraDelegate::new(worker);
    let proto = ProtocolObject::from_ref(&*delegate);
    unsafe { output.setSampleBufferDelegate_queue(Some(proto), Some(&queue)) };
    unsafe { session.commitConfiguration() };
    unsafe { session.startRunning() };
    Ok(Running { session, delegate, _queue: queue })
}
