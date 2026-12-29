pub mod answers;
pub mod blur;
pub mod breaks;
pub mod calc;
pub mod clip;
pub mod commands;
pub mod currency;
pub mod eq;
pub mod evening;
pub mod field;
pub mod files;
pub mod games;
pub mod gate;
pub mod gaze;
pub mod history;
pub mod icons;
pub mod journal;
pub mod motion;
pub mod needs;
pub mod night;
pub mod paint;
pub mod quicklinks;
pub mod rangefinder;
pub mod row_menu;
pub mod rows;
pub mod search;
pub mod settings;
pub mod shortcut;
pub mod sleep;
pub mod snippets;
pub mod sound;
pub mod system_settings;
pub mod timezones;
pub mod tokens;
pub mod units;
pub mod update;
pub mod usage;
pub mod window;
pub mod year;

use std::io;
use std::path::Path;

/// Write a copy next to `path`, then swap it in: a crash mid-write never leaves a half file. A link (settings kept in
/// a dotfiles folder, a journal in a vault) stays one: the file it names is swapped.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let real = std::fs::canonicalize(path);
    let path = real.as_deref().unwrap_or(path);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn saving_through_a_link_keeps_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("dotfiles.toml"), dir.path().join("settings.toml"));
        std::fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        super::write_atomic(&link, b"new").unwrap();
        assert!(link.is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
        // No file yet: it is made.
        super::write_atomic(&dir.path().join("first.toml"), b"1").unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }
}
