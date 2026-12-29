//! A short confirmation ("Copied", "Copied. Press ⌘V to paste") in a small glass capsule that fades by itself.

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSEvent, NSPanel, NSTextAlignment, NSTextField, NSWindowCollectionBehavior,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString};

use crate::glass::Glass;
use crate::ui::{self, TEXT};

const H: f64 = 40.0;

struct Hud {
    panel: Retained<NSPanel>,
    glass: Glass,
    label: Retained<NSTextField>,
    shown: u64,
}

thread_local! {
    static HUD: RefCell<Option<Hud>> = const { RefCell::new(None) };
}

fn build(mtm: MainThreadMarker) -> Hud {
    let panel = ui::capsule_panel(mtm, NSSize::new(200.0, H), NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary);
    panel.setHasShadow(false);
    panel.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
    let glass = Glass::new(mtm, H / 2.0, 1.0);
    let label = ui::label(mtm, 14.0, TEXT);
    label.setFont(Some(&crate::font::sans(14.0, unsafe { objc2_app_kit::NSFontWeightMedium })));
    label.setAlignment(NSTextAlignment::Center);
    glass.content.addSubview(&label);
    panel.setContentView(Some(&glass.root));
    Hud { panel, glass, label, shown: 0 }
}

/// Show `text` just above the mouse.
pub fn say(text: &str) {
    let mouse = NSEvent::mouseLocation();
    show(text, NSPoint::new(mouse.x, mouse.y + 40.0));
}

/// Show `text` centred on `at` (screen point, AppKit coordinates) for about 1.4 s.
pub fn show(text: &str, at: NSPoint) {
    let mtm = MainThreadMarker::new().unwrap();
    let ticket = HUD.with(|h| {
        let mut slot = h.borrow_mut();
        let hud = slot.get_or_insert_with(|| build(mtm));
        hud.label.setStringValue(&NSString::from_str(text));
        hud.label.sizeToFit();
        let w = hud.label.frame().size.width + 40.0;
        hud.label.setFrame(NSRect::new(NSPoint::new(20.0, (H - 18.0) / 2.0), NSSize::new(w - 40.0, 18.0)));
        hud.panel.setFrame_display(NSRect::new(NSPoint::new(at.x - w / 2.0, at.y - H / 2.0), NSSize::new(w, H)), true);
        hud.glass.root.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, H)));
        let was = crate::motion::shown(&hud.panel);
        hud.panel.orderFrontRegardless();
        ui::test_backdrop(&hud.panel);
        if !was {
            // A confirmation never takes a click from the app below.
            crate::motion::show_passthrough(&hud.panel, crate::motion::Kind::Bloom);
        }
        hud.shown += 1;
        hud.shown
    });
    // An offscreen test copy keeps it up, so a check can capture it.
    if crate::app::offscreen() {
        return;
    }
    let after = dispatch2::DispatchTime::NOW.time(1_400_000_000);
    let _ = dispatch2::DispatchQueue::main().after(after, move || {
        HUD.with(|h| {
            if let Some(hud) = h.borrow().as_ref()
                && hud.shown == ticket {
                    crate::motion::hide(&hud.panel, crate::motion::Kind::Bloom);
                }
        });
    });
}
