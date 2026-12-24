//! Livae for macOS: launcher and clipboard in Apple's Liquid Glass, as a menu-bar app.

#[cfg(target_os = "macos")]
mod access;
#[cfg(target_os = "macos")]
mod app;
#[cfg(target_os = "macos")]
mod apps;
#[cfg(target_os = "macos")]
mod breaks;
#[cfg(target_os = "macos")]
mod camera;
#[cfg(target_os = "macos")]
mod caret;
#[cfg(target_os = "macos")]
mod clipboard;
#[cfg(target_os = "macos")]
mod config;
#[cfg(target_os = "macos")]
mod equalizer;
#[cfg(target_os = "macos")]
mod expand;
#[cfg(target_os = "macos")]
mod games;
#[cfg(target_os = "macos")]
mod gate;
#[cfg(target_os = "macos")]
mod font;
mod glass;
#[cfg(target_os = "macos")]
mod hud;
#[cfg(target_os = "macos")] mod journal;
#[cfg(target_os = "macos")]
mod inspect;
#[cfg(target_os = "macos")]
mod launcher;
#[cfg(target_os = "macos")]
mod list;
#[cfg(target_os = "macos")]
mod motion;
#[cfg(target_os = "macos")]
mod panel;
#[cfg(target_os = "macos")]
mod pane;
#[cfg(target_os = "macos")]
mod pill;
#[cfg(target_os = "macos")]
mod settings;
#[cfg(target_os = "macos")]
mod sleep;
#[cfg(target_os = "macos")]
mod sound;
#[cfg(target_os = "macos")]
mod system;
#[cfg(target_os = "macos")]
mod ui;
#[cfg(target_os = "macos")]
mod update;
#[cfg(target_os = "macos")]
mod visual;
#[cfg(target_os = "macos")]
mod welcome;
#[cfg(target_os = "macos")]
mod winmgr;
#[cfg(target_os = "macos")] mod year;

#[cfg(target_os = "macos")]
fn main() {
    // The updater tries a downloaded copy with this before it takes the old one's place.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{}", livae_core::update::version_line());
        return;
    }
    // Started by the browser for Livae for Zen: answer and exit, no app.
    if gate::is_host_call() {
        gate::serve();
        return;
    }
    app::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("livae-mac runs on macOS only");
}
