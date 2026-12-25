//! Livae for Zen on Windows: Firefox and Zen find the native messaging host through a per-user registry key. The
//! requests and answers are the core's (`livae_core::gate`), the same on the Mac.
use livae_core::gate::{self, HOST};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR};

use crate::config;

/// Answer the browser that started this program, before the app or its single-instance lock starts.
pub fn serve() {
    gate::serve(&config::settings_path(), &config::data_dir().join("quotes.md"));
}

/// Normal starts only. Firefox and Zen use the same per-user Mozilla host registration.
pub fn install_manifest() {
    if config::test_mode() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let file = config::data_dir().join(format!("{HOST}.json"));
    let manifest = gate::manifest(&exe);
    if std::fs::read_to_string(&file).ok().as_deref() != Some(&manifest) && livae_core::write_atomic(&file, manifest.as_bytes()).is_err() {
        return;
    }
    let path = HSTRING::from(format!("Software\\Mozilla\\NativeMessagingHosts\\{HOST}"));
    let value: Vec<u16> = file.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut current = vec![0u16; value.len()];
        let mut size = (current.len() * 2) as u32;
        let got = RegGetValueW(HKEY_CURRENT_USER, &path, PCWSTR::null(), RRF_RT_REG_SZ, None, Some(current.as_mut_ptr().cast()), Some(&mut size));
        if got.is_ok() && size as usize == value.len() * 2 && current == value {
            return;
        }
        let mut key = HKEY::default();
        if RegCreateKeyExW(HKEY_CURRENT_USER, &path, None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut key, None).is_ok() {
            let bytes = std::slice::from_raw_parts(value.as_ptr().cast::<u8>(), value.len() * 2);
            let _ = RegSetValueExW(key, PCWSTR::null(), None, REG_SZ, Some(bytes));
            let _ = RegCloseKey(key);
        }
    }
}
