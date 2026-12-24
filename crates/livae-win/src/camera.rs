//! Windows webcam capture for `BreakMode::LookAway`, via dynamically loaded Media Foundation (`IMFSourceReader`).
//!
//! `mfplat.dll`, `mf.dll`, and `mfreadwrite.dll` are loaded on demand with `LoadLibraryW` only when a
//! look-away break starts, so `livae.exe` has zero hard Media Foundation DLL imports and launches normally
//! on Windows N/KN editions without the Media Feature Pack.
//!
//! Strictly active only while a look-away break is on screen: started in `breaks::show` and stopped
//! immediately on `breaks::hide` / `close_now` / manual timed switch / lock / sleep / quit.
//! Frames are converted in-memory into a reusable RGB buffer at ~15 Hz, analyzed locally in `livae_core::gaze`,
//! and never retained or written to disk.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use livae_core::breaks::{self, GazeReason, GazeState};
use livae_core::gaze::{self, GazeEngine, LookAwayFilter, MonitorLayout};
use livae_core::rangefinder::{self, RangefinderUpdate};
use windows::core::{s, w, HRESULT, Interface, PCSTR, PCWSTR};
use windows::Win32::Foundation::{E_ACCESSDENIED, HMODULE};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, IMFMediaSource, IMFMediaType, IMFSourceReader, MFMediaType_Video,
    MFVideoFormat_RGB32, MFSTARTUP_NOSOCKET, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

const FRAME_INTERVAL: Duration = Duration::from_millis(66);

/// Check Windows Privacy -> Camera -> "Let desktop apps access your camera".
pub fn camera_denied() -> bool {
    let key = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\webcam\\NonPackaged");
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut buf = [0u16; 32];
        let mut bytes = (buf.len() * 2) as u32;
        let ok = unsafe { RegGetValueW(root, key, w!("Value"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as _), Some(&mut bytes)) };
        if ok.is_ok() {
            let len = (bytes as usize / 2).saturating_sub(1).min(buf.len());
            let val = String::from_utf16_lossy(&buf[..len]);
            if val.eq_ignore_ascii_case("Deny") {
                return true;
            }
        }
    }
    false
}

fn post_state(stop: &Arc<AtomicBool>, on_state: &Arc<dyn Fn(GazeState) + Send + Sync>, state: GazeState) {
    let cb = on_state.clone();
    let stop_cb = stop.clone();
    crate::app::on_main(move || {
        if !stop_cb.load(Ordering::SeqCst) {
            cb(state);
        }
    });
}

fn post_visual(
    stop: &Arc<AtomicBool>,
    pending: &Arc<Mutex<Option<RangefinderUpdate>>>,
    queued: &Arc<AtomicBool>,
    on_visual: &Arc<dyn Fn(RangefinderUpdate) + Send + Sync>,
    update: RangefinderUpdate,
) {
    let stored = if let Ok(mut slot) = pending.lock() {
        if stop.load(Ordering::SeqCst) {
            *slot = None;
            false
        } else {
            rangefinder::coalesce_visual_update(&mut slot, update);
            true
        }
    } else {
        false
    };
    if stored && !queued.swap(true, Ordering::AcqRel) {
        let cb = on_visual.clone();
        let stop_cb = stop.clone();
        let slot_cb = pending.clone();
        let queued_cb = queued.clone();
        crate::app::on_main(move || {
            queued_cb.store(false, Ordering::SeqCst);
            let latest = slot_cb.lock().ok().and_then(|mut s| s.take());
            if !stop_cb.load(Ordering::SeqCst)
                && let Some(u) = latest
            {
                cb(u);
            }
        });
    }
}

/// Active camera tracking handle for one look-away break. Dropping stops capture and frees models.
pub struct Session {
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    stalled: Arc<AtomicBool>,
    frame_seen: Arc<AtomicBool>,
    pending_visual: Arc<Mutex<Option<RangefinderUpdate>>>,
    stall_filter: LookAwayFilter,
}

fn mock_camera() -> bool {
    crate::config::test_mode() && std::env::var_os("LIVAE_TEST_CAMERA").is_none()
}

impl Session {
    pub fn start(
        data_dir: PathBuf,
        layout: MonitorLayout,
        on_state: impl Fn(GazeState) + Send + Sync + 'static,
        on_visual: impl Fn(RangefinderUpdate) + Send + Sync + 'static,
    ) -> Self {
        let now = breaks::clock().0;
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let stalled = Arc::new(AtomicBool::new(false));
        let frame_seen = Arc::new(AtomicBool::new(false));
        let pending_visual = Arc::new(Mutex::new(None));
        let visual_queued = Arc::new(AtomicBool::new(false));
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
            return Self { stop, ready, stalled, frame_seen, pending_visual, stall_filter };
        }

        if camera_denied() {
            let state = stall_filter.on_error(GazeReason::Denied);
            post_state(&stop, &on_state, state);
            return Self { stop, ready, stalled, frame_seen, pending_visual, stall_filter };
        }

        if !gaze::models_ready(&data_dir) {
            gaze::ensure_models_async(data_dir, || {});
            let state = stall_filter.on_error(GazeReason::ModelMissing);
            post_state(&stop, &on_state, state);
            return Self { stop, ready, stalled, frame_seen, pending_visual, stall_filter };
        }

        let stop_bg = stop.clone();
        let ready_bg = ready.clone();
        let stalled_bg = stalled.clone();
        let seen_bg = frame_seen.clone();
        let pv_bg = pending_visual.clone();
        let vq_bg = visual_queued.clone();
        std::thread::spawn(move || {
            let engine = match GazeEngine::load(&data_dir) {
                Ok(e) => e,
                Err(reason) => {
                    if !stop_bg.load(Ordering::Relaxed) {
                        post_state(&stop_bg, &on_state, GazeState::Degraded(reason));
                    }
                    return;
                }
            };
            if stop_bg.load(Ordering::Relaxed) {
                return;
            }
            if let Err(reason) = run_mf_loop(engine, layout, &stop_bg, &ready_bg, &stalled_bg, &seen_bg, &on_state, &on_visual, &pv_bg, &vq_bg)
                && !stop_bg.load(Ordering::Relaxed)
            {
                post_state(&stop_bg, &on_state, GazeState::Degraded(reason));
            }
        });

        Self { stop, ready, stalled, frame_seen, pending_visual, stall_filter }
    }

    pub fn check_stall(&mut self, now: f64) -> Option<GazeState> {
        if mock_camera() {
            return None;
        }
        if self.frame_seen.swap(false, Ordering::Relaxed) {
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
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---- Dynamic Media Foundation loader (zero PE hard-imports of mf*.dll) -----------------------------------------

type FnMfStartup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type FnMfShutdown = unsafe extern "system" fn() -> HRESULT;
type FnMfCreateAttributes = unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT;
type FnMfCreateMediaType = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type FnMfEnumDeviceSources = unsafe extern "system" fn(*mut c_void, *mut *mut *mut c_void, *mut u32) -> HRESULT;
type FnMfCreateSourceReader = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;

#[derive(Clone, Copy)]
struct MfApi {
    startup: FnMfStartup,
    shutdown: FnMfShutdown,
    create_attributes: FnMfCreateAttributes,
    create_media_type: FnMfCreateMediaType,
    enum_device_sources: FnMfEnumDeviceSources,
    create_source_reader: FnMfCreateSourceReader,
}

unsafe fn load_sym<T: Copy>(module: HMODULE, name: PCSTR) -> Option<T> {
    let addr = unsafe { GetProcAddress(module, name) }?;
    Some(unsafe { std::mem::transmute_copy(&addr) })
}

impl MfApi {
    /// Load Media Foundation DLLs strictly from System32 once per process (no CWD/PATH fallback, no unsafe unload).
    fn get() -> Result<Self, GazeReason> {
        static API: OnceLock<Option<MfApi>> = OnceLock::new();
        API.get_or_init(|| unsafe {
            let load_dll = |name: PCWSTR| LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok();
            let mfplat = load_dll(w!("mfplat.dll"))?;
            let mf = load_dll(w!("mf.dll"))?;
            let mfreadwrite = load_dll(w!("mfreadwrite.dll"))?;
            Some(Self {
                startup: load_sym(mfplat, s!("MFStartup"))?,
                shutdown: load_sym(mfplat, s!("MFShutdown"))?,
                create_attributes: load_sym(mfplat, s!("MFCreateAttributes"))?,
                create_media_type: load_sym(mfplat, s!("MFCreateMediaType"))?,
                enum_device_sources: load_sym(mf, s!("MFEnumDeviceSources"))?,
                create_source_reader: load_sym(mfreadwrite, s!("MFCreateSourceReaderFromMediaSource"))?,
            })
        })
        .ok_or(GazeReason::Unavailable)
    }

    fn create_attributes(&self, initial_size: u32) -> Result<IMFAttributes, GazeReason> {
        unsafe {
            let mut raw = std::ptr::null_mut();
            let hr = (self.create_attributes)(&mut raw, initial_size);
            if hr.is_err() || raw.is_null() {
                return Err(GazeReason::Unavailable);
            }
            Ok(IMFAttributes::from_raw(raw))
        }
    }

    fn create_media_type(&self) -> Result<IMFMediaType, GazeReason> {
        unsafe {
            let mut raw = std::ptr::null_mut();
            let hr = (self.create_media_type)(&mut raw);
            if hr.is_err() || raw.is_null() {
                return Err(GazeReason::Unavailable);
            }
            Ok(IMFMediaType::from_raw(raw))
        }
    }
}

struct MfGuard {
    api: MfApi,
    com_ok: bool,
    mf_ok: bool,
}

impl Drop for MfGuard {
    fn drop(&mut self) {
        unsafe {
            if self.mf_ok {
                let _ = (self.api.shutdown)();
            }
            if self.com_ok {
                CoUninitialize();
            }
        }
    }
}

fn hr_to_reason(hr: HRESULT) -> GazeReason {
    if hr == E_ACCESSDENIED { GazeReason::Denied } else { GazeReason::Unavailable }
}

#[allow(clippy::too_many_arguments)]
fn run_mf_loop(
    mut engine: GazeEngine,
    layout: MonitorLayout,
    stop: &Arc<AtomicBool>,
    ready: &Arc<AtomicBool>,
    stalled: &Arc<AtomicBool>,
    frame_seen: &Arc<AtomicBool>,
    on_state: &Arc<dyn Fn(GazeState) + Send + Sync>,
    on_visual: &Arc<dyn Fn(RangefinderUpdate) + Send + Sync>,
    pending_visual: &Arc<Mutex<Option<RangefinderUpdate>>>,
    visual_queued: &Arc<AtomicBool>,
) -> Result<(), GazeReason> {
    let api = MfApi::get()?;
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let com_ok = com_hr.is_ok();
    let mf_hr = unsafe { (api.startup)(MF_VERSION, MFSTARTUP_NOSOCKET) };
    if mf_hr.is_err() {
        if com_ok {
            unsafe { CoUninitialize() };
        }
        return Err(GazeReason::Unavailable);
    }
    let guard = MfGuard { api, com_ok, mf_ok: true };

    // Declared after `guard` so `reader` drops BEFORE `MFShutdown()` and `FreeLibrary()`.
    let reader = open_first_camera_reader(&guard.api)?;
    let (mut w, mut h, mut stride) = configure_rgb32(&guard.api, &reader)?;
    ready.store(true, Ordering::SeqCst);

    let mut filter = LookAwayFilter::new(breaks::clock().0, layout);
    let mut rgb = vec![0u8; w * h * 3];
    let mut last_processed: Option<Instant> = None;
    let mut last_sent = GazeState::Starting;

    while !stop.load(Ordering::Relaxed) {
        let mut flags = 0u32;
        let mut sample = None;
        let res = unsafe {
            reader.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                None,
                Some(&mut flags),
                None,
                Some(&mut sample),
            )
        };
        if let Err(e) = res {
            return Err(hr_to_reason(e.code()));
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if (flags & (MF_SOURCE_READERF_ERROR.0 as u32 | MF_SOURCE_READERF_ENDOFSTREAM.0 as u32)) != 0 {
            return Err(GazeReason::Unavailable);
        }
        if (flags & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32)) != 0 {
            let (nw, nh, nstride) = current_format(&reader)?;
            w = nw;
            h = nh;
            stride = nstride;
            rgb.resize(w * h * 3, 0);
        }
        let Some(sample) = sample else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        let now_inst = Instant::now();
        if last_processed.is_some_and(|t| now_inst.duration_since(t) < FRAME_INTERVAL) {
            continue;
        }
        last_processed = Some(now_inst);

        let Ok(buf) = (unsafe { sample.ConvertToContiguousBuffer() }) else { continue };
        let mut ptr = std::ptr::null_mut();
        let mut cur_len = 0u32;
        if unsafe { buf.Lock(&mut ptr, None, Some(&mut cur_len)) }.is_err() {
            continue;
        }
        let abs_stride = stride.unsigned_abs() as usize;
        let copied = if !ptr.is_null() && abs_stride >= w * 4 && (cur_len as usize) >= abs_stride * h {
            let bottom_up = stride < 0;
            for y in 0..h {
                let src_y = if bottom_up { h - 1 - y } else { y };
                let row = unsafe { std::slice::from_raw_parts(ptr.add(src_y * abs_stride), w * 4) };
                let dst = &mut rgb[y * w * 3..(y + 1) * w * 3];
                for (px, out) in row.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<3>().0.iter_mut()) {
                    // RGB32 in Media Foundation is B,G,R,X in memory.
                    out[0] = px[2];
                    out[1] = px[1];
                    out[2] = px[0];
                }
            }
            true
        } else {
            false
        };
        let _ = unsafe { buf.Unlock() };
        if !copied {
            continue;
        }

        frame_seen.store(true, Ordering::Relaxed);
        let (obs, mesh) = engine.analyze_rgb_visual(&rgb, w, h);
        let mesh = mesh.filter(rangefinder::is_valid_mesh);
        let state = filter.update(breaks::clock().0, obs);
        let recovered = stalled.swap(false, Ordering::SeqCst);
        if state != last_sent || recovered {
            last_sent = state;
            post_state(stop, on_state, state);
        }
        let luma_u8 = rangefinder::build_rangefinder_luma(&rgb, w, h, mesh.as_ref());
        let invalidated = mesh.is_none();
        post_visual(stop, pending_visual, visual_queued, on_visual, RangefinderUpdate { mesh, luma_u8, invalidated });
    }
    Ok(())
}

fn open_first_camera_reader(api: &MfApi) -> Result<IMFSourceReader, GazeReason> {
    unsafe {
        let attrs = api.create_attributes(1)?;
        attrs
            .SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)
            .map_err(|_| GazeReason::Unavailable)?;

        let mut devices_ptr: *mut *mut c_void = std::ptr::null_mut();
        let mut count = 0u32;
        let hr = (api.enum_device_sources)(attrs.as_raw(), &mut devices_ptr, &mut count);
        if hr.is_err() {
            return Err(hr_to_reason(hr));
        }
        if count == 0 || devices_ptr.is_null() {
            if !devices_ptr.is_null() {
                CoTaskMemFree(Some(devices_ptr as _));
            }
            return Err(GazeReason::Unavailable);
        }
        let slice = std::slice::from_raw_parts(devices_ptr, count as usize);
        let mut first: Option<IMFActivate> = None;
        for (i, &raw) in slice.iter().enumerate() {
            if !raw.is_null() {
                let act = IMFActivate::from_raw(raw);
                if i == 0 {
                    first = Some(act);
                }
                // Non-zero items drop here, releasing their COM refcount cleanly.
            }
        }
        CoTaskMemFree(Some(devices_ptr as _));

        let activate = first.ok_or(GazeReason::Unavailable)?;
        let source: IMFMediaSource = activate.ActivateObject().map_err(|e| hr_to_reason(e.code()))?;

        let reader_attrs = api.create_attributes(1).ok();
        if let Some(ra) = reader_attrs.as_ref() {
            let _ = ra.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
        }
        let mut reader_raw = std::ptr::null_mut();
        let hr = (api.create_source_reader)(
            source.as_raw(),
            reader_attrs.as_ref().map_or(std::ptr::null_mut(), |a| a.as_raw()),
            &mut reader_raw,
        );
        if hr.is_err() || reader_raw.is_null() {
            return Err(hr_to_reason(hr));
        }
        Ok(IMFSourceReader::from_raw(reader_raw))
    }
}

fn configure_rgb32(api: &MfApi, reader: &IMFSourceReader) -> Result<(usize, usize, i32), GazeReason> {
    unsafe {
        // Ask Media Foundation's video processor to deliver RGB32 at 640x480 if supported, else native size.
        let mt = api.create_media_type()?;
        let _ = mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
        let _ = mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32);
        let _ = mt.SetUINT64(&MF_MT_FRAME_SIZE, (640u64 << 32) | 480u64);
        if reader.SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &mt).is_err() {
            let mt2 = api.create_media_type()?;
            let _ = mt2.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
            let _ = mt2.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32);
            reader
                .SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &mt2)
                .map_err(|_| GazeReason::Unavailable)?;
        }
        current_format(reader)
    }
}

fn current_format(reader: &IMFSourceReader) -> Result<(usize, usize, i32), GazeReason> {
    unsafe {
        let actual = reader
            .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            .map_err(|_| GazeReason::Unavailable)?;
        let size = actual.GetUINT64(&MF_MT_FRAME_SIZE).map_err(|_| GazeReason::Unavailable)?;
        let w = (size >> 32) as usize;
        let h = (size & 0xFFFF_FFFF) as usize;
        if w < 16 || h < 16 {
            return Err(GazeReason::Unavailable);
        }
        let stride = actual
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map(|v| v as i32)
            .unwrap_or((w * 4) as i32);
        Ok((w, h, stride))
    }
}
