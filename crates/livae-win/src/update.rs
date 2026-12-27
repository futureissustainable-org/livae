//! Updates on the PC: the capsule that says a new version is out (once; then it waits in the tray menu), and the swap
//! of livae.exe. What is newer, the checks and the download live in the core (`livae_core::update`).
//!
//! Windows lets a running program's file be renamed, so the new livae.exe takes the old one's name while Livae still
//! runs; then this copy starts it and quits, and the new one waits for that before it takes over.

use std::cell::Cell;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use livae_core::update::{self, Setup, Source};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};

use crate::{app, breaks, clipboard, config, glass, journal, launcher, shell, tray, year};

/// How long the capsule stays when nobody presses it, in milliseconds.
const HOLD: u32 = 12_000;

thread_local! {
    /// The update or the check was asked for here: how it ended is said on screen, once.
    static ASKED: Cell<bool> = const { Cell::new(false) };
    static ASKED_CHECK: Cell<bool> = const { Cell::new(false) };
}

/// Start the updater. A test copy looks only where `LIVAE_UPDATE_URL` points, and replaces only itself.
pub fn start() {
    let source = match std::env::var("LIVAE_UPDATE_URL").ok().filter(|_| config::test_mode()) {
        Some(url) => Source::test(&url),
        None if config::test_mode() => return,
        None => Source::github(),
    };
    let setup = Setup { dir: config::data_dir(), installed: std::env::current_exe().ok(), source, sign: |_: &std::path::Path| Ok(()), changed: || app::on_main(refresh) };
    if let Some(tag) = update::start(setup) {
        glass::notice(&format!("Livae is now {tag}"), None, 5_000);
    }
}

/// `--updated <process id>`: the copy that started this one is quitting; wait for it, so the single-instance lock, the
/// shortcuts and the tray icon are free.
pub fn wait_for_old() {
    let Some(pid) = config::value("--updated").and_then(|v| v.parse().ok()) else { return };
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, 20_000);
            let _ = CloseHandle(h);
        }
    }
}

/// Every half minute: look when it is time, show what was found, put in place what is ready.
pub fn tick() {
    update::tick(config::with(|s| s.updates));
    settle();
}

fn refresh() {
    settle();
    tray::refresh();
}

/// Something of Livae's is open that a restart would close.
fn busy() -> bool {
    journal::showing() || year::showing() || breaks::on_screen() || crate::sleep::showing() || launcher::showing() || clipboard::showing()
}

fn settle() {
    if !busy() {
        // A snoozed note is not on screen, but it lives only in this process: a restart waits for it to be saved.
        if journal::drafting() {
            if let Some(text) = update::waits_for_note() {
                glass::notice(text, None, HOLD);
            }
        } else if let Some(exe) = update::apply() {
            return restart(exe);
        }
    }
    if let Some(e) = update::failure().filter(|_| ASKED.with(|a| a.take())) {
        return glass::notice(&format!("Livae was not updated: {e}"), Some(("Open page", open_page)), HOLD);
    }
    // "Check for updates": found or not, say so.
    if !update::checking() && ASKED_CHECK.with(|a| a.take()) && update::available().is_none() {
        return glass::toast(&update::status_line(), glass::cursor());
    }
    // Once, and only when it will be seen.
    if busy() || breaks::due() || breaks::quiet() || (!config::test_mode() && breaks::idle_seconds() > 60.0) {
        return;
    }
    if let Some(r) = update::announce() {
        offer(&format!("Livae {} is out", r.tag));
    }
}

fn offer(text: &str) {
    glass::notice(text, Some(("Update", install)), HOLD);
}

/// "Check for updates" in the tray menu: a new version shows the capsule, also one shown or skipped before.
pub fn check_now() {
    ASKED_CHECK.with(|a| a.set(true));
    update::check_now();
}

/// "Update": get it, put it in place and restart.
pub fn install() {
    let Some(r) = update::available() else { return };
    ASKED.with(|a| a.set(true));
    glass::notice(&format!("Installing {}\u{2026}", r.tag), None, 10 * 60_000);
    update::install();
}

pub fn skip() {
    glass::hide_notice();
    update::skip();
}

/// The new version's page on GitHub: what changed, and the download.
pub fn open_page() {
    glass::hide_notice();
    if let Some(r) = update::available() {
        shell::open(&r.page);
    }
}

fn restart(exe: PathBuf) {
    let mut cmd = Command::new(&exe);
    cmd.args(["--updated", &std::process::id().to_string()]);
    // A test copy comes back as a test copy, without asking for the update again.
    if config::test_mode() {
        cmd.args(std::env::args().skip(1).filter(|a| a != "--update-now"));
    }
    cmd.creation_flags(0x0000_0008); // DETACHED_PROCESS
    // When the new copy does not start (a virus scanner holds it), this one stays; the next start is the new version.
    if cmd.spawn().is_ok() {
        app::quit();
    }
}

/// `--update-notice [text]`: a test copy shows the capsule.
pub fn show_test() {
    offer(&config::value("--update-notice").filter(|v| !v.starts_with("--")).unwrap_or_else(|| "Livae 0.2.0 (49) is out".into()));
}

/// `--update-now`: a test copy looks at `LIVAE_UPDATE_URL` and installs what it finds, as soon as it is found.
pub fn test_tick() {
    thread_local! { static STEP: Cell<u8> = const { Cell::new(0) }; }
    match STEP.with(Cell::get) {
        0 => {
            update::check_now();
            STEP.with(|s| s.set(1));
        }
        1 if update::available().is_some() => {
            install();
            STEP.with(|s| s.set(2));
        }
        _ => {}
    }
}
