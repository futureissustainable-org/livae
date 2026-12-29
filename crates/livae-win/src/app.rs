//! App start: one instance per session, the hidden main window (tray icon, clipboard listener, timers, lock, sleep
//! and display power for the breaks, work handed over from other threads), the global shortcuts, the test flags and
//! the message loop.
//!
//! Flags: `--show` opens the launcher, `--clipboard` the clipboard, `--query <text>` fills the open panel's field;
//! sent to an already running Livae they open its panel. `--break mini|long` shows a break at once, `--journal
//! [file]` the journal on `journal-test.md` in the data folder (seeded from `file`); with `--game run|board` it
//! opens on that game. `--snooze-pill [seconds]` (test copies) shows the snooze capsule counting down, and the test note
//! when it runs out. `--test` makes a throwaway copy (see config.rs), `--offscreen` keeps its windows off every screen, `--dump <file>` writes what the open panel
//! shows and quits. `--install-startup` / `--remove-startup` add or remove the Startup-folder shortcut; `--quit`
//! closes Livae. `--year` opens the year board; `--streak` chooses its habit tab and `--hover YYYY-MM-DD` its card.

use std::io::Write;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use livae_core::settings::{BreakMode, EveningFlow, Settings};
use windows::core::w;
use windows::Win32::Foundation::{GetLastError, SetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WIN32_ERROR, WPARAM};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{RegisterPowerSettingNotification, UnregisterPowerSettingNotification, HPOWERNOTIFY, POWERBROADCAST_SETTING};
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{breaks, clipboard, config, expand, gate, glass, hotkeys, journal, launcher, liquid, night, pill, shell, sleep, sound, tray, update, year};

const WM_RUN: u32 = WM_APP + 2;
const WM_HOTKEY_PRESSED: u32 = WM_APP + 3;
/// Sent by a second start: wparam 1 = launcher, 2 = clipboard, 3 = year.
const WM_FORWARD: u32 = WM_APP + 4;

const T_RETRY: usize = 1;
const T_PASTE: usize = 2;
const T_INDEX: usize = 3;
const T_DUMP: usize = 4;
const T_REOPEN: usize = 8;
const T_BLINK: usize = 5;
const T_BREAKS: usize = 6;
const T_JOURNAL: usize = 7;
const T_SLEEP: usize = 9;
const T_NIGHT: usize = 10;

static MAIN: AtomicIsize = AtomicIsize::new(0);
/// The display on/off notification, unregistered when Livae quits.
static DISPLAY_NOTIFY: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

pub fn main_hwnd() -> HWND {
    HWND(MAIN.load(Ordering::SeqCst) as _)
}

/// True for any window of this process (our panels, the tray menu).
pub fn is_ours(hwnd: HWND) -> bool {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid == GetCurrentProcessId()
    }
}

type Job = Box<dyn FnOnce() + Send>;

fn queue() -> &'static Mutex<Vec<Job>> {
    static Q: OnceLock<Mutex<Vec<Job>>> = OnceLock::new();
    Q.get_or_init(Default::default)
}

/// Run `f` on the UI thread soon, outside whatever is running now (background results, deferred UI steps).
pub fn on_main(f: impl FnOnce() + Send + 'static) {
    if let Ok(mut q) = queue().lock() {
        q.push(Box::new(f));
    }
    unsafe {
        let _ = PostMessageW(Some(main_hwnd()), WM_RUN, WPARAM(0), LPARAM(0));
    }
}

pub fn post_hotkey(id: u32) {
    unsafe {
        let _ = PostMessageW(Some(main_hwnd()), WM_HOTKEY_PRESSED, WPARAM(id as usize), LPARAM(0));
    }
}

/// Press Ctrl+V a moment from now, once the app we handed the focus back to is in front.
pub fn paste_soon() {
    unsafe {
        let _ = SetTimer(Some(main_hwnd()), T_PASTE, 70, None);
    }
}

/// Start the caret blink in Windows' own time (it stops itself when no panel is open). With blinking turned off in
/// Windows the caret stands still.
pub fn blink_on() {
    let every = unsafe { GetCaretBlinkTime() };
    arm(T_BLINK, (1..u32::MAX).contains(&every).then_some(every.clamp(200, 1200)));
}

/// Set one of the main window's timers to `ms` from now, or stop it.
fn arm(timer: usize, ms: Option<u32>) {
    let hwnd = main_hwnd();
    if hwnd.is_invalid() {
        return;
    }
    unsafe {
        match ms {
            Some(ms) => {
                let _ = SetTimer(Some(hwnd), timer, ms, None);
            }
            None => {
                let _ = KillTimer(Some(hwnd), timer);
            }
        }
    }
}

/// Reschedule `T_BREAKS` from `breaks::next_tick_ms()` and `pill::active()` (0 wakeups/hr when disabled/away and no pill).
pub fn reschedule_breaks() {
    let ms = if pill::active() || (config::test_mode() && config::flag("--update-now")) {
        Some(1000)
    } else {
        breaks::next_tick_ms()
    };
    arm(T_BREAKS, ms);
}

/// Reschedule `T_JOURNAL` to the exact journal deadline (0 wakeups/hr when disabled).
pub fn reschedule_journal() {
    arm(T_JOURNAL, journal::next_check_ms());
}

/// Reschedule `T_SLEEP` to the exact sleep-nudge deadline (0 wakeups/hr when disabled).
pub fn reschedule_sleep() {
    arm(T_SLEEP, sleep::next_check_ms());
}

/// Look at night shift again in `ms`; None leaves it to the housekeeping tick.
pub fn night_in(ms: Option<u32>) {
    arm(T_NIGHT, ms);
}

fn reschedule_retry() {
    // 5 s only while retrying a contended shortcut; 30 s idle (120/hr vs 720/hr).
    arm(T_RETRY, Some(if !config::test_mode() && hotkeys::taken() { 5_000 } else { 30_000 }));
}

pub fn open_settings() {
    config::ensure_file();
    shell::edit(&config::settings_path());
}

/// A line for whoever started us from a console (`--install-startup` over SSH): our stdout when redirected,
/// else the parent's console.
fn say(msg: &str) {
    // A GUI program's stdout is often no handle at all, and Rust then drops writes silently: check first.
    let piped = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
    if piped {
        let mut out = std::io::stdout();
        let _ = writeln!(out, "{msg}");
        let _ = out.flush();
        return;
    }
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS).is_ok()
            && let Ok(mut con) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
                let _ = writeln!(con, "{msg}");
            }
    }
}

/// The real Livae's main window class; a `--test` copy uses its own, so it is never taken for the running app.
fn main_class() -> windows::core::PCWSTR {
    if config::test_mode() { w!("LivaeTestMain") } else { w!("LivaeMain") }
}

fn find_running() -> Option<HWND> {
    unsafe { FindWindowW(w!("LivaeMain"), None).ok().filter(|h| !h.is_invalid()) }
}

/// Quit the usual way (the tray's Quit, an update taking over).
pub fn quit() {
    unsafe {
        let _ = DestroyWindow(main_hwnd());
    }
}

pub fn run() {
    // The updater tries a downloaded copy with this before it takes the old one's place.
    if config::flag("--version") {
        say(&livae_core::update::version_line());
        return;
    }
    if livae_core::gate::is_host_call() {
        gate::serve();
        return;
    }
    gate::install_manifest();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // COM for the shell, plus OLE for dragging rows out of the search.
        let _ = OleInitialize(None);
    }
    for (flag, install) in [("--install-startup", true), ("--remove-startup", false)] {
        if config::flag(flag) {
            let code = match shell::startup_link(install) {
                Ok(p) => {
                    say(&format!("{} {}", if install { "Created" } else { "Removed" }, p.display()));
                    0
                }
                Err(e) => {
                    say(&format!("Livae {flag} failed: {e}"));
                    1
                }
            };
            std::process::exit(code);
        }
    }
    if config::flag("--quit") {
        if let Some(h) = find_running() {
            unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    update::wait_for_old();
    if !config::test_mode() {
        // One Livae per session. A second start hands its --show / --clipboard to the first and exits.
        // The handle stays open (and the name taken) until the process ends.
        let exists = unsafe {
            SetLastError(WIN32_ERROR(0));
            let _mutex = CreateMutexW(None, true, w!("Local\\Livae.SingleInstance"));
            GetLastError() == ERROR_ALREADY_EXISTS
        };
        if exists {
            let which = if config::flag("--year") { 3 } else if config::flag("--clipboard") { 2 } else if config::flag("--show") { 1 } else { 0 };
            if let (Some(h), true) = (find_running(), which > 0) {
                unsafe {
                    let _ = AllowSetForegroundWindow(windows::Win32::UI::WindowsAndMessaging::ASFW_ANY);
                    let _ = PostMessageW(Some(h), WM_FORWARD, WPARAM(which), LPARAM(0));
                }
            }
            return;
        }
    }

    let hwnd = unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_proc),
            hInstance: instance.into(),
            lpszClassName: main_class(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        glass::register();
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::SeqCst);
        CreateWindowExW(WS_EX_TOOLWINDOW, main_class(), w!("Livae"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance.into()), None).unwrap_or_default()
    };
    MAIN.store(hwnd.0 as isize, Ordering::SeqCst);

    config::ensure_file();
    // Liquid Glass: the GPU device is made now, on its own thread, so no panel waits for it later.
    if config::liquid_glass() {
        liquid::start();
        // A test copy opens its panel at once: give the device a moment so the check sees the glass in use.
        if config::test_mode() {
            liquid::wait(std::time::Duration::from_secs(10));
        }
    }
    if config::test_mode() && let Some(n) = config::value("--liquid-bench").and_then(|v| v.parse::<u32>().ok()) {
        glass::liquid_bench(n);
        return;
    }
    launcher::install();
    clipboard::install();
    config::with(expand::apply);
    breaks::install();
    if !config::test_mode() {
        tray::refresh();
        hotkeys::install();
        config::with(hotkeys::apply);
        tray::refresh();
        unsafe {
            let _ = AddClipboardFormatListener(hwnd);
            // Lock and unlock, and the displays going off: time away for the breaks.
            let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
            if let Ok(h) = RegisterPowerSettingNotification(windows::Win32::Foundation::HANDLE(hwnd.0), &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE) {
                DISPLAY_NOTIFY.store(h.0, Ordering::SeqCst);
            }
        }
    }
    unsafe {
        let _ = SetTimer(Some(hwnd), T_INDEX, 10 * 60 * 1000, None);
    }
    journal::install();
    sleep::install();
    night::check();
    reschedule_retry();
    reschedule_breaks();
    reschedule_journal();
    reschedule_sleep();
    // A test copy leaves the real devices and Equalizer APO alone unless a check asks for them.
    if !config::test_mode() || std::env::var_os("LIVAE_TEST_SOUND").is_some() {
        sound::install();
    }

    update::start();

    if config::flag("--clipboard") {
        clipboard::show();
    } else if config::flag("--show") {
        launcher::show();
    }
    if let Some(q) = config::value("--query") {
        if config::flag("--clipboard") { clipboard::set_query(&q) } else { launcher::set_query(&q) }
    }
    if let Some(kind) = config::value("--break") {
        if kind == "look-away" {
            breaks::show_test_look_away();
        } else {
            breaks::show_test(kind == "long");
        }
    }
    // `--game <id>` opens the test note too, then that game in it.
    let game = config::value("--game").and_then(|id| livae_core::games::view::Place::from_id(&id));
    if config::flag("--journal") || game.is_some() {
        journal::show_test(config::value("--journal").filter(|v| !v.starts_with("--")).map(std::path::PathBuf::from));
    }
    if let Some(id) = game {
        journal::show_game_test(id);
    }
    if config::test_mode() && config::flag("--snooze-pill") {
        pill::show_test(config::value("--snooze-pill").and_then(|v| v.parse().ok()));
    }
    if config::flag("--sleep-nudge") {
        sleep::show_test(config::value("--sleep-nudge").and_then(|v| v.parse().ok()));
    }
    if config::flag("--year") {
        year::show_test();
    }
    // `--toast <text>` (test copies): the toast, as a copy shows it.
    if config::test_mode() && let Some(text) = config::value("--toast") {
        glass::toast(&text, glass::cursor());
    }
    if config::test_mode() && config::flag("--update-notice") {
        update::show_test();
    }
    if config::flag("--dump") {
        let _ = START.set(Instant::now());
        unsafe {
            let _ = SetTimer(Some(hwnd), T_DUMP, 250, None);
        }
    }
    // `--reopen N` (test copies): close and open the launcher N more times, 1.2 s apart, then quit; with LIVAE_PERF
    // each opening adds its time, for open-time checks. `--reopen 0`: quit after 1.2 s, once the motion settled.
    if config::test_mode() && let Some(n) = config::value("--reopen").and_then(|v| v.parse::<u32>().ok()) {
        REOPEN.store(n * 2, Ordering::SeqCst);
        unsafe {
            let _ = SetTimer(Some(hwnd), T_REOPEN, 1200, None);
        }
    }

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

static START: OnceLock<Instant> = OnceLock::new();

/// `--reopen`: closes and opens left.
static REOPEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn reopen_tick() {
    let left = REOPEN.load(Ordering::SeqCst);
    if left == 0 {
        test_quit();
        return;
    }
    REOPEN.store(left - 1, Ordering::SeqCst);
    if left.is_multiple_of(2) { launcher::hide() } else { launcher::show() }
}

/// `--dump`: once the launcher has its apps and file index (or after 15 s), a break has faded in (or after 5 s), or
/// the evening's light rests (or after 15 s), write what the open panel shows.
fn dump_tick() {
    let clip = config::flag("--clipboard");
    let waited = START.get().map_or(0, |s| s.elapsed().as_secs());
    let mut text = if config::flag("--sound") {
        if waited < 2 {
            return;
        }
        sound::dump()
    } else if config::flag("--year") {
        year::dump()
    } else if config::flag("--break") {
        if !breaks::settled() && waited < 5 {
            return;
        }
        breaks::dump()
    } else if config::flag("--snooze-pill") {
        pill::dump()
    } else if config::flag("--sleep-nudge") {
        if !sleep::settled() && waited < 15 {
            return;
        }
        sleep::dump()
    } else if config::flag("--journal") || config::flag("--game") {
        if !journal::settled() && waited < 15 {
            return;
        }
        journal::dump()
    } else {
        if !clip && !launcher::ready() && waited < 15 {
            return;
        }
        if clip { clipboard::dump() } else { launcher::dump() }
    };
    let own = ["--year", "--break", "--journal", "--game", "--snooze-pill", "--sleep-nudge", "--sound"].iter().any(|f| config::flag(f));
    if !clip && !own && !launcher::ready() {
        text.push_str("# not ready after 15 s\n");
    }
    match config::value("--dump").filter(|v| !v.starts_with("--")) {
        Some(path) => {
            let _ = std::fs::write(path, text);
        }
        None => say(text.trim_end()),
    }
    test_quit();
}

/// A test copy ends at once, its output written: an offscreen copy started over SSH draws into Direct2D bitmap
/// targets, and releasing those while Windows tears the process down crashed it (08.11.2026). Livae itself quits
/// the usual way.
fn test_quit() {
    if config::test_mode() {
        unsafe {
            let _ = windows::Win32::System::Threading::TerminateProcess(windows::Win32::System::Threading::GetCurrentProcess(), 0);
        }
    }
    unsafe { PostQuitMessage(0) };
}

/// Change the settings from the tray menu, then tell every part what changed.
fn change(f: impl FnOnce(&mut Settings)) {
    let (before, after) = config::update(f);
    apply_settings(&before, &after);
}

fn apply_settings(before: &Settings, after: &Settings) {
    if before.launcher != after.launcher || before.clipboard != after.clipboard || before.hotkeys != after.hotkeys {
        hotkeys::apply(after);
    }
    if before.expansion != after.expansion || before.snippets != after.snippets {
        expand::apply(after);
    }
    launcher::settings_changed(before, after);
    clipboard::settings_changed(before, after);
    sound::settings_changed(before, after);
    if before.breaks != after.breaks {
        breaks::settings_changed();
    }
    if before.journal != after.journal {
        reschedule_journal();
    }
    if before.sleep != after.sleep {
        sleep::settings_changed();
        reschedule_sleep();
    }
    if before.night_shift != after.night_shift {
        night::settings_changed(&before.night_shift, &after.night_shift);
    }
    if after.breaks.enabled && after.breaks.mode == BreakMode::LookAway && !config::test_mode() {
        livae_core::gaze::ensure_models_async(config::data_dir(), || {});
    }
}

/// Adaptive housekeeping tick: settings edited on disk, shortcuts another app released, the tray state.
fn tick() {
    let reloaded = config::reload();
    // The Liquid Glass switch: the device is made when it is turned on and freed when it is turned off.
    if config::liquid_glass() { liquid::start() } else { liquid::stop() }
    if let Some((before, after)) = reloaded {
        apply_settings(&before, &after);
    }
    night::check();
    update::tick();
    if !config::test_mode() {
        hotkeys::retry();
    }
    tray::refresh();
    reschedule_retry();
}

/// The launcher's command: night shift off for tonight or back on; turned on when it was off altogether.
pub fn toggle_night() {
    if config::with(|s| s.night_shift.enabled) { night::toggle_tonight() } else { change(|s| s.night_shift.enabled = true) }
    glass::toast(&format!("Night shift: {}", night::status_line()), glass::cursor());
}

fn command(cmd: u32) {
    match cmd {
        tray::SEARCH => launcher::show(),
        tray::CLIPBOARD => clipboard::show(),
        tray::PAUSE => {
            clipboard::toggle_paused();
            tray::refresh();
        }
        tray::SETTINGS => open_settings(),
        tray::JOURNAL => journal::show(),
        tray::YEAR => year::show(),
        tray::BREAK_NOW => breaks::start_now(),
        tray::BREAK_SKIP => breaks::skip_to_next_break(),
        tray::BREAK_PAUSE_HOUR => breaks::pause_for(60),
        tray::BREAK_PAUSE_MORNING => breaks::pause_until_morning(),
        tray::BREAK_RESUME => breaks::resume(),
        tray::SLEEP_SHOW => sleep::show(),
        tray::SLEEP_OFF => {
            sleep::dismiss_tonight();
            reschedule_sleep();
            tray::refresh();
        }
        tray::NIGHT_TONIGHT => night::toggle_tonight(),
        // Each turns what the menu showed, also when the file was edited since.
        tray::BREAK_LOOK_AWAY => {
            let mode = if config::with(|s| s.breaks.mode) == BreakMode::LookAway { BreakMode::Standard } else { BreakMode::LookAway };
            change(|s| s.breaks.mode = mode);
        }
        tray::GAME => {
            let evening = if config::with(|s| s.journal.evening) == EveningFlow::JournalOnly { EveningFlow::default() } else { EveningFlow::JournalOnly };
            change(|s| s.journal.evening = evening);
        }
        tray::NIGHT_TOGGLE => {
            let on = !config::with(|s| s.night_shift.enabled);
            change(|s| s.night_shift.enabled = on);
        }
        tray::EQ_TOGGLE => {
            let on = !config::with(|s| s.sound.eq);
            change(|s| s.sound.eq = on);
        }
        tray::EQ_COMPARE => {
            let on = !config::with(|s| s.sound.bypass);
            change(|s| s.sound.bypass = on);
        }
        tray::EQ_EDIT => open_settings(),
        tray::EQ_APO => sound::open_configurator(),
        tray::UPDATE => update::install(),
        tray::UPDATE_PAGE => update::open_page(),
        tray::UPDATE_SKIP => update::skip(),
        tray::UPDATE_CHECK => update::check_now(),
        tray::QUIT => quit(),
        _ => {}
    }
}

extern "system" fn main_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            tray::WM_TRAY => {
                let event = (lparam.0 & 0xFFFF) as u32;
                if event == WM_LBUTTONUP || event == WM_RBUTTONUP {
                    command(tray::menu(hwnd));
                }
                LRESULT(0)
            }
            WM_CLIPBOARDUPDATE => {
                clipboard::changed();
                LRESULT(0)
            }
            WM_TIMER => {
                match wparam.0 {
                    T_RETRY => tick(),
                    T_PASTE => {
                        let _ = KillTimer(Some(hwnd), T_PASTE);
                        clipboard::send_paste();
                    }
                    // Not while nobody is here: opening the search walks the folders again when the index is old.
                    T_INDEX if breaks::idle_seconds() < 600.0 => launcher::refresh_index(),
                    T_DUMP => dump_tick(),
                    T_REOPEN => reopen_tick(),
                    T_BLINK => {
                        let a = launcher::blink();
                        let b = clipboard::blink();
                        if !a && !b {
                            let _ = KillTimer(Some(hwnd), T_BLINK);
                        }
                    }
                    T_BREAKS => {
                        let due = breaks::due();
                        breaks::tick();
                        // The tray's dot says a break is due while the warning counts down.
                        if breaks::due() != due {
                            tray::refresh();
                        }
                        if config::test_mode() && config::flag("--update-now") {
                            update::test_tick();
                        }
                        // The same second drives the snooze capsule's countdown.
                        pill::tick();
                        reschedule_breaks();
                    }
                    T_JOURNAL => {
                        journal::check();
                        reschedule_journal();
                    }
                    T_SLEEP => {
                        sleep::check();
                        reschedule_sleep();
                        tray::refresh();
                    }
                    T_NIGHT => {
                        night::check();
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_RUN => {
                let jobs: Vec<Job> = queue().lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
                for job in jobs {
                    job();
                }
                LRESULT(0)
            }
            WM_HOTKEY_PRESSED => {
                match hotkeys::target(wparam.0 as u32) {
                    Some(hotkeys::Target::Launcher) => launcher::toggle(),
                    Some(hotkeys::Target::Clipboard) => clipboard::toggle(),
                    Some(hotkeys::Target::Command(command)) => run_command(command, GetForegroundWindow()),
                    None => {}
                }
                LRESULT(0)
            }
            expand::WM_EXPAND => {
                expand::flush();
                LRESULT(0)
            }
            WM_FORWARD => {
                match wparam.0 {
                    1 => launcher::show(),
                    2 => clipboard::show(),
                    3 => year::show(),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                tray::refresh();
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DISPLAYCHANGE => {
                launcher::hide();
                clipboard::hide();
                night::look_again();
                LRESULT(0)
            }
            WM_WTSSESSION_CHANGE => {
                match wparam.0 as u32 {
                    WTS_SESSION_LOCK => breaks::set_locked(true),
                    WTS_SESSION_UNLOCK => {
                        breaks::set_locked(false);
                        night::look_again();
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_POWERBROADCAST => {
                match wparam.0 as u32 {
                    PBT_APMSUSPEND => breaks::set_asleep(true),
                    PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                        breaks::set_asleep(false);
                        journal::check();
                        reschedule_journal();
                        sleep::check();
                        reschedule_sleep();
                        night::look_again();
                    }
                    PBT_POWERSETTINGCHANGE => {
                        // The console display: 0 off, 1 on, 2 dimmed.
                        if let Some(p) = (lparam.0 as *const POWERBROADCAST_SETTING).as_ref()
                            && p.PowerSetting == GUID_CONSOLE_DISPLAY_STATE && p.DataLength >= 1 {
                                breaks::set_displays_off(p.Data[0] == 0);
                                if p.Data[0] != 0 {
                                    night::look_again();
                                }
                            }
                    }
                    _ => {}
                }
                LRESULT(1)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                expand::stop();
                night::restore();
                if !config::test_mode() {
                    tray::remove();
                    let _ = RemoveClipboardFormatListener(hwnd);
                    let _ = WTSUnRegisterSessionNotification(hwnd);
                    let notify = DISPLAY_NOTIFY.swap(0, Ordering::SeqCst);
                    if notify != 0 {
                        let _ = UnregisterPowerSettingNotification(HPOWERNOTIFY(notify));
                    }
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            m if m != 0 && m == TASKBAR_CREATED.load(Ordering::SeqCst) => {
                // Explorer restarted: the tray icon is gone until we add it again.
                tray::add_again();
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Both launcher rows and global shortcuts use the same main-thread action route.
pub fn run_command(command: livae_core::commands::Command, front: HWND) {
    match command {
        livae_core::commands::Command::System(action) => crate::system::run(action, front),
        livae_core::commands::Command::Window(action) => crate::winmgr::run(action, front),
    }
}
