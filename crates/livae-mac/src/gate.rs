//! Livae for Zen on the Mac: where its files are, and where the browser looks for the host's manifest. What the host says
//! is the same on the PC (`livae_core::gate`).

use livae_core::gate::{self, HOST};

use crate::config;

/// Answer the browser that started this program.
pub fn serve() {
    gate::serve(&config::file(), &config::support_dir().join("quotes.md"));
}

/// Register Livae as the host for Livae for Zen (Firefox and Zen read the Mozilla folder). Rewritten at every start,
/// so it always points at the installed binary.
pub fn install_manifest() {
    let Ok(exe) = std::env::current_exe() else { return };
    let dir = config::home().join("Library/Application Support/Mozilla/NativeMessagingHosts");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let file = dir.join(format!("{HOST}.json"));
    let text = gate::manifest(&exe);
    if std::fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
        let _ = std::fs::write(file, text);
    }
}
