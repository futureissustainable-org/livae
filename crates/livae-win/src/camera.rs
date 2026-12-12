//! Windows webcam capture for `BreakMode::LookAway`, via Media Foundation (`IMFSourceReader`).
//!
//! Strictly active only while a look-away break is on screen: started in `breaks::show` and stopped
//! immediately on `breaks::hide` / `close_now` / lock / sleep / quit so the webcam LED turns off right away.
//! Frames are converted in-memory into a reusable RGB buffer at 6 Hz, analyzed locally in `livae_core::gaze`,
//! and never retained or written to disk.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use livae_core::breaks::{self, GazeReason, GazeState};
use livae_core::gaze::{self, GazeEngine, LookAwayFilter, MonitorLayout};
use windows::core::{w, Interface};
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFMediaSource, IMFMediaType, IMFSourceReader, MFCreateAttributes,
    MFCreateMediaType, MFCreateSourceReaderFromMediaSource, MFEnumDeviceSources, MFShutdown,
    MFStartup, MFVideoFormat_RGB32, MFMediaType_Video, MFSTARTUP_NOSOCKET, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

const FRAME_INTERVAL: Duration = Duration::from_millis(166);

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

/// Active camera tracking handle for one look-away break. Dropping stops capture and frees models.
pub struct Session {
    stop: Arc<AtomicBool>,
    frame_seen: Arc<AtomicBool>,
    stall_filter: LookAwayFilter,
}

impl Session {
    pub fn start(data_dir: PathBuf, layout: MonitorLayout, on_state: impl Fn(GazeState) + Send + Sync + 'static) -> Self {
        let now = breaks::clock().0;
        let stop = Arc::new(AtomicBool::new(false));
        let frame_seen = Arc::new(AtomicBool::new(false));
        let on_state: Arc<dyn Fn(GazeState) + Send + Sync> = Arc::new(on_state);
        let mut stall_filter = LookAwayFilter::new(now, layout);

        // A `--test` copy never opens the real webcam; `LIVAE_TEST_GAZE` picks any deterministic UI state.
        if crate::config::test_mode() {
            let state = match std::env::var("LIVAE_TEST_GAZE").ok().as_deref() {
                Some("away") => GazeState::LookingAway,
                Some("down") => GazeState::GlancingDown,
                Some("dark") => GazeState::Degraded(GazeReason::TooDark),
                Some("denied") => GazeState::Degraded(GazeReason::Denied),
                Some("starting") => GazeState::Starting,
                _ => GazeState::LookingAtScreen,
            };
            let cb = on_state.clone();
            crate::app::on_main(move || cb(state));
            return Self { stop, frame_seen, stall_filter };
        }

        if camera_denied() {
            let state = stall_filter.on_error(GazeReason::Denied);
            let cb = on_state.clone();
            crate::app::on_main(move || cb(state));
            return Self { stop, frame_seen, stall_filter };
        }

        if !gaze::models_ready(&data_dir) {
            gaze::ensure_models_async(data_dir, || {});
            let state = stall_filter.on_error(GazeReason::ModelMissing);
            let cb = on_state.clone();
            crate::app::on_main(move || cb(state));
            return Self { stop, frame_seen, stall_filter };
        }

        let stop_bg = stop.clone();
        let seen_bg = frame_seen.clone();
        std::thread::spawn(move || {
            let engine = match GazeEngine::load(&data_dir) {
                Ok(e) => e,
                Err(reason) => {
                    if !stop_bg.load(Ordering::Relaxed) {
                        let cb = on_state.clone();
                        crate::app::on_main(move || cb(GazeState::Degraded(reason)));
                    }
                    return;
                }
            };
            if stop_bg.load(Ordering::Relaxed) {
                return;
            }
            if let Err(reason) = run_mf_loop(engine, layout, now, &stop_bg, &seen_bg, &on_state)
                && !stop_bg.load(Ordering::Relaxed)
            {
                let cb = on_state.clone();
                crate::app::on_main(move || cb(GazeState::Degraded(reason)));
            }
        });

        Self { stop, frame_seen, stall_filter }
    }

    pub fn check_stall(&mut self, now: f64) -> Option<GazeState> {
        if crate::config::test_mode() {
            return None;
        }
        if self.frame_seen.swap(false, Ordering::Relaxed) {
            self.stall_filter = LookAwayFilter::new(now - LookAwayFilter::WARMUP_SECS, MonitorLayout::default());
            return None;
        }
        let s = self.stall_filter.check_stall(now);
        matches!(s, GazeState::Degraded(GazeReason::Stalled)).then_some(s)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

struct MfGuard {
    com_ok: bool,
    mf_ok: bool,
}

impl Drop for MfGuard {
    fn drop(&mut self) {
        unsafe {
            if self.mf_ok {
                let _ = MFShutdown();
            }
            if self.com_ok {
                CoUninitialize();
            }
        }
    }
}

fn run_mf_loop(
    mut engine: GazeEngine,
    layout: MonitorLayout,
    started_at: f64,
    stop: &AtomicBool,
    frame_seen: &AtomicBool,
    on_state: &Arc<dyn Fn(GazeState) + Send + Sync>,
) -> Result<(), GazeReason> {
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let com_ok = com_hr.is_ok();
    let mf_res = unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) };
    if mf_res.is_err() {
        if com_ok {
            unsafe { CoUninitialize() };
        }
        return Err(GazeReason::Unavailable);
    }
    let _guard = MfGuard { com_ok, mf_ok: true };

    let reader = open_first_camera_reader()?;
    let (w, h, stride) = configure_rgb32(&reader)?;

    let mut filter = LookAwayFilter::new(started_at, layout);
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
            return Err(if e.code() == E_ACCESSDENIED { GazeReason::Denied } else { GazeReason::Unavailable });
        }
        if stop.load(Ordering::Relaxed) {
            break;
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
        let obs = engine.analyze_rgb(&rgb, w, h);
        let state = filter.update(breaks::clock().0, obs);
        if state != last_sent {
            last_sent = state;
            let cb = on_state.clone();
            crate::app::on_main(move || cb(state));
        }
    }
    Ok(())
}

fn open_first_camera_reader() -> Result<IMFSourceReader, GazeReason> {
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1).map_err(|_| GazeReason::Unavailable)?;
        let attrs = attrs.ok_or(GazeReason::Unavailable)?;
        attrs
            .SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)
            .map_err(|_| GazeReason::Unavailable)?;

        let mut devices_ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        MFEnumDeviceSources(&attrs, &mut devices_ptr, &mut count).map_err(|e| {
            if e.code() == E_ACCESSDENIED { GazeReason::Denied } else { GazeReason::Unavailable }
        })?;
        if count == 0 || devices_ptr.is_null() {
            if !devices_ptr.is_null() {
                CoTaskMemFree(Some(devices_ptr as _));
            }
            return Err(GazeReason::Unavailable);
        }
        let slice = std::slice::from_raw_parts_mut(devices_ptr, count as usize);
        let first = slice[0].take();
        for item in slice.iter_mut() {
            let _ = item.take();
        }
        CoTaskMemFree(Some(devices_ptr as _));

        let activate = first.ok_or(GazeReason::Unavailable)?;
        let source: IMFMediaSource = activate.ActivateObject().map_err(|e| {
            if e.code() == E_ACCESSDENIED { GazeReason::Denied } else { GazeReason::Unavailable }
        })?;

        let mut reader_attrs = None;
        MFCreateAttributes(&mut reader_attrs, 1).map_err(|_| GazeReason::Unavailable)?;
        if let Some(ra) = reader_attrs.as_ref() {
            let _ = ra.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
        }
        MFCreateSourceReaderFromMediaSource(&source, reader_attrs.as_ref()).map_err(|e| {
            if e.code() == E_ACCESSDENIED { GazeReason::Denied } else { GazeReason::Unavailable }
        })
    }
}

fn configure_rgb32(reader: &IMFSourceReader) -> Result<(usize, usize, i32), GazeReason> {
    unsafe {
        // Ask Media Foundation's video processor to deliver RGB32 at 640x480 if supported, else native size.
        let mt: IMFMediaType = MFCreateMediaType().map_err(|_| GazeReason::Unavailable)?;
        let _ = mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
        let _ = mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32);
        let _ = mt.SetUINT64(&MF_MT_FRAME_SIZE, (640u64 << 32) | 480u64);
        if reader.SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &mt).is_err() {
            // Fallback: keep camera's native frame size, ask only for RGB32 conversion.
            let mt2: IMFMediaType = MFCreateMediaType().map_err(|_| GazeReason::Unavailable)?;
            let _ = mt2.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
            let _ = mt2.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32);
            reader
                .SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &mt2)
                .map_err(|_| GazeReason::Unavailable)?;
        }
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
        let _ = actual.cast::<IMFMediaType>();
        Ok((w, h, stride))
    }
}
