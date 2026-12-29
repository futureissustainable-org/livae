//! Night shift on the Mac (`livae_core::night`): each screen's transfer table, which macOS puts back by itself when
//! Livae ends, however it ends. The housekeeping tick keeps it; a timer only runs while a change glides.

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::RcBlock;
use livae_core::night::{Screen, Shade, Table};
use livae_core::settings::NightShift;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationDidChangeScreenParametersNotification, NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceScreensDidWakeNotification};
use objc2_core_graphics::{CGDirectDisplayID, CGDisplayGammaTableCapacity, CGError, CGGetActiveDisplayList, CGGetDisplayTransferByTable, CGSetDisplayTransferByTable};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue, NSTimer};

use crate::config;

#[derive(PartialEq)]
struct Display(CGDirectDisplayID);

impl Screen for Display {
    const FLOOR: f64 = 0.0;

    fn read(&self) -> Option<Table> {
        let room = CGDisplayGammaTableCapacity(self.0);
        let mut table: Table = std::array::from_fn(|_| vec![0.0; room as usize]);
        let mut n = 0;
        let [r, g, b] = table.each_mut().map(|c| c.as_mut_ptr());
        let ok = unsafe { CGGetDisplayTransferByTable(self.0, room, r, g, b, &mut n) } == CGError::Success;
        table.iter_mut().for_each(|c| c.truncate(n as usize));
        (ok && n > 0).then_some(table)
    }

    fn write(&self, table: &Table) -> bool {
        let [r, g, b] = table.each_ref().map(|c| c.as_ptr());
        unsafe { CGSetDisplayTransferByTable(self.0, table[0].len() as u32, r, g, b) == CGError::Success }
    }
}

fn displays() -> Vec<Display> {
    let (mut ids, mut n) = ([0; 16], 0);
    let ok = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) } == CGError::Success;
    ids[..if ok { n as usize } else { 0 }].iter().map(|id| Display(*id)).collect()
}

thread_local! {
    static SHADE: RefCell<Shade<Display>> = RefCell::new(Shade::default());
    static TIMER: RefCell<Option<Retained<NSTimer>>> = const { RefCell::new(None) };
}

/// Watch for what puts the screens back: waking up, and screens that come, go or change.
pub fn install() {
    let woke = RcBlock::new(|_n: NonNull<NSNotification>| look_again());
    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    let own = NSNotificationCenter::defaultCenter();
    let main = NSOperationQueue::mainQueue();
    unsafe {
        for (center, name) in [
            (&workspace, NSWorkspaceDidWakeNotification),
            (&workspace, NSWorkspaceScreensDidWakeNotification),
            (&own, NSApplicationDidChangeScreenParametersNotification),
        ] {
            // Both live as long as the app.
            std::mem::forget(center.addObserverForName_object_queue_usingBlock(Some(name), None, Some(&main), &woke));
        }
    }
    check();
}

/// Bring the screens to where the night is; true while a change still glides or shows. A test copy leaves them alone.
pub fn check() -> bool {
    if crate::app::test_mode() {
        return false;
    }
    let next = config::with(|s| SHADE.with_borrow_mut(|n| n.check(&s.night_shift, displays)));
    check_in(next);
    next.is_some()
}

fn check_in(ms: Option<u32>) {
    let timer = ms.map(|ms| {
        let block = RcBlock::new(|_t: NonNull<NSTimer>| {
            check();
        });
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(ms as f64 / 1000.0, false, &block) }
    });
    if let Some(old) = TIMER.replace(timer) {
        old.invalidate();
    }
}

/// The screens may have been put back: now, and once more when they have settled.
fn look_again() {
    SHADE.with_borrow_mut(Shade::look_again);
    if !check() && config::with(|s| s.night_shift.enabled) {
        check_in(Some(2000));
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

/// The launcher's command: off for tonight or back on; turned on when it was off altogether.
pub fn toggle() {
    if config::with(|s| s.night_shift.enabled) { toggle_tonight() } else { config::update(|s| s.night_shift.enabled = true) }
    crate::hud::say(&format!("Night shift: {}", status_line()));
}

pub fn off_tonight() -> bool {
    SHADE.with_borrow(Shade::off_tonight)
}

pub fn status_line() -> String {
    config::with(|s| SHADE.with_borrow(|n| n.status_line(&s.night_shift)))
}
