//! System commands run on the UI thread, after the launcher gives the focus back.

use livae_core::commands::{self, Command, System};
use livae_core::settings::Platform;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LUID, WPARAM};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Shutdown::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, w};

use crate::{app, config, shell};

/// Enable the privilege required for sleep, restart and shutdown.
fn shutdown_privilege() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut luid = LUID::default();
        let mut ok = false;
        if LookupPrivilegeValueW(None, w!("SeShutdownPrivilege"), &mut luid).is_ok() {
            let privileges = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
            ok = AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None).is_ok()
                && windows::Win32::Foundation::GetLastError() == windows::Win32::Foundation::ERROR_SUCCESS;
        }
        let _ = CloseHandle(token);
        ok
    }
}

pub fn run(action: System, front: HWND) {
    if config::test_mode() {
        if let Some(d) = commands::all(Platform::Windows).find(|d| d.command == Command::System(action)) {
            config::log_action(d.id);
        }
        return;
    }
    unsafe {
        match action {
            System::LockScreen => {
                let _ = LockWorkStation();
            }
            System::Sleep => {
                if shutdown_privilege() {
                    SetSuspendState(false, false, false);
                }
            }
            System::DisplaysOff => {
                let _ = PostMessageW(Some(HWND_BROADCAST), WM_SYSCOMMAND, WPARAM(SC_MONITORPOWER as usize), LPARAM(2));
            }
            System::Restart | System::ShutDown | System::LogOut => {
                if action == System::LogOut || shutdown_privilege() {
                    let flags = match action {
                        System::Restart => EWX_REBOOT,
                        System::ShutDown => EWX_POWEROFF,
                        _ => EWX_LOGOFF,
                    };
                    let _ = ExitWindowsEx(flags, SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED);
                }
            }
            System::EmptyTrash => {
                let _ = SHEmptyRecycleBinW(None, None, SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND);
            }
            System::DarkMode => dark_mode(),
            System::NightShift => app::toggle_night(),
            System::QuitApp | System::ForceQuitApp => quit_app(front, action == System::ForceQuitApp),
            System::EjectDisks => {}
        }
    }
}

fn dark_mode() {
    unsafe {
        let value = u32::from(shell::personalization(w!("AppsUseLightTheme")) == Some(0));
        for name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, shell::PERSONALIZE, name, REG_DWORD.0, Some((&value as *const u32).cast()), size_of::<u32>() as u32);
        }
        let _ =
            SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(w!("ImmersiveColorSet").as_ptr() as isize), SMTO_ABORTIFHUNG, 200, None);
    }
}

/// Refuse the shell and ourselves even if a hotkey is pressed over one of our windows.
fn quit_app(front: HWND, force: bool) {
    if front.is_invalid() || app::is_ours(front) {
        return;
    }
    let name = shell::process_name(front);
    if name.is_empty() || name.eq_ignore_ascii_case("explorer") {
        return;
    }
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(front, Some(&mut pid));
        if name.eq_ignore_ascii_case("ApplicationFrameHost") {
            // One Windows program holds the windows of all Store apps: only this app's own may go.
            match store_app(front, pid).filter(|_| force) {
                Some(app) => terminate(app),
                None => {
                    let _ = PostMessageW(Some(front), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        } else if force {
            terminate(pid);
        } else {
            let _ = EnumWindows(Some(close_window), LPARAM(pid as isize));
        }
    }
}

fn terminate(pid: u32) {
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(process, 1);
            let _ = CloseHandle(process);
        }
    }
}

/// The process of the Store app inside the frame window `front`, whose own process is `host`.
fn store_app(front: HWND, host: u32) -> Option<u32> {
    let mut found = (host, None);
    unsafe {
        let _ = EnumChildWindows(Some(front), Some(app_window), LPARAM(&mut found as *mut (u32, Option<u32>) as isize));
    }
    found.1
}

/// Stops at the first child window of another process than the frame's.
unsafe extern "system" fn app_window(hwnd: HWND, param: LPARAM) -> BOOL {
    unsafe {
        let (host, found) = &mut *(param.0 as *mut (u32, Option<u32>));
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 && pid != *host {
            *found = Some(pid);
        }
        BOOL::from(found.is_none())
    }
}

unsafe extern "system" fn close_window(hwnd: HWND, param: LPARAM) -> BOOL {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == param.0 as u32 && IsWindowVisible(hwnd).as_bool() {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    BOOL(1)
}
