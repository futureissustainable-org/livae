//! Livae for macOS: launcher and clipboard in Apple's Liquid Glass, as a menu-bar app.

/// Every module is the Mac's alone: elsewhere this builds only to say so.
macro_rules! mac {
    ($($name:ident)*) => { $(#[cfg(target_os = "macos")] mod $name;)* };
}
mac! {
    access app apps breaks camera clipboard config equalizer expand font games gate glass hud inspect
    journal launcher list motion night pane panel pill settings sleep sound system ui update visual welcome winmgr
    year
}

#[cfg(target_os = "macos")]
fn main() {
    // The updater tries a downloaded copy with this before it takes the old one's place.
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{}", livae_core::update::version_line());
        return;
    }
    // Started by the browser for Livae for Zen: answer and exit, no app.
    if livae_core::gate::is_host_call() {
        gate::serve();
        return;
    }
    app::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("livae-mac runs on macOS only");
}
