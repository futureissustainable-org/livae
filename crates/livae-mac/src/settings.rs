//! The Settings window: a sidebar of seven panes (General, Search, Clipboard, Breaks, Journal, Sound, Expansion),
//! each one column of rows: the label, its help or status under it, its controls on one right edge. Every pane
//! fits without scrolling. Every change is saved at once and applied live.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSApplication, NSButton, NSColor, NSControlStateValueOff,
    NSControlStateValueOn, NSEvent, NSEventMask, NSEventModifierFlags, NSLineBreakMode, NSOpenPanel, NSPopUpButton, NSSlider, NSSwitch,
    NSAccessibility, NSResponder, NSTextField, NSView, NSWindow, NSWindowTitleVisibility,
};
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSWindowDelegate};
use objc2_foundation::{ns_string, MainThreadMarker, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};

use crate::config;
use crate::glass::Glass;
use livae_core::evening;
use livae_core::gaze;
use livae_core::icons::Icon;
use livae_core::settings::{BreakMode, DrillMode, EveningFlow};
use livae_core::tokens;

const W: f64 = 720.0;
/// As tall as the fullest pane (General) and its bottom padding, no taller.
const H: f64 = 452.0;
const PAD: f64 = 24.0;
const ROW: f64 = 44.0;
/// A row with its help line under the label.
const ROW_HELP: f64 = 62.0;
/// Between groups of rows: more than inside a group, so space shows what belongs together.
const GROUP: f64 = 24.0;
/// Room for the window's traffic lights above the sidebar and the title.
const TITLEBAR: f64 = 44.0;
const SIDEBAR: f64 = 212.0;
/// The content column: from after the sidebar to the window's edge, less the padding.
const CX: f64 = SIDEBAR + PAD;
const CW: f64 = W - CX - PAD;
/// Every control ends on this edge; a second button sits one fixed button width further in. Every value control
/// (a shortcut, a choice, a slider) has one width.
const BUTTON_W: f64 = 104.0;
/// Buttons and menus: compact desktop controls, 32 pt, at AppKit's large control size.
const CONTROL_H: f64 = 32.0;
const VALUE_W: f64 = 220.0;
/// The panes: id, title, icon.
const PANES: [(&str, &str, Icon); 8] = [
    ("general", "General", Icon::Settings),
    ("search", "Search", Icon::Search),
    ("clipboard", "Clipboard", Icon::Clipboard),
    ("breaks", "Breaks", Icon::Coffee),
    ("journal", "Journal", Icon::Book),
    ("sound", "Sound", Icon::Volume2),
    ("expansion", "Text Expansion", Icon::TextCursorInput),
    ("sleep", "Sleep", Icon::Moon),
];
const HISTORY: [usize; 4] = [100, 500, 1000, 5000];
const RESULTS: [u32; 7] = [5, 6, 7, 8, 9, 10, 12];
const BREAK_EVERY: [u32; 5] = [15, 20, 30, 45, 60];
const BREAK_SECONDS: [u32; 4] = [20, 30, 60, 120];
const JOURNAL_AT: [&str; 6] = ["18:00", "19:00", "20:00", "21:00", "22:00", "23:00"];
const SLEEP_AFTER: [&str; 9] = ["21:00", "21:30", "22:00", "22:30", "23:00", "23:30", "00:00", "00:30", "01:00"];
const SLEEP_EVERY: [u32; 7] = [5, 10, 15, 20, 30, 45, 60];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Recording {
    Launcher,
    Clipboard,
}

struct Ui {
    window: Retained<NSWindow>,
    glass: Glass,
    glass_slider: Retained<NSSlider>,
    launcher: Retained<NSButton>,
    clipboard: Retained<NSButton>,
    results: Retained<NSPopUpButton>,
    recent: Retained<NSSwitch>,
    folders: Retained<NSTextField>,
    home_only: Retained<NSButton>,
    paste: Retained<NSSwitch>,
    keep: Retained<NSPopUpButton>,
    ignored: Retained<NSTextField>,
    ignore_reset: Retained<NSButton>,
    history_count: Retained<NSTextField>,
    breaks_on: Retained<NSSwitch>,
    breaks_status: Retained<NSTextField>,
    break_mode: Retained<NSPopUpButton>,
    break_mode_help: Retained<NSTextField>,
    break_every: Retained<NSPopUpButton>,
    break_length: Retained<NSPopUpButton>,
    weekends: Retained<NSSwitch>,
    camera_access: Permission,
    journal_on: Retained<NSSwitch>,
    journal_at: Retained<NSPopUpButton>,
    journal_status: Retained<NSTextField>,
    sleep_on: Retained<NSSwitch>,
    sleep_status: Retained<NSTextField>,
    sleep_after: Retained<NSPopUpButton>,
    sleep_every: Retained<NSPopUpButton>,
    /// The habits' names under their row, and the menus that rename and remove one.
    habits_help: Retained<NSTextField>,
    rename: Retained<NSPopUpButton>,
    remove: Retained<NSPopUpButton>,
    /// The evening's order, the drills it deals from, and how it picks one.
    evening: Retained<NSPopUpButton>,
    pool: Retained<NSPopUpButton>,
    pick: Retained<NSPopUpButton>,
    private_allow: Retained<NSButton>,
    login: Retained<NSSwitch>,
    updates: Retained<NSSwitch>,
    update: Retained<NSButton>,
    update_status: Retained<NSTextField>,
    expansion: Retained<NSSwitch>,
    /// What paste, text expansion and the equaliser need from macOS, each on its own row.
    paste_access: Permission,
    paste_status: Retained<NSTextField>,
    expansion_access: Permission,
    expansion_status: Retained<NSTextField>,
    eq_access: Permission,
    eq_status: Retained<NSTextField>,
    /// Under Output: the output in use now, and how it is chosen.
    outputs_help: Retained<NSTextField>,
    outputs: Retained<NSPopUpButton>,
    inputs: Retained<NSPopUpButton>,
    eq: Retained<NSSwitch>,
    /// Each pane's view and its sidebar row; the lit lane behind the chosen one.
    panes: Vec<(Retained<NSView>, Retained<SidebarRow>)>,
    selection: Retained<objc2_app_kit::NSImageView>,
    _target: Retained<Target>,
    _monitor: Option<Retained<AnyObject>>,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    static RECORDING: Cell<Option<Recording>> = const { Cell::new(None) };
    /// The pane on show, by index into `PANES`.
    static PANE: Cell<usize> = const { Cell::new(0) };
    /// The device names behind the Output and Microphone menus' items, by tag.
    static CHOICES: RefCell<(Vec<String>, Vec<String>)> = const { RefCell::new((Vec::new(), Vec::new())) };
}

define_class!(
    /// One pane in the sidebar: its icon in a fixed column, its name on one left edge; a click shows the pane.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeSettingsSidebarRow"]
    #[ivars = Cell<usize>]
    struct SidebarRow;

    impl SidebarRow {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            show_pane(PANES[self.ivars().get()].0);
        }
    }
);

impl SidebarRow {
    fn new(mtm: MainThreadMarker, index: usize, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(index));
        let row: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        let (_, title, glyph) = PANES[index];
        let icon = objc2_app_kit::NSImageView::new(mtm);
        icon.setImage(Some(&crate::ui::icon(glyph, 18.0)));
        icon.setContentTintColor(Some(&rgb(tokens::color::dark::TEXT)));
        icon.setFrame(NSRect::new(NSPoint::new(8.0, (frame.size.height - 20.0) / 2.0), NSSize::new(24.0, 20.0)));
        row.addSubview(&icon);
        // The rows' own style (18 regular): a screen of four text styles, the sidebar set apart by place and icon.
        let label = text(mtm, title, tokens::text::READING.size, tokens::color::dark::TEXT);
        label.setFrame(NSRect::new(NSPoint::new(40.0, (frame.size.height - 24.0) / 2.0), NSSize::new(frame.size.width - 48.0, 24.0)));
        row.addSubview(&label);
        row.setAccessibilityRole(Some(unsafe { objc2_app_kit::NSAccessibilityButtonRole }));
        row.setAccessibilityLabel(Some(&NSString::from_str(title)));
        row
    }
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeSettingsTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSWindowDelegate for Target {
        /// Leaving the window ends a recording, so the shortcuts never stay switched off.
        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _n: &NSNotification) {
            finish_recording(None);
        }

        /// Closing fades the window out, then hands the focus back to the app the user came from, so the next paste
        /// lands there.
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, sender: &NSWindow) -> bool {
            finish_recording(None);
            crate::motion::hide_then(sender, crate::motion::Kind::Bloom, || {
                if let Some(mtm) = MainThreadMarker::new() {
                    NSApplication::sharedApplication(mtm).hide(None);
                }
            });
            false
        }
    }

    impl Target {
        #[unsafe(method(recordLauncher:))]
        fn record_launcher(&self, _s: Option<&AnyObject>) {
            start_recording(Recording::Launcher);
        }

        #[unsafe(method(recordClipboard:))]
        fn record_clipboard(&self, _s: Option<&AnyObject>) {
            start_recording(Recording::Clipboard);
        }

        #[unsafe(method(glassChanged:))]
        fn glass_changed(&self, sender: Option<&AnyObject>) {
            if let Some(slider) = sender.and_then(|s| s.downcast_ref::<NSSlider>()) {
                let v = (slider.doubleValue() * 100.0).round() / 100.0;
                config::update(|s| s.glass = v);
            }
        }

        #[unsafe(method(pasteToggled:))]
        fn paste_toggled(&self, sender: Option<&AnyObject>) {
            if let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) {
                let on = sw.state() == NSControlStateValueOn;
                config::update(|s| s.paste = on);
                refresh();
            }
        }

        #[unsafe(method(allowAccessibility:))]
        fn allow_accessibility(&self, _s: Option<&AnyObject>) {
            crate::access::request();
        }

        #[unsafe(method(resultsChanged:))]
        fn results_changed(&self, sender: Option<&AnyObject>) {
            if let Some(p) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) {
                let i = p.indexOfSelectedItem().clamp(0, RESULTS.len() as isize - 1) as usize;
                config::update(|s| s.results = RESULTS[i]);
            }
        }

        #[unsafe(method(historyChanged:))]
        fn history_changed(&self, sender: Option<&AnyObject>) {
            if let Some(p) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) {
                let i = p.indexOfSelectedItem().clamp(0, HISTORY.len() as isize - 1) as usize;
                config::update(|s| s.history = HISTORY[i]);
            }
        }

        #[unsafe(method(breaksToggled:))]
        fn breaks_toggled(&self, sender: Option<&AnyObject>) {
            if let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) {
                let on = sw.state() == NSControlStateValueOn;
                config::update(|s| s.breaks.enabled = on);
                if on && config::get().breaks.mode == BreakMode::LookAway && !crate::app::test_mode() {
                    gaze::ensure_models_async(config::support_dir(), || {
                        dispatch2::DispatchQueue::main().exec_async(refresh);
                    });
                    if crate::camera::access() == crate::camera::CameraAccess::NotDetermined {
                        crate::camera::allow(refresh);
                    }
                }
                refresh();
            }
        }

        #[unsafe(method(breakModeChanged:))]
        fn break_mode_changed(&self, sender: Option<&AnyObject>) {
            if let Some(p) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) {
                let i = p.indexOfSelectedItem().clamp(0, BreakMode::ALL.len() as isize - 1) as usize;
                let mode = BreakMode::ALL[i];
                config::update(|s| s.breaks.mode = mode);
                if mode == BreakMode::LookAway && !crate::app::test_mode() {
                    gaze::ensure_models_async(config::support_dir(), || {
                        dispatch2::DispatchQueue::main().exec_async(refresh);
                    });
                    if crate::camera::access() == crate::camera::CameraAccess::NotDetermined {
                        crate::camera::allow(refresh);
                    }
                }
                refresh();
            }
        }

        #[unsafe(method(allowCamera:))]
        fn allow_camera(&self, _s: Option<&AnyObject>) {
            crate::camera::allow(refresh);
        }

        #[unsafe(method(breakEveryChanged:))]
        fn break_every_changed(&self, sender: Option<&AnyObject>) {
            if let Some(p) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) {
                let i = p.indexOfSelectedItem().clamp(0, BREAK_EVERY.len() as isize - 1) as usize;
                config::update(|s| s.breaks.mini_every_min = BREAK_EVERY[i]);
                refresh();
            }
        }

        #[unsafe(method(breakLengthChanged:))]
        fn break_length_changed(&self, sender: Option<&AnyObject>) {
            if let Some(p) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) {
                let i = p.indexOfSelectedItem().clamp(0, BREAK_SECONDS.len() as isize - 1) as usize;
                config::update(|s| s.breaks.mini_seconds = BREAK_SECONDS[i]);
            }
        }

        #[unsafe(method(weekendsToggled:))]
        fn weekends_toggled(&self, sender: Option<&AnyObject>) {
            if let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) {
                let on = sw.state() == NSControlStateValueOn;
                config::update(|s| s.breaks.weekends_off = on);
                refresh();
            }
        }

        #[unsafe(method(journalToggled:))]
        fn journal_toggled(&self, sender: Option<&AnyObject>) {
            if let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) {
                let on = sw.state() == NSControlStateValueOn;
                config::update(|s| s.journal.enabled = on);
                refresh();
            }
        }

        #[unsafe(method(journalAtChanged:))]
        fn journal_at_changed(&self, sender: Option<&AnyObject>) {
            if let Some(p) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) {
                let i = p.indexOfSelectedItem().clamp(0, JOURNAL_AT.len() as isize - 1) as usize;
                config::update(|s| s.journal.at = JOURNAL_AT[i].to_string());
                refresh();
            }
        }

        #[unsafe(method(sleepToggled:))]
        fn sleep_toggled(&self, sender: Option<&AnyObject>) {
            if let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) {
                let on = sw.state() == NSControlStateValueOn;
                config::update(|s| s.sleep.enabled = on);
                refresh();
            }
        }

        #[unsafe(method(sleepAfterChanged:))]
        fn sleep_after_changed(&self, sender: Option<&AnyObject>) {
            if let Some(p) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>())
                && let Some(title) = p.titleOfSelectedItem().map(|t| t.to_string())
            {
                config::update(|s| s.sleep.after = title);
                refresh();
            }
        }

        #[unsafe(method(sleepEveryChanged:))]
        fn sleep_every_changed(&self, sender: Option<&AnyObject>) {
            if let Some(p) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>())
                && let Some(mins) = p
                    .titleOfSelectedItem()
                    .and_then(|t| t.to_string().split_whitespace().next().and_then(|n| n.parse::<u32>().ok()))
                    .filter(|&m| m >= 1)
            {
                config::update(|s| s.sleep.every_min = mins);
                refresh();
            }
        }

        #[unsafe(method(previewSleep:))]
        fn preview_sleep(&self, _s: Option<&AnyObject>) {
            crate::sleep::show();
        }

        #[unsafe(method(addHabit:))]
        fn add_habit(&self, _s: Option<&AnyObject>) {
            let Some(name) = ask_habit("New habit", "Add", "", None) else { return };
            config::update(|s| s.journal.habits.push(config::Habit { label: name.clone(), key: name }));
            refresh();
        }

        /// A habit's new name. Its line name in the journal stays, so past days keep counting.
        #[unsafe(method(renameHabit:))]
        fn rename_habit(&self, sender: Option<&AnyObject>) {
            let Some(i) = picked(sender) else { return };
            let Some(h) = config::get().journal.habits.get(i).cloned() else { return };
            let Some(name) = ask_habit(&format!("Rename \u{201c}{}\u{201d}", h.label), "Rename", &h.label, Some(i)) else { return };
            let key = h.key;
            config::update(|s| {
                if let Some(target) = s.journal.habits.iter_mut().find(|x| x.key == key) {
                    target.label = name;
                }
            });
            refresh();
        }

        /// Hidden from new days only: past entries keep their lines.
        #[unsafe(method(removeHabit:))]
        fn remove_habit(&self, sender: Option<&AnyObject>) {
            let Some(i) = picked(sender) else { return };
            let Some(h) = config::get().journal.habits.get(i).cloned() else { return };
            let mtm = MainThreadMarker::new().unwrap();
            let alert = NSAlert::new(mtm);
            alert.setMessageText(&NSString::from_str(&format!("Remove \u{201c}{}\u{201d}?", h.label)));
            alert.setInformativeText(ns_string!("New days stop asking for it. Past days keep their answers."));
            alert.addButtonWithTitle(ns_string!("Remove"));
            alert.addButtonWithTitle(ns_string!("Cancel"));
            if alert.runModal() == NSAlertFirstButtonReturn {
                config::update(|s| s.journal.habits.retain(|x| x.key != h.key));
                crate::journal::habit_removed(&h.key);
                refresh();
            }
        }

        #[unsafe(method(eveningChanged:))]
        fn evening_changed(&self, sender: Option<&AnyObject>) {
            if let Some(p) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) {
                let i = p.indexOfSelectedItem().clamp(0, EveningFlow::ALL.len() as isize - 1) as usize;
                config::update(|s| s.journal.evening = EveningFlow::ALL[i]);
                refresh();
            }
        }

        /// A tick in the pool's menu: the drill joins the pool or leaves it.
        #[unsafe(method(poolPicked:))]
        fn pool_picked(&self, sender: Option<&AnyObject>) {
            let Some(i) = picked(sender) else { return };
            if let Some(&place) = evening::DRILLS.get(i) {
                config::update(|s| s.journal.drills.toggle(place));
            }
            refresh();
        }

        /// "Random from the pool", or always one drill.
        #[unsafe(method(pickChanged:))]
        fn pick_changed(&self, sender: Option<&AnyObject>) {
            let Some(p) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()) else { return };
            let i = p.indexOfSelectedItem();
            let drill = usize::try_from(i - 1).ok().and_then(|i| evening::DRILLS.get(i));
            config::update(|s| match drill {
                Some(place) => {
                    s.journal.drills.mode = DrillMode::Pick;
                    s.journal.drills.pick = place.id().to_string();
                }
                None => s.journal.drills.mode = DrillMode::Random,
            });
            refresh();
        }

        #[unsafe(method(clearHistory:))]
        fn clear_history(&self, _s: Option<&AnyObject>) {
            let mtm = MainThreadMarker::new().unwrap();
            let alert = NSAlert::new(mtm);
            alert.setAlertStyle(NSAlertStyle::Warning);
            alert.setMessageText(ns_string!("Clear unpinned items?"));
            alert.setInformativeText(ns_string!("Pinned items stay. This cannot be undone."));
            alert.addButtonWithTitle(ns_string!("Clear"));
            alert.addButtonWithTitle(ns_string!("Cancel"));
            if alert.runModal() == NSAlertFirstButtonReturn {
                crate::clipboard::clear_unpinned();
            }
        }

        #[unsafe(method(addIgnored:))]
        fn add_ignored(&self, _s: Option<&AnyObject>) {
            let mtm = MainThreadMarker::new().unwrap();
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setCanChooseFiles(true);
            panel.setCanChooseDirectories(false);
            panel.setAllowsMultipleSelection(true);
            panel.setDirectoryURL(Some(&objc2_foundation::NSURL::fileURLWithPath(ns_string!("/Applications"))));
            if panel.runModal() == 1 {
                let ids: Vec<String> = panel
                    .URLs()
                    .iter()
                    .filter_map(|u| objc2_foundation::NSBundle::bundleWithURL(&u).and_then(|b| b.bundleIdentifier()))
                    .map(|b| b.to_string())
                    .collect();
                config::update(|s| {
                    for id in ids {
                        if !s.ignore_apps.contains(&id) {
                            s.ignore_apps.push(id);
                        }
                    }
                });
                refresh();
            }
        }

        #[unsafe(method(resetIgnored:))]
        fn reset_ignored(&self, _s: Option<&AnyObject>) {
            config::update(|s| s.ignore_apps = config::Settings::default().ignore_apps);
            refresh();
        }

        #[unsafe(method(addFolder:))]
        fn add_folder(&self, _s: Option<&AnyObject>) {
            let mtm = MainThreadMarker::new().unwrap();
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setCanChooseDirectories(true);
            panel.setCanChooseFiles(false);
            if panel.runModal() == 1 {
                let picked: Vec<String> = panel.URLs().iter().filter_map(|u| u.path()).map(|p| crate::ui::tilde(&p.to_string())).collect();
                config::update(|s| {
                    for p in picked {
                        if !s.file_search.contains(&p) {
                            s.file_search.push(p);
                        }
                    }
                });
                refresh();
            }
        }

        #[unsafe(method(recentToggled:))]
        fn recent_toggled(&self, sender: Option<&AnyObject>) {
            if let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) {
                let on = sw.state() == NSControlStateValueOn;
                config::update(|s| s.recent_apps = on);
            }
        }

        #[unsafe(method(allowFolders:))]
        fn allow_folders(&self, _s: Option<&AnyObject>) {
            crate::access::allow_folders(refresh);
        }

        #[unsafe(method(resetFolders:))]
        fn reset_folders(&self, _s: Option<&AnyObject>) {
            config::update(|s| s.file_search = vec!["~".into()]);
            refresh();
        }

        #[unsafe(method(expansionToggled:))]
        fn expansion_toggled(&self, sender: Option<&AnyObject>) {
            if let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) {
                let on = sw.state() == NSControlStateValueOn;
                if on && !crate::access::trusted() {
                    crate::access::request();
                }
                config::update(|s| s.expansion = on);
                refresh();
            }
        }

        /// Snippets, quicklinks and command shortcuts are edited in the file; a saved edit applies within seconds.
        #[unsafe(method(editFile:))]
        fn edit_file(&self, _s: Option<&AnyObject>) {
            let url = objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(&config::file().to_string_lossy()));
            let ws = objc2_app_kit::NSWorkspace::sharedWorkspace();
            if let Some(editor) = ws.URLForApplicationWithBundleIdentifier(ns_string!("com.apple.TextEdit")) {
                ws.openURLs_withApplicationAtURL_configuration_completionHandler(
                    &objc2_foundation::NSArray::from_retained_slice(&[url]),
                    &editor,
                    &objc2_app_kit::NSWorkspaceOpenConfiguration::configuration(),
                    None,
                );
            } else {
                ws.openURL(&url);
            }
        }

        #[unsafe(method(outputPicked:))]
        fn output_picked(&self, sender: Option<&AnyObject>) {
            pick_device(sender, true);
        }

        #[unsafe(method(inputPicked:))]
        fn input_picked(&self, sender: Option<&AnyObject>) {
            pick_device(sender, false);
        }

        #[unsafe(method(eqToggled:))]
        fn eq_toggled(&self, sender: Option<&AnyObject>) {
            if let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) {
                let on = sw.state() == NSControlStateValueOn;
                config::update(|s| s.sound.eq = on);
            }
        }

        #[unsafe(method(editEq:))]
        fn edit_eq(&self, _s: Option<&AnyObject>) {
            crate::equalizer::show();
        }

        /// The privacy pane the equaliser waits on: hearing what apps play, or the output's microphone.
        #[unsafe(method(allowAudio:))]
        fn allow_audio(&self, _s: Option<&AnyObject>) {
            let pane = if crate::sound::status() == crate::sound::Status::NeedsMicrophone { "Privacy_Microphone" } else { "Privacy_AudioCapture" };
            if let Some(url) = objc2_foundation::NSURL::URLWithString(&NSString::from_str(&format!("x-apple.systempreferences:com.apple.preference.security?{pane}"))) {
                objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(&url);
            }
        }

        #[unsafe(method(openWelcome:))]
        fn open_welcome(&self, _s: Option<&AnyObject>) {
            crate::welcome::show();
        }

        #[unsafe(method(updatesToggled:))]
        fn updates_toggled(&self, sender: Option<&AnyObject>) {
            if let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) {
                let on = sw.state() == NSControlStateValueOn;
                config::update(|s| s.updates = on);
            }
        }

        /// Check Now, or Update once a new version is out.
        #[unsafe(method(updatePressed:))]
        fn update_pressed(&self, _s: Option<&AnyObject>) {
            if livae_core::update::available().is_some() {
                crate::update::install();
            } else {
                livae_core::update::check_now();
            }
        }

        #[unsafe(method(loginToggled:))]
        fn login_toggled(&self, sender: Option<&AnyObject>) {
            if let Some(sw) = sender.and_then(|s| s.downcast_ref::<NSSwitch>()) {
                let _ = crate::access::set_open_at_login(sw.state() == NSControlStateValueOn);
                refresh();
            }
        }
    }
);

/// The tag of the item picked in a pull-down (the habit or drill it stands for).
fn picked(sender: Option<&AnyObject>) -> Option<usize> {
    let p = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>())?;
    usize::try_from(p.selectedItem()?.tag()).ok()
}

/// Ask for a habit's name until the file can hold it and no other habit has it; None when cancelled.
fn ask_habit(title: &str, confirm: &str, value: &str, renaming: Option<usize>) -> Option<String> {
    let mtm = MainThreadMarker::new().unwrap();
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(ns_string!("A Yes or No the journal asks every evening."));
    alert.addButtonWithTitle(&NSString::from_str(confirm));
    alert.addButtonWithTitle(ns_string!("Cancel"));
    let field = NSTextField::initWithFrame(NSTextField::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(260.0, 24.0)));
    field.setStringValue(&NSString::from_str(value));
    alert.setAccessoryView(Some(&field));
    alert.window().setInitialFirstResponder(Some(&field));
    loop {
        if alert.runModal() != NSAlertFirstButtonReturn {
            return None;
        }
        let typed = field.stringValue().to_string();
        match livae_core::journal::habit_name_for(&typed, &config::get().journal.habits, renaming) {
            Some(name) => return Some(name),
            None => objc2_app_kit::NSBeep(),
        }
    }
}

/// A pull-down's items: its title first (what the closed button shows), then one per name, tagged by index.
fn fill_pulldown(menu: &NSPopUpButton, title: &str, names: &[String], ticked: impl Fn(usize) -> bool) {
    menu.removeAllItems();
    menu.addItemWithTitle(&NSString::from_str(title));
    for (i, n) in names.iter().enumerate() {
        menu.addItemWithTitle(&NSString::from_str(n));
        if let Some(item) = menu.lastItem() {
            item.setTag(i as isize);
            item.setState(if ticked(i) { NSControlStateValueOn } else { NSControlStateValueOff });
        }
    }
    menu.setEnabled(!names.is_empty());
}

fn rgb(c: [u8; 3]) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c[0] as f64 / 255.0, c[1] as f64 / 255.0, c[2] as f64 / 255.0, 1.0)
}

fn text(mtm: MainThreadMarker, s: &str, size: f64, color: [u8; 3]) -> Retained<NSTextField> {
    let t = NSTextField::labelWithString(&NSString::from_str(s), mtm);
    t.setFont(Some(&crate::font::regular(size)));
    t.setTextColor(Some(&rgb(color)));
    t.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
    t
}

/// Shortcut text from a key event: "Hyper+V", "Cmd+Shift+L", … None when the key is not supported yet.
/// Whether macOS lets a feature work, on its own row under the feature's switch (which keeps the preference):
/// "Allowed"; or the amber mark, "Not allowed" and Allow… (the pane's primary action); or a note while it does
/// not apply yet.
struct Permission {
    status: Retained<NSTextField>,
    mark: Retained<objc2_app_kit::NSImageView>,
    allow: Retained<NSButton>,
    /// The row's vertical middle, in the pane's coordinates.
    mid: f64,
}

enum Access<'a> {
    Allowed,
    Blocked,
    Note(&'a str),
}

impl Permission {
    fn new(p: &mut Pane, label: &str, allow: &NSButton) -> Permission {
        let mid = H - p.top - ROW / 2.0;
        p.row(label, &[(allow, BUTTON_W, CONTROL_H)], None);
        let status = text(p.mtm, "", 14.0, tokens::color::dark::TEXT_SECONDARY);
        p.view.addSubview(&status);
        let mark = objc2_app_kit::NSImageView::new(p.mtm);
        mark.setImage(Some(&crate::ui::icon_in(Icon::TriangleAlert, 16.0, tokens::color::status::WARNING)));
        p.view.addSubview(&mark);
        use objc2::Message;
        Permission { status, mark, allow: allow.retain(), mid }
    }

    fn set(&self, access: Access) {
        let (text, color, blocked) = match access {
            Access::Allowed => ("Allowed", tokens::color::dark::TEXT_SECONDARY, false),
            Access::Blocked => ("Not allowed", tokens::color::dark::TEXT, true),
            Access::Note(t) => (t, tokens::color::dark::TEXT_SECONDARY, false),
        };
        self.status.setStringValue(&NSString::from_str(text));
        self.status.setTextColor(Some(&rgb(color)));
        self.allow.setHidden(!blocked);
        self.mark.setHidden(!blocked);
        crate::ui::make_primary(&self.allow, tokens::radius::CONTROL);
        let w = {
            use objc2_app_kit::NSAttributedStringNSStringDrawing;
            self.status.attributedStringValue().size().width.ceil() + 4.0
        };
        let right = if blocked { CX + CW - BUTTON_W - 12.0 } else { CX + CW };
        self.status.setFrame(NSRect::new(NSPoint::new(right - w, self.mid - 9.0), NSSize::new(w, 18.0)));
        self.mark.setFrame(NSRect::new(NSPoint::new(right - w - 6.0 - 16.0, self.mid - 8.0), NSSize::new(16.0, 16.0)));
    }
}

fn shortcut_from(event: &NSEvent) -> Option<String> {
    let f = event.modifierFlags();
    let (cmd, ctrl, opt, shift) = (
        f.contains(NSEventModifierFlags::Command),
        f.contains(NSEventModifierFlags::Control),
        f.contains(NSEventModifierFlags::Option),
        f.contains(NSEventModifierFlags::Shift),
    );
    if !(cmd || ctrl || opt) {
        return None; // a shortcut needs Cmd, Ctrl or Opt
    }
    let key = if event.keyCode() == 49 {
        "Space".to_string()
    } else {
        let c = event.charactersIgnoringModifiers()?.to_string().to_uppercase();
        if c.len() == 1 && c.chars().all(|c| c.is_ascii_alphanumeric()) { c } else { return None }
    };
    let mods = if cmd && ctrl && opt && shift {
        "Hyper".to_string()
    } else {
        [(cmd, "Cmd"), (ctrl, "Ctrl"), (opt, "Opt"), (shift, "Shift")].iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect::<Vec<_>>().join("+")
    };
    Some(format!("{mods}+{key}"))
}

fn start_recording(which: Recording) {
    RECORDING.with(|r| r.set(Some(which)));
    crate::app::suspend_shortcuts();
    UI.with(|u| {
        if let Some(ui) = u.borrow().as_ref() {
            let b = if which == Recording::Launcher { &ui.launcher } else { &ui.clipboard };
            crate::ui::set_title(b, "Press new shortcut…", tokens::color::dark::TEXT);
            b.setToolTip(Some(ns_string!("Esc cancels")));
        }
    });
}

fn finish_recording(shortcut: Option<String>) {
    let Some(which) = RECORDING.with(|r| r.take()) else { return };
    if let Some(s) = shortcut {
        let other = { let c = config::get(); if which == Recording::Launcher { c.clipboard } else { c.launcher } };
        if s.eq_ignore_ascii_case(&other) {
            let what = if which == Recording::Launcher { "the clipboard" } else { "search" };
            let mouse = NSEvent::mouseLocation();
            crate::hud::show(&format!("{} already opens {what}", crate::ui::shortcut_label(&s)), NSPoint::new(mouse.x, mouse.y + 40.0));
        } else {
            config::update(|c| if which == Recording::Launcher { c.launcher = s } else { c.clipboard = s });
        }
    }
    crate::app::resume_shortcuts();
    refresh();
}

/// Bring every control in line with the saved settings and the system state.
/// The equaliser's state or the devices changed: show it.
pub fn sound_changed() {
    refresh();
    crate::equalizer::reload();
}

/// An Output or Microphone menu item: add the device to the end of the order, or take it out; the last item
/// clears the order (macOS chooses again).
fn pick_device(sender: Option<&AnyObject>, output: bool) {
    let Some(item) = sender.and_then(|s| s.downcast_ref::<NSPopUpButton>()).and_then(|p| p.selectedItem()) else { return };
    let tag = item.tag();
    let name = CHOICES.with(|c| {
        let c = c.borrow();
        let list = if output { &c.0 } else { &c.1 };
        usize::try_from(tag).ok().and_then(|i| list.get(i).cloned())
    });
    config::update(|s| {
        let order = if output { &mut s.sound.outputs } else { &mut s.sound.inputs };
        match name {
            None => order.clear(),
            Some(n) => match order.iter().position(|o| *o == n) {
                Some(i) => {
                    order.remove(i);
                }
                None => order.push(n),
            },
        }
    });
}

/// Fill a pull-down with the devices: chosen ones first in their order (numbered), then the rest connected.
fn fill_choices(menu: &NSPopUpButton, order: &[String], connected: &[String]) -> Vec<String> {
    let mut names: Vec<String> = order.to_vec();
    names.extend(connected.iter().filter(|c| !order.contains(c)).cloned());
    menu.removeAllItems();
    let title = match order {
        [] => "macOS chooses".to_string(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first}, then {}", rest.join(", then ")),
    };
    menu.addItemWithTitle(&NSString::from_str(&title));
    for (i, n) in names.iter().enumerate() {
        let shown = match (order.iter().position(|o| o == n), connected.contains(n)) {
            (Some(at), true) => format!("{}. {n}", at + 1),
            (Some(at), false) => format!("{}. {n} (not connected)", at + 1),
            (None, _) => n.clone(),
        };
        menu.addItemWithTitle(&NSString::from_str(&shown));
        if let Some(item) = menu.lastItem() {
            item.setTag(i as isize);
            item.setState(if order.contains(n) { NSControlStateValueOn } else { NSControlStateValueOff });
        }
    }
    if !order.is_empty() {
        if let Some(m) = menu.menu() {
            m.addItem(&objc2_app_kit::NSMenuItem::separatorItem(MainThreadMarker::new().unwrap()));
        }
        menu.addItemWithTitle(ns_string!("Let macOS Choose"));
        if let Some(item) = menu.lastItem() {
            item.setTag(-1);
        }
    }
    names
}

/// Keep a popup in sync with `current`, appending a custom item when `settings.toml` holds a valid non-preset value.
fn sync_popup_value(popup: &NSPopUpButton, presets: &[String], current: &str) {
    let base = presets.len() as isize;
    while popup.numberOfItems() > base {
        popup.removeItemAtIndex(popup.numberOfItems() - 1);
    }
    if let Some(i) = presets.iter().position(|p| p == current) {
        popup.selectItemAtIndex(i as isize);
    } else {
        popup.addItemWithTitle(&NSString::from_str(current));
        popup.selectItemAtIndex(base);
    }
}

pub fn visible() -> bool {
    UI.with(|u| u.borrow().as_ref().is_some_and(|ui| ui.window.isVisible()))
}

pub fn refresh() {
    if !visible() {
        return;
    }
    refresh_now();
}

fn refresh_now() {
    let s = config::get();
    UI.with(|u| {
        let Some(ui) = u.borrow().as_ref().map(|ui| {
            (ui.launcher.clone(), ui.clipboard.clone(), ui.folders.clone(), ui.login.clone(), ui.private_allow.clone(), ui.home_only.clone(), ui.ignored.clone(), ui.breaks_status.clone(), ui.journal_status.clone(), ui.ignore_reset.clone(), ui.history_count.clone())
        }) else {
            return;
        };
        let (launcher, clipboard, folders, login, private_allow, home_only, ignored, breaks_status, journal_status, ignore_reset, history_count) = ui;
        if let Some(ui) = u.borrow().as_ref() {
            ui.glass_slider.setDoubleValue(s.glass);
            if let Some(i) = RESULTS.iter().position(|&n| n == s.results) {
                ui.results.selectItemAtIndex(i as isize);
            }
            ui.recent.setState(if s.recent_apps { NSControlStateValueOn } else { NSControlStateValueOff });
            ui.paste.setState(if s.paste { NSControlStateValueOn } else { NSControlStateValueOff });
            if let Some(i) = HISTORY.iter().position(|&n| n == s.history) {
                ui.keep.selectItemAtIndex(i as isize);
            }
            ui.breaks_on.setState(if s.breaks.enabled { NSControlStateValueOn } else { NSControlStateValueOff });
            if let Some(i) = BREAK_EVERY.iter().position(|&m| m == s.breaks.mini_every_min) {
                ui.break_every.selectItemAtIndex(i as isize);
            }
            if let Some(i) = BREAK_SECONDS.iter().position(|&sec| sec == s.breaks.mini_seconds) {
                ui.break_length.selectItemAtIndex(i as isize);
            }
            ui.weekends.setState(if s.breaks.weekends_off { NSControlStateValueOn } else { NSControlStateValueOff });
            ui.journal_on.setState(if s.journal.enabled { NSControlStateValueOn } else { NSControlStateValueOff });
            if let Some(i) = JOURNAL_AT.iter().position(|&t| t == s.journal.at) {
                ui.journal_at.selectItemAtIndex(i as isize);
            }
            ui.sleep_on.setState(if s.sleep.enabled { NSControlStateValueOn } else { NSControlStateValueOff });
            ui.sleep_status.setStringValue(&NSString::from_str(&crate::sleep::status_line()));
            let eff_after = s.sleep.schedule().after.format("%H:%M").to_string();
            sync_popup_value(&ui.sleep_after, &SLEEP_AFTER.map(str::to_string), &eff_after);
            let every_presets: Vec<String> = SLEEP_EVERY.iter().map(|m| format!("{m} min")).collect();
            sync_popup_value(&ui.sleep_every, &every_presets, &format!("{} min", s.sleep.every_min.max(1)));
            ui.sleep_after.setEnabled(s.sleep.enabled);
            ui.sleep_every.setEnabled(s.sleep.enabled);
        }
        ignore_reset.setHidden(s.ignore_apps == config::Settings::default().ignore_apps);
        let (items, pinned) = crate::clipboard::counts();
        history_count.setStringValue(&NSString::from_str(&format!("{items} items, {pinned} pinned")));
        breaks_status.setStringValue(&NSString::from_str(&crate::breaks::status_line()));
        if let Some(ui) = u.borrow().as_ref() {
            let mode_idx = BreakMode::ALL.iter().position(|m| *m == s.breaks.mode).unwrap_or(0);
            ui.break_mode.selectItemAtIndex(mode_idx as isize);
            let look_away = s.breaks.mode == BreakMode::LookAway;
            ui.break_every.setEnabled(!look_away);
            ui.break_length.setEnabled(!look_away);
            let help_line = if !look_away {
                "Timed breaks with quotes on your schedule".to_string()
            } else {
                match gaze::download_status(&config::support_dir()) {
                    gaze::DownloadStatus::Ready => "20 s every 20 min, 3 s warning, no quotes. Camera only during breaks.".to_string(),
                    gaze::DownloadStatus::Downloading => "Downloading local gaze model (7 MB)...".to_string(),
                    gaze::DownloadStatus::Failed(why) => format!("Gaze model download failed: {why}"),
                    gaze::DownloadStatus::Missing => "20 s every 20 min, 3 s warning, no quotes (7 MB local model).".to_string(),
                }
            };
            ui.break_mode_help.setStringValue(&NSString::from_str(&help_line));
            ui.camera_access.set(if !look_away {
                Access::Note("Used only in Look away mode")
            } else {
                match crate::camera::access() {
                    crate::camera::CameraAccess::Authorized => Access::Allowed,
                    crate::camera::CameraAccess::NotDetermined | crate::camera::CameraAccess::Denied => Access::Blocked,
                }
            });
        }
        // The time has its own row below: here, only whether today's note is done.
        let journal_line = if !s.journal.enabled {
            "Off".to_string()
        } else if crate::journal::written_today() {
            "Today's note is written".to_string()
        } else {
            "One short note each evening".to_string()
        };
        journal_status.setStringValue(&NSString::from_str(&journal_line));
        if let Some(ui) = u.borrow().as_ref() {
            let names: Vec<String> = s.journal.habits.iter().map(|h| h.label.clone()).collect();
            ui.habits_help.setStringValue(&NSString::from_str(&if names.is_empty() { "None yet: the journal asks only for the day and a note".to_string() } else { names.join(", ") }));
            fill_pulldown(&ui.rename, "Rename", &names, |_| false);
            fill_pulldown(&ui.remove, "Remove", &names, |_| false);
            let at = EveningFlow::ALL.iter().position(|f| *f == s.journal.evening).unwrap_or(1);
            ui.evening.selectItemAtIndex(at as isize);
            let drills: Vec<String> = evening::DRILLS.iter().map(|d| evening::title(*d).to_string()).collect();
            let pool = s.journal.drills.places();
            let title = match pool.as_slice() {
                [] => "Daily Sharp only".to_string(),
                [one] => evening::title(*one).to_string(),
                many => format!("{} drills", many.len()),
            };
            fill_pulldown(&ui.pool, &title, &drills, |i| pool.contains(&evening::DRILLS[i]));
            let picked = match s.journal.drills.mode {
                DrillMode::Random => 0,
                DrillMode::Pick => evening::DRILLS.iter().position(|d| d.id() == s.journal.drills.pick).map_or(1, |i| i + 1),
            };
            ui.pick.selectItemAtIndex(picked as isize);
            // The journal alone deals no drill, and one picked drill needs no pool.
            let deals = s.journal.evening != EveningFlow::JournalOnly;
            ui.pool.setEnabled(deals && s.journal.drills.mode == DrillMode::Random);
            ui.pick.setEnabled(deals);
        }
        // App names for the ignored bundle ids; an id with no installed app shows as itself.
        let names: Vec<String> = s
            .ignore_apps
            .iter()
            .map(|id| {
                objc2_app_kit::NSWorkspace::sharedWorkspace()
                    .URLForApplicationWithBundleIdentifier(&NSString::from_str(id))
                    .and_then(|u| u.URLByDeletingPathExtension())
                    .and_then(|u| u.lastPathComponent())
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| id.clone())
            })
            .collect();
        ignored.setStringValue(&NSString::from_str(&if names.is_empty() { "Nothing".to_string() } else { names.join(", ") }));
        home_only.setHidden(s.file_search == ["~"]);
        let open = crate::access::folders_allowed();
        private_allow.setHidden(open);
        crate::ui::set_title(&launcher, &crate::ui::shortcut_label(&s.launcher), tokens::color::dark::TEXT);
        crate::ui::set_title(&clipboard, &crate::ui::shortcut_label(&s.clipboard), tokens::color::dark::TEXT);
        let trusted = crate::access::trusted();
        let status = if !s.paste {
            "Off: the item is copied, you press ⌘V"
        } else if trusted {
            "Choosing an item types it where you were writing"
        } else {
            "Accessibility is required: until it is allowed, items are only copied"
        };
        if let Some(ui) = u.borrow().as_ref() {
            ui.paste_status.setStringValue(&NSString::from_str(status));
            ui.paste_access.set(if trusted { Access::Allowed } else { Access::Blocked });
        }
        let names: Vec<String> = s.file_search.iter().map(|f| if f == "~" { "Home folder".to_string() } else { f.clone() }).collect();
        let private = if open { ", with Desktop, Documents and Downloads" } else { ". Desktop, Documents and Downloads need your OK" };
        folders.setStringValue(&NSString::from_str(&format!("{}{private}", names.join(", "))));
        login.setState(if crate::access::open_at_login() { NSControlStateValueOn } else { NSControlStateValueOff });
        if let Some(ui) = u.borrow().as_ref() {
            ui.updates.setState(if s.updates { NSControlStateValueOn } else { NSControlStateValueOff });
            ui.update_status.setStringValue(&NSString::from_str(&livae_core::update::status_line()));
            let offered = livae_core::update::available().is_some();
            ui.update.setEnabled(!livae_core::update::installing());
            let title = if offered { "Update" } else { "Check Now" };
            if ui.update.title().to_string() != title {
                crate::ui::set_title(&ui.update, title, tokens::color::dark::TEXT);
            }
        }
        if let Some(sw) = u.borrow().as_ref().map(|ui| ui.expansion.clone()) {
            sw.setState(if s.expansion { NSControlStateValueOn } else { NSControlStateValueOff });
            let first = s.snippets.first().map(|x| format!(", e.g. {}", x.trigger)).unwrap_or_default();
            let line = if !s.expansion {
                format!("Off: triggers like {} stay as typed", s.snippets.first().map(|x| x.trigger.as_str()).unwrap_or(":date"))
            } else if crate::access::trusted() {
                format!("On: {} snippets{first}", s.snippets.len())
            } else {
                "Accessibility is required: until it is allowed, triggers stay as typed".to_string()
            };
            if let Some(ui) = u.borrow().as_ref() {
                ui.expansion_status.setStringValue(&NSString::from_str(&line));
                ui.expansion_access.set(if crate::access::trusted() { Access::Allowed } else { Access::Blocked });
            }
        }
        if let Some((outputs, inputs, eq)) = u.borrow().as_ref().map(|ui| (ui.outputs.clone(), ui.inputs.clone(), ui.eq.clone())) {
            let devices = crate::sound::devices();
            let names = |out: bool| devices.iter().filter(|d| if out { d.output } else { d.input }).map(|d| d.name.clone()).collect::<Vec<_>>();
            let o = fill_choices(&outputs, &s.sound.outputs, &names(true));
            // The output in use, by name, and the rule that picked it.
            let now = crate::sound::default_device(true).and_then(|id| devices.iter().find(|d| d.id == id)).map(|d| d.name.clone());
            let how = if s.sound.outputs.is_empty() { "macOS picks it" } else { "the first connected one in your list" };
            let line = match now {
                Some(n) => format!("Now {n}: {how}"),
                None => format!("{}{}", how[..1].to_uppercase(), &how[1..]),
            };
            if let Some(ui) = u.borrow().as_ref() {
                ui.outputs_help.setStringValue(&NSString::from_str(&line));
            }
            let i = fill_choices(&inputs, &s.sound.inputs, &names(false));
            CHOICES.with(|c| *c.borrow_mut() = (o, i));
            eq.setState(if s.sound.eq { NSControlStateValueOn } else { NSControlStateValueOff });
            let status = crate::sound::status();
            if let Some(ui) = u.borrow().as_ref() {
                // The switch already says off: then the line says what it does.
                let line = if status == crate::sound::Status::Off { "Plays every app through your curves".to_string() } else { status.text() };
                ui.eq_status.setStringValue(&NSString::from_str(&line));
                ui.eq_access.set(match status {
                    crate::sound::Status::NeedsPermission | crate::sound::Status::NeedsMicrophone => Access::Blocked,
                    crate::sound::Status::Running(_) | crate::sound::Status::Flat(_) => Access::Allowed,
                    _ => Access::Note("macOS asks when the equaliser starts"),
                });
            }
        }
    });
}

/// The window's panes by id, for `--design-dump`.
pub fn panes() -> Vec<&'static str> {
    PANES.iter().map(|p| p.0).collect()
}

/// Show one pane (by id) and mark it in the sidebar; builds the window if needed.
pub fn show_pane(pane: &str) {
    if UI.with(|u| u.borrow().is_none()) {
        build(MainThreadMarker::new().unwrap());
        refresh_now();
    }
    let chosen = PANES.iter().position(|p| p.0 == pane).unwrap_or(0);
    PANE.with(|p| p.set(chosen));
    UI.with(|u| {
        if let Some(ui) = u.borrow().as_ref() {
            for (i, (view, button)) in ui.panes.iter().enumerate() {
                view.setHidden(i != chosen);
                let f = button.frame();
                if i == chosen {
                    let lane = NSRect::new(NSPoint::new(0.0, f.origin.y), NSSize::new(f.origin.x + f.size.width, f.size.height));
                    crate::ui::place_lane(&ui.selection, lane, false);
                }
                let color = crate::ui::rgb(if i == chosen { livae_core::paint::SELECTED } else { tokens::color::dark::TEXT });
                for label in button.subviews().iter().filter_map(|v| v.downcast::<NSTextField>().ok()) {
                    label.setTextColor(Some(&color));
                }
            }
        }
    });
}

pub fn window() -> Option<Retained<NSWindow>> {
    UI.with(|u| u.borrow().as_ref().map(|ui| ui.window.clone()))
}

pub fn set_glass(darkness: f64) {
    UI.with(|u| {
        if let Some(ui) = u.borrow().as_ref() {
            ui.glass.set_darkness(darkness.max(0.85));
        }
    });
}

pub fn show() {
    let mtm = MainThreadMarker::new().unwrap();
    let exists = UI.with(|u| u.borrow().is_some());
    if !exists {
        build(mtm);
    }
    refresh_now();
    UI.with(|u| {
        if let Some(ui) = u.borrow().as_ref() {
            ui.window.center();
            crate::ui::present(&ui.window);
            crate::motion::show(&ui.window, crate::motion::Kind::Bloom);
        }
    });
    if !crate::app::offscreen() {
        #[allow(deprecated)]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    }
    crate::app::schedule_housekeeping();
}

/// Lays out one pane top-down: rows of a label, its controls on the right edge, and an optional help line under
/// the label at the column's full width.
struct Pane<'a> {
    mtm: MainThreadMarker,
    view: &'a NSView,
    top: f64,
}

impl Pane<'_> {
    fn place(&self, v: &NSView, x: f64, top: f64, w: f64, h: f64) {
        v.setFrame(NSRect::new(NSPoint::new(x, H - top - h), NSSize::new(w, h)));
        self.view.addSubview(v);
    }

    fn title(&mut self, title: &str) {
        let t = text(self.mtm, title, 20.0, tokens::color::dark::TEXT);
        t.setFont(Some(&crate::font::sans(20.0, unsafe { objc2_app_kit::NSFontWeightMedium })));
        self.place(&t, CX, self.top, CW, 28.0);
        self.top += 28.0 + 16.0;
    }

    /// A row: `controls` (view, width, height) from the right edge inwards, `help` under the label.
    fn row(&mut self, label: &str, controls: &[(&NSView, f64, f64)], help: Option<&NSTextField>) {
        let mut right = CX + CW;
        for (c, w, h) in controls {
            self.place(c, right - w, self.top + (ROW - h) / 2.0, *w, *h);
            right -= w + 8.0;
        }
        let l = text(self.mtm, label, tokens::text::READING.size, tokens::color::dark::TEXT);
        l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        self.place(&l, CX, self.top + 10.0, right - CX - 8.0, 24.0);
        match help {
            Some(h) => {
                h.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
                self.place(h, CX, self.top + 38.0, CW, 18.0);
                self.top += ROW_HELP;
            }
            None => self.top += ROW,
        }
    }

    /// The space between groups, with a hairline across it from the pane's edge (where the sidebar ends), fading right.
    fn group(&mut self) {
        let line = crate::ui::hairline(self.mtm, &crate::ui::white(1.0));
        self.place(&line, SIDEBAR, self.top + GROUP / 2.0 - 0.5, W - SIDEBAR, 1.0);
        self.top += GROUP;
    }
}

fn build(mtm: MainThreadMarker) {
    let s = config::get();
    let this = Target::alloc(mtm).set_ivars(());
    let target: Retained<Target> = unsafe { msg_send![super(this), init] };
    let tgt = Some(&*target as &AnyObject);
    let window = crate::ui::titled_window(mtm, NSSize::new(W, H));
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(ns_string!("Livae Settings"));
    window.setTitlebarAppearsTransparent(true);
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
    window.setMovableByWindowBackground(true);
    let glass = Glass::new(mtm, 0.0, s.glass.max(0.85));
    window.setContentView(Some(&glass.root));
    let root: &NSView = &glass.content;

    // The sidebar: one row per pane, its icon and name; the chosen one sits on the lit lane from the window's edge,
    // its name white. Arrow keys and Cmd+1 to 8 move between panes too.
    let selection = crate::ui::lane(mtm);
    root.addSubview(&selection);
    let mut buttons = Vec::new();
    for i in 0..PANES.len() {
        let frame = NSRect::new(NSPoint::new(12.0, H - TITLEBAR - 8.0 - (i as f64 + 1.0) * 36.0 + 4.0), NSSize::new(SIDEBAR - 24.0, 32.0));
        let row = SidebarRow::new(mtm, i, frame);
        root.addSubview(&row);
        buttons.push(row);
    }

    let switch = |on: bool, action: objc2::runtime::Sel| {
        let sw = NSSwitch::new(mtm);
        sw.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
        unsafe {
            sw.setTarget(tgt);
            sw.setAction(Some(action));
        }
        sw
    };
    let button = |title: &str, action: objc2::runtime::Sel| {
        let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), tgt, Some(action), mtm) };
        crate::ui::make_ordinary(&b);
        b
    };
    let popup = |items: Vec<String>, selected: usize, action: objc2::runtime::Sel| {
        let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, false);
        p.setControlSize(objc2_app_kit::NSControlSize::Large);
        crate::ui::make_field(&p);
        for t in items {
            p.addItemWithTitle(&NSString::from_str(&t));
        }
        p.selectItemAtIndex(selected as isize);
        unsafe {
            p.setTarget(tgt);
            p.setAction(Some(action));
        }
        p
    };
    let pulldown = |action: objc2::runtime::Sel| {
        let p = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, true);
        p.setControlSize(objc2_app_kit::NSControlSize::Large);
        crate::ui::make_field(&p);
        unsafe {
            p.setTarget(tgt);
            p.setAction(Some(action));
        }
        p
    };
    let help = || text(mtm, "", 14.0, tokens::color::dark::TEXT_SECONDARY);
    let pane_view = || {
        let v = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(W, H)));
        root.addSubview(&v);
        v
    };
    let mut views = Vec::new();

    // General: the two shortcuts, login, the glass, and Livae itself.
    let v = pane_view();
    let mut p = Pane { mtm, view: &v, top: TITLEBAR - 8.0 };
    p.title("General");
    let launcher = button(&s.launcher, sel!(recordLauncher:));
    let clipboard = button(&s.clipboard, sel!(recordClipboard:));
    p.row("Search shortcut", &[(&launcher, VALUE_W, CONTROL_H)], None);
    p.row("Clipboard shortcut", &[(&clipboard, VALUE_W, CONTROL_H)], None);
    p.group();
    let login = switch(false, sel!(loginToggled:));
    p.row("Open at login", &[(&login, 40.0, 22.0)], None);
    let slider = unsafe { NSSlider::sliderWithValue_minValue_maxValue_target_action(s.glass, 0.0, 1.0, tgt, Some(sel!(glassChanged:)), mtm) };
    slider.setContinuous(true);
    let glass_help = help();
    glass_help.setStringValue(ns_string!("Darker is easier to read"));
    p.row("Glass", &[(&slider, VALUE_W, 24.0)], Some(&glass_help));
    // The slider's two ends, named for what they do, under them; the help line keeps to the left.
    let sf = slider.frame();
    for (word, x, align) in [("Clear", sf.origin.x, objc2_app_kit::NSTextAlignment::Left), ("Dark", sf.origin.x + sf.size.width - 60.0, objc2_app_kit::NSTextAlignment::Right)] {
        let t = text(mtm, word, 12.0, tokens::color::dark::TEXT);
        t.setFont(Some(&crate::font::sans(12.0, unsafe { objc2_app_kit::NSFontWeightMedium })));
        t.setAlignment(align);
        t.setFrame(NSRect::new(NSPoint::new(x, sf.origin.y - 18.0), NSSize::new(60.0, 16.0)));
        v.addSubview(&t);
    }
    let gf = glass_help.frame();
    glass_help.setFrame(NSRect::new(gf.origin, NSSize::new(CW - VALUE_W - 16.0, gf.size.height)));
    p.group();
    let updates = switch(s.updates, sel!(updatesToggled:));
    let update = button("Check Now", sel!(updatePressed:));
    let update_status = help();
    p.row("Look for updates", &[(&updates, 40.0, 22.0), (&update, BUTTON_W, CONTROL_H)], Some(&update_status));
    let welcome = button("Show…", sel!(openWelcome:));
    p.row("Welcome", &[(&welcome, BUTTON_W, CONTROL_H)], None);
    views.push(v);

    // Search: how many rows, where files are looked for, and what the empty search shows.
    let v = pane_view();
    let mut p = Pane { mtm, view: &v, top: TITLEBAR - 8.0 };
    p.title("Search");
    let results = popup(RESULTS.iter().map(|n| n.to_string()).collect(), RESULTS.iter().position(|&n| n == s.results).unwrap_or(4), sel!(resultsChanged:));
    let results_help = help();
    results_help.setStringValue(ns_string!("The clipboard shows the same number"));
    p.row("Results shown", &[(&results, VALUE_W, CONTROL_H)], Some(&results_help));
    let recent = switch(s.recent_apps, sel!(recentToggled:));
    p.row("Show most used apps", &[(&recent, 40.0, 22.0)], None);
    p.group();
    let add = button("Add…", sel!(addFolder:));
    let reset = button("Use Home Only", sel!(resetFolders:));
    // Where it looks, with Desktop, Documents and Downloads in the same line (macOS asks for those apart).
    let folders = help();
    let private_allow = button("Allow…", sel!(allowFolders:));
    p.row("Search in", &[(&add, BUTTON_W, CONTROL_H), (&reset, 132.0, CONTROL_H), (&private_allow, BUTTON_W, CONTROL_H)], Some(&folders));
    views.push(v);

    // Clipboard: pasting, how much is kept, what is never recorded.
    let v = pane_view();
    let mut p = Pane { mtm, view: &v, top: TITLEBAR - 8.0 };
    p.title("Clipboard");
    let paste = switch(s.paste, sel!(pasteToggled:));
    let allow = button("Allow…", sel!(allowAccessibility:));
    let paste_status = help();
    p.row("Paste into the app in front", &[(&paste, 40.0, 22.0)], Some(&paste_status));
    let paste_access = Permission::new(&mut p, "Accessibility", &allow);
    p.group();
    let keep = popup(HISTORY.iter().map(|n| format!("{n} items")).collect(), HISTORY.iter().position(|&n| n == s.history).unwrap_or(1), sel!(historyChanged:));
    p.row("Keep", &[(&keep, VALUE_W, CONTROL_H)], None);
    let clear_btn = button("Clear…", sel!(clearHistory:));
    let history_count = help();
    p.row("History", &[(&clear_btn, BUTTON_W, CONTROL_H)], Some(&history_count));
    p.group();
    let ignore_add = button("Add…", sel!(addIgnored:));
    let ignore_reset = button("Reset", sel!(resetIgnored:));
    let ignored = help();
    p.row("Never record from", &[(&ignore_add, BUTTON_W, CONTROL_H), (&ignore_reset, BUTTON_W, CONTROL_H)], Some(&ignored));
    views.push(v);

    // Breaks.
    let v = pane_view();
    let mut p = Pane { mtm, view: &v, top: TITLEBAR - 8.0 };
    p.title("Breaks");
    let breaks_on = switch(s.breaks.enabled, sel!(breaksToggled:));
    let breaks_status = help();
    p.row("Break reminders", &[(&breaks_on, 40.0, 22.0)], Some(&breaks_status));
    p.group();
    let break_mode = popup(
        BreakMode::ALL.iter().map(|m| m.label().to_string()).collect(),
        BreakMode::ALL.iter().position(|m| *m == s.breaks.mode).unwrap_or(0),
        sel!(breakModeChanged:),
    );
    let break_mode_help = help();
    p.row("Mode", &[(&break_mode, VALUE_W, CONTROL_H)], Some(&break_mode_help));
    let cam_allow = button("Allow…", sel!(allowCamera:));
    let camera_access = Permission::new(&mut p, "Camera", &cam_allow);
    p.group();
    let every = popup(BREAK_EVERY.iter().map(|m| format!("{m} min")).collect(), BREAK_EVERY.iter().position(|&m| m == s.breaks.mini_every_min).unwrap_or(1), sel!(breakEveryChanged:));
    p.row("Every", &[(&every, VALUE_W, CONTROL_H)], None);
    let length_label = |sec: u32| if sec < 60 { format!("{sec} s") } else { format!("{} min", sec / 60) };
    let length = popup(BREAK_SECONDS.iter().map(|&sec| length_label(sec)).collect(), BREAK_SECONDS.iter().position(|&x| x == s.breaks.mini_seconds).unwrap_or(0), sel!(breakLengthChanged:));
    p.row("Length", &[(&length, VALUE_W, CONTROL_H)], None);
    let weekends = switch(s.breaks.weekends_off, sel!(weekendsToggled:));
    p.row("Weekends off", &[(&weekends, 40.0, 22.0)], None);
    views.push(v);

    // Journal.
    let v = pane_view();
    let mut p = Pane { mtm, view: &v, top: TITLEBAR - 8.0 };
    p.title("Journal");
    let journal_on = switch(s.journal.enabled, sel!(journalToggled:));
    let journal_status = help();
    p.row("Evening journal", &[(&journal_on, 40.0, 22.0)], Some(&journal_status));
    p.group();
    let at = popup(JOURNAL_AT.iter().map(|t| t.to_string()).collect(), JOURNAL_AT.iter().position(|&t| t == s.journal.at).unwrap_or(2), sel!(journalAtChanged:));
    p.row("Ask at", &[(&at, VALUE_W, CONTROL_H)], None);
    let add_habit = button("Add…", sel!(addHabit:));
    let rename = pulldown(sel!(renameHabit:));
    let remove = pulldown(sel!(removeHabit:));
    let habits_help = help();
    p.row("Habits", &[(&remove, BUTTON_W, CONTROL_H), (&rename, BUTTON_W, CONTROL_H), (&add_habit, BUTTON_W, CONTROL_H)], Some(&habits_help));
    p.group();
    // One thing at a time: the journal, today's drill, or one after the other.
    let evening_menu = popup(EveningFlow::ALL.iter().map(|f| f.label().to_string()).collect(), 1, sel!(eveningChanged:));
    p.row("Evening", &[(&evening_menu, VALUE_W, CONTROL_H)], None);
    let pool = pulldown(sel!(poolPicked:));
    p.row("Drill pool", &[(&pool, VALUE_W, CONTROL_H)], None);
    let mut picks = vec!["Random from the pool".to_string()];
    picks.extend(evening::DRILLS.iter().map(|d| evening::title(*d).to_string()));
    let pick = popup(picks, 0, sel!(pickChanged:));
    p.row("Today's drill", &[(&pick, VALUE_W, CONTROL_H)], None);
    views.push(v);

    // Sound: the devices kept in use, and the equaliser.
    let v = pane_view();
    let mut p = Pane { mtm, view: &v, top: TITLEBAR - 8.0 };
    p.title("Sound");
    let outputs = pulldown(sel!(outputPicked:));
    let outputs_help = help();

    p.row("Output", &[(&outputs, VALUE_W, CONTROL_H)], Some(&outputs_help));
    let inputs = pulldown(sel!(inputPicked:));
    p.row("Microphone", &[(&inputs, VALUE_W, CONTROL_H)], None);
    p.group();
    let eq = switch(s.sound.eq, sel!(eqToggled:));
    let eq_allow = button("Allow…", sel!(allowAudio:));
    let eq_status = help();
    p.row("Equaliser", &[(&eq, 40.0, 22.0)], Some(&eq_status));
    let eq_access = Permission::new(&mut p, "Audio access", &eq_allow);
    let eq_edit = button("Edit…", sel!(editEq:));
    let curves_help = help();
    curves_help.setStringValue(ns_string!("A 10-band EQ, filters and a boost for each output"));
    p.row("Curves", &[(&eq_edit, BUTTON_W, CONTROL_H)], Some(&curves_help));
    views.push(v);

    // Text expansion: on or off, and the file that holds the snippets, quicklinks and command shortcuts.
    let v = pane_view();
    let mut p = Pane { mtm, view: &v, top: TITLEBAR - 8.0 };
    p.title("Text Expansion");
    let expansion = switch(s.expansion, sel!(expansionToggled:));
    let expansion_status = help();
    let expansion_allow = button("Allow…", sel!(allowAccessibility:));
    p.row("Expand snippets as you type", &[(&expansion, 40.0, 22.0)], Some(&expansion_status));
    let expansion_access = Permission::new(&mut p, "Accessibility", &expansion_allow);
    p.group();
    let edit = button("Edit…", sel!(editFile:));
    let edit_help = help();
    edit_help.setStringValue(ns_string!("Snippets, quicklinks and command shortcuts"));
    p.row("Settings file", &[(&edit, BUTTON_W, CONTROL_H)], Some(&edit_help));
    views.push(v);

    // Sleep (Cmd+8, last so Cmd+1 to 7 stay where they were): the nudge on or off with what it will do next, then
    // the bedtime and how often it comes back, then a look at the card. The same three groups as Breaks and Journal.
    let v = pane_view();
    let mut p = Pane { mtm, view: &v, top: TITLEBAR - 8.0 };
    p.title("Sleep");
    let sleep_on = switch(s.sleep.enabled, sel!(sleepToggled:));
    let sleep_status = help();
    p.row("Sleep nudge", &[(&sleep_on, 40.0, 22.0)], Some(&sleep_status));
    p.group();
    let sleep_after = popup(
        SLEEP_AFTER.iter().map(|t| t.to_string()).collect(),
        SLEEP_AFTER.iter().position(|&t| t == s.sleep.after).unwrap_or(4),
        sel!(sleepAfterChanged:),
    );
    p.row("Bedtime", &[(&sleep_after, VALUE_W, CONTROL_H)], None);
    let sleep_every = popup(
        SLEEP_EVERY.iter().map(|m| format!("{m} min")).collect(),
        SLEEP_EVERY.iter().position(|&m| m == s.sleep.every_min).unwrap_or(2),
        sel!(sleepEveryChanged:),
    );
    p.row("Repeat every", &[(&sleep_every, VALUE_W, CONTROL_H)], None);
    p.group();
    let sleep_preview = button("Preview…", sel!(previewSleep:));
    let sleep_help = help();
    sleep_help.setStringValue(ns_string!("Comes at bedtime and returns until you sleep or turn it off for the night"));
    p.row("Nudge card", &[(&sleep_preview, BUTTON_W, CONTROL_H)], Some(&sleep_help));
    views.push(v);

    // Shortcut recording: the next key press in this window becomes the shortcut; Esc cancels.
    let handler = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        let ev = unsafe { event.as_ref() };
        let ours = UI.with(|u| u.borrow().as_ref().is_some_and(|ui| ev.window(MainThreadMarker::new().unwrap()).is_some_and(|w| std::ptr::eq(&*w, &*ui.window))));
        if !ours {
            return event.as_ptr();
        }
        if RECORDING.with(|r| r.get()).is_none() {
            // Up and down move between panes (unless a text box has the keyboard), Cmd+1 to 8 jump to one.
            let typing = ev.window(MainThreadMarker::new().unwrap()).and_then(|w| w.firstResponder()).is_some_and(|r| r.isKindOfClass(<objc2_app_kit::NSTextView as objc2::ClassType>::class()));
            let now = PANE.with(|p| p.get());
            let cmd = ev.modifierFlags().contains(NSEventModifierFlags::Command);
            let digit = ev.charactersIgnoringModifiers().map(|c| c.to_string()).and_then(|c| c.parse::<usize>().ok());
            let next = match ev.keyCode() {
                125 if !typing && !cmd => Some((now + 1).min(PANES.len() - 1)),
                126 if !typing && !cmd => Some(now.saturating_sub(1)),
                _ if cmd => digit.filter(|d| (1..=PANES.len()).contains(d)).map(|d| d - 1),
                _ => None,
            };
            if let Some(i) = next {
                show_pane(PANES[i].0);
                return std::ptr::null_mut();
            }
            return event.as_ptr();
        }
        if ev.keyCode() == 53 {
            finish_recording(None);
            return std::ptr::null_mut();
        }
        match shortcut_from(ev) {
            Some(s) => {
                finish_recording(Some(s));
                std::ptr::null_mut()
            }
            None => std::ptr::null_mut(),
        }
    });
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler) };

    window.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    UI.with(|u| {
        *u.borrow_mut() = Some(Ui {
            window, glass, glass_slider: slider, launcher, clipboard, results, recent, folders, home_only: reset, paste, keep, ignored, ignore_reset, history_count,
            breaks_on, breaks_status, break_mode, break_mode_help, break_every: every, break_length: length, weekends, camera_access,
            journal_on, journal_at: at, journal_status, sleep_on, sleep_status, sleep_after, sleep_every,
            habits_help, rename, remove, evening: evening_menu, pool, pick, private_allow, login, updates, update, update_status, expansion, paste_access, paste_status, expansion_access, expansion_status, eq_access, eq_status, outputs_help, outputs, inputs, eq,
            panes: views.into_iter().zip(buttons).collect(), selection, _target: target, _monitor: monitor,
        })
    });
    show_pane("general");
}
