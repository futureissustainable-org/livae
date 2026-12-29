//! Livae for Windows: the launcher, the clipboard history, break reminders and the evening journal, drawn with
//! Direct2D over a blurred copy of the screen, as a tray app. The behaviour follows the Mac version; shared rules live
//! in livae-core.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod breaks;
#[cfg(windows)]
mod camera;
#[cfg(windows)]
mod clipboard;
#[cfg(windows)]
mod config;
#[cfg(windows)]
mod expand;
#[cfg(windows)]
mod games;
#[cfg(windows)]
mod gate;
#[cfg(windows)]
mod glass;
#[cfg(windows)]
mod hotkeys;
#[cfg(windows)]
mod journal;
#[cfg(windows)]
mod keys;
#[cfg(windows)]
mod launcher;
#[cfg(windows)]
mod liquid;
#[cfg(windows)]
mod motion;
#[cfg(windows)]
mod night;
#[cfg(windows)]
mod note;
#[cfg(windows)]
mod pane;
#[cfg(windows)]
mod pill;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod sleep;
#[cfg(windows)]
mod sound;
#[cfg(windows)]
mod system;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod update;
#[cfg(windows)]
mod winmgr;
#[cfg(windows)]
mod year;

#[cfg(windows)]
fn main() {
    app::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("livae-win runs on Windows only");
}
