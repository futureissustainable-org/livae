//! Night shift on Windows (`livae_core::night`): each screen's gamma ramp, a table in the graphics card, so nothing is
//! drawn and nothing costs a game a frame. The housekeeping tick keeps it; `T_NIGHT` only runs while a change glides.

use std::cell::RefCell;

use livae_core::night::{Screen, Shade, Table};
use livae_core::settings::NightShift;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6};
use windows::Win32::Graphics::Gdi::{CreateDCW, DeleteDC, EnumDisplayDevicesW, DISPLAY_DEVICEW, DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, HDC};
use windows::Win32::UI::ColorSystem::{GetDeviceGammaRamp, SetDeviceGammaRamp};

use crate::{app, config};

/// A screen by its device name ("\\\\.\\DISPLAY1"), and the way to it, kept open: opening one takes five times as long as
/// looking at its table.
struct Display([u16; 32], HDC);

impl PartialEq for Display {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        let _ = unsafe { DeleteDC(self.1) };
    }
}

impl Screen for Display {
    /// Windows refuses a table that takes more than half of a colour away.
    const FLOOR: f64 = 0.51;

    fn read(&self) -> Option<Table> {
        let mut ramp = [[0u16; 256]; 3];
        let ok = unsafe { GetDeviceGammaRamp(self.1, ramp.as_mut_ptr().cast()) }.as_bool();
        ok.then(|| ramp.map(|c| c.iter().map(|v| *v as f32 / 65535.0).collect()))
    }

    fn write(&self, table: &Table) -> bool {
        let ramp: [[u16; 256]; 3] = std::array::from_fn(|c| std::array::from_fn(|i| (table[c][i] * 65535.0).round() as u16));
        unsafe { SetDeviceGammaRamp(self.1, ramp.as_ptr().cast()) }.as_bool()
    }
}

fn displays() -> Vec<Display> {
    (0..)
        .map_while(|i| {
            let mut d = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
            unsafe { EnumDisplayDevicesW(None, i, &mut d, 0) }.as_bool().then_some(d)
        })
        .filter(|d| d.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP))
        .map(|d| Display(d.DeviceName, unsafe { CreateDCW(PCWSTR(d.DeviceName.as_ptr()), None, None, None) }))
        .collect()
}

thread_local! {
    static SHADE: RefCell<Shade<Display>> = RefCell::new(Shade::default());
}

/// Bring the screens to where the night is; true while a change still glides or shows. A test copy leaves them alone.
pub fn check() -> bool {
    if config::test_mode() {
        return false;
    }
    let next = config::with(|s| SHADE.with_borrow_mut(|n| n.check(&s.night_shift, displays)));
    app::night_in(next);
    next.is_some()
}

/// The screens may have been put back (another mode, waking up, unlocking): now, and once more when they have settled.
pub fn look_again() {
    SHADE.with_borrow_mut(Shade::look_again);
    if !check() && config::with(|s| s.night_shift.enabled) {
        app::night_in(Some(2000));
    }
}

pub fn settings_changed(before: &NightShift, after: &NightShift) {
    SHADE.with_borrow_mut(|n| n.changed(before, after));
    check();
}

/// Off for tonight, or back on.
pub fn toggle_tonight() {
    config::with(|s| SHADE.with_borrow_mut(|n| n.toggle_tonight(&s.night_shift)));
    check();
}

pub fn off_tonight() -> bool {
    SHADE.with_borrow(Shade::off_tonight)
}

pub fn status_line() -> String {
    if config::with(|s| s.night_shift.enabled) && hdr() {
        return "HDR is on: it may not show".into();
    }
    config::with(|s| SHADE.with_borrow(|n| n.status_line(&s.night_shift)))
}

/// Livae quits: every screen gets its own table back.
pub fn restore() {
    SHADE.with_borrow_mut(Shade::restore);
}

/// A screen runs in HDR, where Windows promises nothing for these tables.
fn hdr() -> bool {
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return false };
        (0..)
            .map_while(|a| factory.EnumAdapters1(a).ok())
            .flat_map(|a| (0..).map_while(move |o| a.EnumOutputs(o).ok()))
            .filter_map(|o| o.cast::<IDXGIOutput6>().ok()?.GetDesc1().ok())
            .any(|d| d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every screen takes a table and gives the same one back: a touch of evening, for a blink. Without screens (over
    /// SSH, on a build machine) there is nothing to check.
    #[test]
    fn a_screen_holds_what_it_is_given() {
        for screen in displays() {
            let Some(own) = screen.read() else { continue };
            let touch: Table = std::array::from_fn(|c| own[c].iter().map(|v| v * [0.99, 0.985, 0.98][c]).collect());
            let (took, got) = (screen.write(&touch), screen.read());
            assert!(screen.write(&own) && took);
            let same = |a: &Table, b: &Table| a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| (a - b).abs() < 0.005);
            assert!(got.is_some_and(|t| same(&t, &touch)) && screen.read().is_some_and(|t| same(&t, &own)));
        }
    }
}
