//! App start: menu-bar item, the two global shortcuts (from Settings, retried until free), the click-outside
//! monitor, and live reaction to settings changes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};

use block2::RcBlock;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, AllocAnyThread, MainThreadOnly, Message};
use livae_core::needs::{self, Need};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSAutoresizingMaskOptions, NSColor, NSEvent, NSEventMask, NSImage,
    NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength, NSView,
};
use objc2_foundation::{ns_string, MainThreadMarker, NSData, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSTimer};

use crate::config::{self, Settings};
use livae_core::paint;


static LAUNCHER_ID: AtomicU32 = AtomicU32::new(0);
static CLIPBOARD_ID: AtomicU32 = AtomicU32::new(0);

/// `--test`: a throwaway copy for checks; no shortcuts, no clipboard recording or saving, no login item.
pub fn test_mode() -> bool {
    std::env::args().any(|a| a == "--test")
}

/// `--test --offscreen`: windows open far outside every screen and never take the focus, so checks can read
/// them while the owner keeps working.
pub fn offscreen() -> bool {
    test_mode() && std::env::args().any(|a| a == "--offscreen")
}

/// "Hyper+Space", "Cmd+Shift+L", "Ctrl+Opt+Left" (Hyper = the four modifiers Caps Lock sends through Karabiner).
fn hotkey(text: &str) -> Option<HotKey> {
    use livae_core::shortcut::{self, Key};
    let s = shortcut::parse(text, shortcut::HYPER_MAC)?;
    let mut mods = Modifiers::empty();
    mods.set(Modifiers::CONTROL, s.mods.ctrl);
    mods.set(Modifiers::ALT, s.mods.alt);
    mods.set(Modifiers::SHIFT, s.mods.shift);
    mods.set(Modifiers::META, s.mods.meta);
    let code = match s.key {
        Key::Space => Code::Space,
        Key::Letter(c) => format!("Key{c}").parse().ok()?,
        Key::Digit(d) => format!("Digit{d}").parse().ok()?,
        Key::Left => Code::ArrowLeft,
        Key::Right => Code::ArrowRight,
        Key::Up => Code::ArrowUp,
        Key::Down => Code::ArrowDown,
        Key::Return => Code::Enter,
    };
    Some(HotKey::new(Some(mods), code))
}

type MarkState = (bool, Option<[u8; 3]>, bool, String, u64, u64);

struct Shortcuts {
    manager: GlobalHotKeyManager,
    active: Vec<HotKey>,
    /// Shortcuts another app held when we asked; retried every few seconds instead of silently lost.
    pending: Vec<HotKey>,
    suspended: bool,
    status: Retained<NSStatusItem>,
    /// The mark's dot: what needs you, in its colour (see `livae_core::needs`).
    dot: Retained<NSView>,
    search: Retained<NSMenuItem>,
    clip: Retained<NSMenuItem>,
    /// Last painted mark state `(done, dot, paused, tip)` to avoid redundant AppKit mutations on idle ticks.
    last_mark: RefCell<Option<MarkState>>,
}

/// Show `shortcut` ("Hyper+V", "Opt+Space") at the right edge of a menu item, the way macOS menus do.
fn show_shortcut(item: &NSMenuItem, shortcut: &str) {
    use livae_core::shortcut::{self, Key};
    use objc2_app_kit::NSEventModifierFlags as M;
    let mut mask = M::empty();
    let mut key = String::new();
    if let Some(s) = shortcut::parse(shortcut, shortcut::HYPER_MAC) {
        mask.set(M::Control, s.mods.ctrl);
        mask.set(M::Option, s.mods.alt);
        mask.set(M::Shift, s.mods.shift);
        mask.set(M::Command, s.mods.meta);
        key.push(match s.key {
            Key::Space => ' ',
            // Lower case: a capital would add ⇧.
            Key::Letter(c) => c.to_ascii_lowercase(),
            Key::Digit(d) => char::from(b'0' + d),
            // AppKit's own characters for the arrow keys (NSUpArrowFunctionKey and the ones after it).
            Key::Up => '\u{f700}',
            Key::Down => '\u{f701}',
            Key::Left => '\u{f702}',
            Key::Right => '\u{f703}',
            Key::Return => '\r',
        });
    }
    item.setKeyEquivalent(&NSString::from_str(&key));
    item.setKeyEquivalentModifierMask(mask);
}

thread_local! {
    /// The disabled first line of the Breaks submenu ("Next break in 12 min"), refreshed when the menu opens.
    static BREAKS_STATUS: RefCell<Option<Retained<NSMenuItem>>> = const { RefCell::new(None) };
    static JOURNAL_STATUS: RefCell<Option<Retained<NSMenuItem>>> = const { RefCell::new(None) };
    static SLEEP_STATUS: RefCell<Option<Retained<NSMenuItem>>> = const { RefCell::new(None) };
    /// Night shift in the menu: its item, on or off, and tonight.
    static NIGHT_ITEMS: RefCell<Option<[Retained<NSMenuItem>; 3]>> = const { RefCell::new(None) };
    /// Adaptive housekeeping timer: 30 s idle, 5 s while pending shortcuts or Settings/Welcome are open.
    static HOUSEKEEPING: RefCell<Option<(Retained<NSTimer>, f64)>> = const { RefCell::new(None) };
    /// The menu-bar menu, for `--design-dump`.
    static MENU: RefCell<Option<Retained<NSMenu>>> = const { RefCell::new(None) };
    /// The Equaliser item (its subtitle is the status), its on/off item and its compare item.
    static EQ_ITEMS: RefCell<Option<[Retained<NSMenuItem>; 3]>> = const { RefCell::new(None) };
    static SHORTCUTS: RefCell<Option<Shortcuts>> = const { RefCell::new(None) };
    /// Hotkey id to the launcher command it runs (`[hotkeys]` in the settings).
    static COMMANDS: RefCell<HashMap<u32, &'static livae_core::commands::Def>> = RefCell::new(HashMap::new());
    static NEEDS: RefCell<NeedLines> = const { RefCell::new(NeedLines { items: Vec::new(), line: None, target: None }) };
}

/// The menu's first lines (what needs you), the hairline under them, and the target of their actions.
struct NeedLines {
    items: Vec<Retained<NSMenuItem>>,
    line: Option<Retained<NSMenuItem>>,
    target: Option<Retained<AppDelegate>>,
}

/// What needs you now: one list for the mark's dot and the menu's first lines.
fn needs_now(shortcut_taken: bool) -> Vec<Need> {
    needs::needs(
        crate::breaks::due(),
        shortcut_taken,
        config::broken(),
        crate::journal::waiting_since(),
        crate::sleep::waiting_since(),
        livae_core::update::available().map(|r| r.tag),
    )
}

fn apply_shortcuts() {
    // A test copy never takes the shortcuts from the everyday one.
    if test_mode() {
        return;
    }
    let s = config::get();
    // Anything unreadable falls back to the defaults: Opt+Space and Shift+Cmd+C.
    let launcher = hotkey(&s.launcher).unwrap_or(HotKey::new(Some(Modifiers::ALT), Code::Space));
    let clipboard = hotkey(&s.clipboard).unwrap_or(HotKey::new(Some(Modifiers::META | Modifiers::SHIFT), Code::KeyC));
    LAUNCHER_ID.store(launcher.id(), Ordering::SeqCst);
    CLIPBOARD_ID.store(clipboard.id(), Ordering::SeqCst);
    let platform = livae_core::settings::Platform::Mac;
    let commands: Vec<(HotKey, &'static livae_core::commands::Def)> = s
        .hotkeys
        .iter()
        .filter_map(|(id, text)| Some((hotkey(text)?, livae_core::commands::all(platform).find(|d| d.id.eq_ignore_ascii_case(id.trim()))?)))
        .collect();
    COMMANDS.with(|c| *c.borrow_mut() = commands.iter().map(|(hk, d)| (hk.id(), *d)).collect());
    SHORTCUTS.with(|cell| {
        if let Some(s) = cell.borrow_mut().as_mut() {
            for hk in s.active.drain(..) {
                let _ = s.manager.unregister(hk);
            }
            s.pending = [launcher, clipboard].into_iter().chain(commands.iter().map(|(hk, _)| *hk)).collect();
            s.suspended = false;
        }
    });
    claim_pending();
    schedule_housekeeping();
}

pub fn suspend_shortcuts() {
    SHORTCUTS.with(|cell| {
        if let Some(s) = cell.borrow_mut().as_mut() {
            for hk in s.active.drain(..) {
                let _ = s.manager.unregister(hk);
            }
            s.pending.clear();
            s.suspended = true;
        }
    });
}

pub fn resume_shortcuts() {
    apply_shortcuts();
}

fn claim_pending() {
    SHORTCUTS.with(|cell| {
        let mut slot = cell.borrow_mut();
        let Some(s) = slot.as_mut() else { return };
        if s.suspended {
            return;
        }
        let mut still = Vec::new();
        for hk in s.pending.drain(..) {
            if s.manager.register(hk).is_ok() {
                s.active.push(hk);
            } else {
                still.push(hk);
            }
        }
        s.pending = still;
        config::with(|settings| {
            show_shortcut(&s.search, &settings.launcher);
            show_shortcut(&s.clip, &settings.clipboard);
        });
        paint_mark(s);
    });
}

/// Redraw the menu-bar mark now (a break warning started or ended).
pub fn refresh_mark() {
    SHORTCUTS.with(|cell| {
        if let Ok(slot) = cell.try_borrow()
            && let Some(s) = slot.as_ref()
        {
            paint_mark(s);
        }
    });
}

/// Livae's logo: a window with an L of its panes lit; all six once today's journal is written. What needs you (a break due,
/// a shortcut another app holds, the journal waiting) shows as a dot in its colour in place of the top-right pane;
/// ⏸ after the mark: clipboard history paused.
fn paint_mark(s: &Shortcuts) {
    let Some(button) = s.status.button(MainThreadMarker::new().unwrap()) else { return };
    let list = needs_now(!s.pending.is_empty());
    let dot = needs::dot(&list);
    let done = crate::journal::state() == crate::journal::JournalState::Done;
    let paused = crate::clipboard::paused();
    let tip = match list.first() {
        Some(Need::ShortcutTaken) => "Livae: another app holds one of your shortcuts; retrying".to_string(),
        Some(need) => format!("Livae: {}", need.text()),
        None => "Livae".to_string(),
    };
    let bounds = button.bounds().size;
    let state = (done, dot, paused, tip, bounds.width.to_bits(), bounds.height.to_bits());
    if s.last_mark.borrow().as_ref() == Some(&state) {
        return;
    }
    button.setImage(Some(&mark_image(done, dot.is_some())));
    button.setTitle(if paused { ns_string!(" ⏸\u{fe0e}") } else { ns_string!("") });
    button.setToolTip(Some(&NSString::from_str(&state.3)));
    s.dot.setHidden(dot.is_none());
    *s.last_mark.borrow_mut() = Some(state);
    let (Some(color), Some(cell)) = (dot, button.cell()) else { return };
    // Where the mark is drawn in the button; the dot sits on the top-right pane's place, left out of the mark.
    let mark = cell.imageRectForBounds(button.bounds());
    let side = mark.size.width.min(mark.size.height);
    let d = side * f64::from(paint::DOT_SIZE);
    let x = mark.origin.x + mark.size.width * f64::from(paint::DOT_CENTER.0);
    let down = mark.size.height * f64::from(paint::DOT_CENTER.1);
    let y = if button.isFlipped() { mark.origin.y + down } else { mark.origin.y + mark.size.height - down };
    s.dot.setFrame(NSRect::new(NSPoint::new(x - d / 2.0, y - d / 2.0), NSSize::new(d, d)));
    if let Some(layer) = s.dot.layer() {
        layer.setBackgroundColor(Some(&crate::ui::rgb(color).CGColor()));
        layer.setCornerRadius(d / 2.0);
    }
}

/// The menu's first lines: each thing that needs you with its icon in its colour (a click deals with it), then a
/// hairline fading from the edge. Rebuilt each time the menu opens.
fn refresh_needs() {
    let Some(menu) = MENU.with(|m| m.borrow().clone()) else { return };
    let mtm = MainThreadMarker::new().unwrap();
    let taken = SHORTCUTS.with(|c| c.try_borrow().ok().is_some_and(|s| s.as_ref().is_some_and(|s| !s.pending.is_empty())));
    let list = needs_now(taken);
    NEEDS.with(|n| {
        let NeedLines { items, line, target } = &mut *n.borrow_mut();
        for old in items.drain(..) {
            menu.removeItem(&old);
        }
        let Some(target) = target.as_ref() else { return };
        for (i, need) in list.iter().enumerate() {
            let action = match need {
                Need::BreakDue => sel!(breakNow:),
                Need::ShortcutTaken | Need::SettingsBroken => sel!(openSettings:),
                Need::JournalWaits(_) => sel!(openJournal:),
                Need::SleepTime(_) => sel!(openSleep:),
                Need::Update(_) => sel!(updateInstall:),
            };
            let item = menu_item(mtm, &need.text(), action, "", target);
            item.setImage(Some(&crate::ui::icon_in(need.icon(), 16.0, need.color())));
            if *need == Need::ShortcutTaken {
                item.setSubtitle(Some(ns_string!("Another app uses it; choose another in Settings")));
            }
            if *need == Need::SettingsBroken {
                item.setSubtitle(Some(ns_string!("settings.toml could not be read")));
            }
            if let Need::Update(_) = need {
                // While it installs, the line only says so.
                let installing = livae_core::update::installing();
                if installing {
                    item.setTitle(&NSString::from_str(&livae_core::update::status_line()));
                    unsafe { item.setAction(None) };
                } else {
                    let sub = NSMenu::new(mtm);
                    sub.addItem(&menu_item(mtm, "Update and Restart", sel!(updateInstall:), "", target));
                    sub.addItem(&menu_item(mtm, "What\u{2019}s New", sel!(updatePage:), "", target));
                    sub.addItem(&NSMenuItem::separatorItem(mtm));
                    sub.addItem(&menu_item(mtm, "Skip This Version", sel!(updateSkip:), "", target));
                    item.setSubmenu(Some(&sub));
                }
            }
            menu.insertItem_atIndex(&item, i as isize);
            items.push(item);
        }
        if let Some(line) = line {
            line.setHidden(list.is_empty());
        }
    });
}

/// A menu line drawn by Livae: the group hairline, from the menu's edge fading right, in the menu's text colour.
fn hairline_item(mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(mtm);
    let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(160.0, 9.0)));
    view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    let line = crate::ui::hairline(mtm, &NSColor::labelColor());
    line.setFrame(NSRect::new(NSPoint::new(0.0, 4.0), NSSize::new(160.0, 1.0)));
    line.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    view.addSubview(&line);
    item.setView(Some(&view));
    item.setHidden(true);
    item
}

/// Called by `config::update` after the settings file is saved.
pub fn settings_changed(before: &Settings, after: &Settings) {
    if before.launcher != after.launcher || before.clipboard != after.clipboard || before.hotkeys != after.hotkeys {
        apply_shortcuts();
    }
    if before.expansion != after.expansion || before.snippets != after.snippets {
        crate::expand::apply();
    }
    if before.sound != after.sound {
        crate::sound::schedule();
    }
    if before.breaks != after.breaks {
        crate::breaks::settings_changed();
        if after.breaks.enabled && after.breaks.mode == livae_core::settings::BreakMode::LookAway && !test_mode() {
            livae_core::gaze::ensure_models_async(config::support_dir(), || {
                dispatch2::DispatchQueue::main().exec_async(crate::settings::refresh);
            });
        }
    }
    if before.journal != after.journal {
        crate::journal::reschedule();
    }
    if before.sleep != after.sleep {
        crate::sleep::settings_changed();
    }
    if before.night_shift != after.night_shift {
        crate::night::settings_changed(&before.night_shift, &after.night_shift);
    }
    if before.glass != after.glass {
        crate::launcher::set_glass(after.glass);
        crate::clipboard::set_glass(after.glass);
        crate::settings::set_glass(after.glass);
        crate::year::set_glass(after.glass);
        crate::equalizer::set_glass(after.glass);
    }
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeAppDelegate"]
    struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl NSMenuDelegate for AppDelegate {
        /// The time to change the menu's items: what needs you goes first.
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, _menu: &NSMenu) {
            refresh_needs();
        }

        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            refresh_menu();
        }
    }

    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            start(MainThreadMarker::new().unwrap(), self);
        }
    }

    impl AppDelegate {
        #[unsafe(method(openLauncher:))]
        fn open_launcher(&self, _s: Option<&AnyObject>) {
            crate::launcher::toggle();
        }

        #[unsafe(method(openClipboard:))]
        fn open_clipboard(&self, _s: Option<&AnyObject>) {
            crate::clipboard::toggle();
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _s: Option<&AnyObject>) {
            crate::settings::show();
        }

        #[unsafe(method(openYear:))]
        fn open_year(&self, _s: Option<&AnyObject>) {
            crate::year::show();
        }

        #[unsafe(method(openJournal:))]
        fn open_journal(&self, _s: Option<&AnyObject>) {
            crate::journal::show();
        }

        #[unsafe(method(openSleep:))]
        fn open_sleep(&self, _s: Option<&AnyObject>) {
            crate::sleep::show();
        }

        #[unsafe(method(sleepOffTonight:))]
        fn sleep_off_tonight(&self, _s: Option<&AnyObject>) {
            crate::sleep::dismiss_tonight();
        }

        #[unsafe(method(nightToggle:))]
        fn night_toggle(&self, _s: Option<&AnyObject>) {
            let target = !config::with(|s| s.night_shift.enabled);
            config::update(|s| s.night_shift.enabled = target);
            crate::settings::refresh();
        }

        #[unsafe(method(nightTonight:))]
        fn night_tonight(&self, _s: Option<&AnyObject>) {
            crate::night::toggle_tonight();
            crate::settings::refresh();
        }

        #[unsafe(method(eqToggle:))]
        fn eq_toggle(&self, _s: Option<&AnyObject>) {
            let target = !config::with(|s| s.sound.eq);
            config::update(|s| s.sound.eq = target);
            crate::settings::refresh();
        }

        /// Compare: the filters pause, the preamp, boost and limiter stay.
        #[unsafe(method(eqCompare:))]
        fn eq_compare(&self, _s: Option<&AnyObject>) {
            let target = !config::with(|s| s.sound.bypass);
            config::update(|s| s.sound.bypass = target);
        }

        #[unsafe(method(eqEdit:))]
        fn eq_edit(&self, _s: Option<&AnyObject>) {
            crate::equalizer::show();
        }

        #[unsafe(method(breakNow:))]
        fn break_now(&self, _s: Option<&AnyObject>) {
            crate::breaks::start_now();
        }

        #[unsafe(method(breakSkip:))]
        fn break_skip(&self, _s: Option<&AnyObject>) {
            crate::breaks::skip_to_next_break();
        }

        #[unsafe(method(breakPause1h:))]
        fn break_pause_1h(&self, _s: Option<&AnyObject>) {
            crate::breaks::pause_for(60);
        }

        #[unsafe(method(breakPauseMorning:))]
        fn break_pause_morning(&self, _s: Option<&AnyObject>) {
            crate::breaks::pause_until_morning();
        }

        #[unsafe(method(breakResume:))]
        fn break_resume(&self, _s: Option<&AnyObject>) {
            crate::breaks::resume();
        }

        #[unsafe(method(togglePause:))]
        fn toggle_pause(&self, sender: Option<&AnyObject>) {
            let paused = crate::clipboard::toggle_paused();
            if let Some(item) = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()) {
                item.setState(if paused { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
            }
            refresh_mark();
        }

        #[unsafe(method(updateInstall:))]
        fn update_install(&self, _s: Option<&AnyObject>) {
            crate::update::install();
        }

        #[unsafe(method(updatePage:))]
        fn update_page(&self, _s: Option<&AnyObject>) {
            crate::update::open_page();
        }

        #[unsafe(method(updateSkip:))]
        fn update_skip(&self, _s: Option<&AnyObject>) {
            crate::update::skip();
        }

        #[unsafe(method(quitLivae:))]
        fn quit_livae(&self, _s: Option<&AnyObject>) {
            NSApplication::sharedApplication(MainThreadMarker::from(self)).terminate(None);
        }
    }
);

impl AppDelegate {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

/// Bring the menu's status lines and toggles up to date (when it opens, and for `--design-dump`).
fn refresh_menu() {
    let subtitle = |item: &NSMenuItem, text: &str| item.setSubtitle((!text.is_empty()).then(|| NSString::from_str(text)).as_deref());
    BREAKS_STATUS.with(|b| {
        if let Some(item) = b.borrow().as_ref() {
            subtitle(item, &crate::breaks::status_line());
        }
    });
    JOURNAL_STATUS.with(|j| {
        if let Some(item) = j.borrow().as_ref() {
            subtitle(item, &crate::journal::status_line());
        }
    });
    SLEEP_STATUS.with(|s| {
        if let Some(item) = s.borrow().as_ref() {
            subtitle(item, &crate::sleep::status_line());
        }
    });
    NIGHT_ITEMS.with(|n| {
        if let Some([item, toggle, tonight]) = n.borrow().as_ref() {
            let on = config::with(|s| s.night_shift.enabled);
            // "Off" says nothing.
            subtitle(item, &if on { crate::night::status_line() } else { String::new() });
            toggle.setTitle(if on { ns_string!("Turn Off") } else { ns_string!("Turn On") });
            tonight.setTitle(if crate::night::off_tonight() { ns_string!("Back On Tonight") } else { ns_string!("Off for Tonight") });
            tonight.setEnabled(on);
        }
    });
    EQ_ITEMS.with(|e| {
        if let Some([item, toggle, compare]) = e.borrow().as_ref() {
            let s = config::get().sound;
            // Only when it is doing something or needs you: "Off" and "Nothing to change" say nothing.
            let st = crate::sound::status();
            let line = if matches!(st, crate::sound::Status::Off | crate::sound::Status::Flat(_)) { String::new() } else { st.text() };
            subtitle(item, &line);
            toggle.setTitle(if s.eq { ns_string!("Turn Off") } else { ns_string!("Turn On") });
            compare.setState(if s.bypass { objc2_app_kit::NSControlStateValueOn } else { objc2_app_kit::NSControlStateValueOff });
            compare.setEnabled(s.eq);
        }
    });
}

/// `--design-dump dir`: the Settings window, pane by pane, and the menu-bar menu, as lines for the design checks.
pub fn design_dump(dir: &str) {
    let _ = std::fs::create_dir_all(dir);
    crate::settings::show();
    for pane in crate::settings::panes() {
        crate::settings::show_pane(pane);
        if let Some(w) = crate::settings::window() {
            let _ = std::fs::write(format!("{dir}/settings-{pane}.tsv"), crate::inspect::window(&w));
        }
    }
    refresh_needs();
    refresh_menu();
    if let Some(m) = MENU.with(|m| m.borrow().clone()) {
        let _ = std::fs::write(format!("{dir}/menu.tsv"), crate::inspect::menu(&m));
    }
}

/// A top-level menu item: a command, or (with no action) the title of a submenu.
fn item(mtm: MainThreadMarker, title: &str, action: Option<objc2::runtime::Sel>, target: &AppDelegate) -> Retained<NSMenuItem> {
    match action {
        Some(a) => menu_item(mtm, title, a, "", target),
        None => {
            let item = NSMenuItem::new(mtm);
            item.setTitle(&NSString::from_str(title));
            item
        }
    }
}

fn menu_item(mtm: MainThreadMarker, title: &str, action: objc2::runtime::Sel, key: &str, target: &AppDelegate) -> Retained<NSMenuItem> {
    let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(action), &NSString::from_str(key)) };
    unsafe { item.setTarget(Some(target)) };
    item
}

/// The menu-bar mark (a template image, so it follows the menu bar's light or dark look), made once per state;
/// `cut` leaves the top-right pane's place empty for the dot.
fn mark_image(done: bool, cut: bool) -> Retained<NSImage> {
    thread_local! {
        static MARKS: RefCell<[Option<Retained<NSImage>>; 4]> = const { RefCell::new([None, None, None, None]) };
    }
    MARKS.with(|m| {
        m.borrow_mut()[done as usize * 2 + cut as usize]
            .get_or_insert_with(|| {
                let bytes = paint::mark(36, [0, 0, 0], 1.0, done, if cut { paint::Corner::Cut } else { paint::Corner::Pane }).png();
                let img = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&bytes)).expect("menu-bar mark");
                img.setSize(NSSize::new(18.0, 18.0));
                img.setTemplate(true);
                img
            })
            .clone()
    })
}

fn start(mtm: MainThreadMarker, delegate: &AppDelegate) {
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let status = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    // A test copy keeps its menu (for checks) but never shows a second mark in the owner's menu bar. macOS saves
    // a mark's visibility under its autosave name in the app's defaults, which test copies share with the real
    // Livae: hiding under the default name hid the real mark too. So a test copy hides under a name of its own,
    // and the real Livae always shows its mark (its menu is the only way to Settings and Quit).
    if test_mode() {
        status.setAutosaveName(Some(ns_string!("Livae test copy")));
        status.setVisible(false);
    } else {
        status.setVisible(true);
    }
    let dot = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
    dot.setWantsLayer(true);
    dot.setHidden(true);
    // It stays with the mark, which sits at the button's left whether or not ⏸ follows it.
    dot.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMaxXMargin);
    if let Some(button) = status.button(mtm) {
        button.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeft);
        button.addSubview(&dot);
    }
    // First what needs you, if anything (see `refresh_needs`), under it a hairline; then three groups, plain text, no
    // icons: what you open (most used first), what runs in the background, the app. A status sits under its item as
    // a subtitle, and only when it says something.
    let menu = NSMenu::new(mtm);
    let line = hairline_item(mtm);
    menu.addItem(&line);
    NEEDS.with(|n| {
        let mut n = n.borrow_mut();
        n.line = Some(line);
        n.target = Some(delegate.retain());
    });
    let search = item(mtm, "Search", Some(sel!(openLauncher:)), delegate);
    let clip = item(mtm, "Clipboard", Some(sel!(openClipboard:)), delegate);
    menu.addItem(&search);
    menu.addItem(&clip);
    let journal = item(mtm, "Journal…", Some(sel!(openJournal:)), delegate);
    menu.addItem(&journal);
    menu.addItem(&item(mtm, "Year View", Some(sel!(openYear:)), delegate));
    JOURNAL_STATUS.with(|j| *j.borrow_mut() = Some(journal));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    // Breaks: what is next (the subtitle), and the few things one does with it.
    let breaks_item = item(mtm, "Breaks", None, delegate);
    let breaks_menu = NSMenu::new(mtm);
    breaks_menu.addItem(&menu_item(mtm, "Take a Break Now", sel!(breakNow:), "", delegate));
    breaks_menu.addItem(&menu_item(mtm, "Skip to Next Break", sel!(breakSkip:), "", delegate));
    breaks_menu.addItem(&NSMenuItem::separatorItem(mtm));
    breaks_menu.addItem(&menu_item(mtm, "Pause for 1 Hour", sel!(breakPause1h:), "", delegate));
    breaks_menu.addItem(&menu_item(mtm, "Pause Until Tomorrow", sel!(breakPauseMorning:), "", delegate));
    breaks_menu.addItem(&menu_item(mtm, "Resume", sel!(breakResume:), "", delegate));
    breaks_item.setSubmenu(Some(&breaks_menu));
    menu.addItem(&breaks_item);
    BREAKS_STATUS.with(|b| *b.borrow_mut() = Some(breaks_item));
    // Sleep nudge: status subtitle, preview/open, or silence for tonight.
    let sleep_item = item(mtm, "Sleep Nudge", None, delegate);
    let sleep_menu = NSMenu::new(mtm);
    sleep_menu.addItem(&menu_item(mtm, "Show Nudge Now", sel!(openSleep:), "", delegate));
    sleep_menu.addItem(&menu_item(mtm, "Off for Tonight", sel!(sleepOffTonight:), "", delegate));
    sleep_item.setSubmenu(Some(&sleep_menu));
    menu.addItem(&sleep_item);
    SLEEP_STATUS.with(|s| *s.borrow_mut() = Some(sleep_item));
    // Night shift: when it starts or ends (the subtitle), on or off, or only not tonight.
    let night_item = item(mtm, "Night Shift", None, delegate);
    let night_menu = NSMenu::new(mtm);
    night_menu.setAutoenablesItems(false);
    let night_toggle = menu_item(mtm, "Turn On", sel!(nightToggle:), "", delegate);
    night_menu.addItem(&night_toggle);
    let night_tonight = menu_item(mtm, "Off for Tonight", sel!(nightTonight:), "", delegate);
    night_menu.addItem(&night_tonight);
    night_item.setSubmenu(Some(&night_menu));
    menu.addItem(&night_item);
    NIGHT_ITEMS.with(|n| *n.borrow_mut() = Some([night_item.clone(), night_toggle, night_tonight]));
    // The equaliser: what it is doing (the subtitle), on or off, compare, and its window.
    let eq_item = item(mtm, "Equaliser", None, delegate);
    let eq_menu = NSMenu::new(mtm);
    // Items enable as set below (compare only while the equaliser is on).
    eq_menu.setAutoenablesItems(false);
    let eq_toggle = menu_item(mtm, "Turn On", sel!(eqToggle:), "", delegate);
    eq_menu.addItem(&eq_toggle);
    let eq_compare = menu_item(mtm, "Filters Off (Compare)", sel!(eqCompare:), "", delegate);
    eq_menu.addItem(&eq_compare);
    eq_menu.addItem(&NSMenuItem::separatorItem(mtm));
    eq_menu.addItem(&menu_item(mtm, "Edit Equaliser…", sel!(eqEdit:), "", delegate));
    eq_item.setSubmenu(Some(&eq_menu));
    menu.addItem(&eq_item);
    EQ_ITEMS.with(|e| *e.borrow_mut() = Some([eq_item.clone(), eq_toggle, eq_compare]));
    menu.addItem(&item(mtm, "Pause Clipboard History", Some(sel!(togglePause:)), delegate));
    menu.setDelegate(Some(ProtocolObject::from_ref(delegate)));
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, "Settings…", sel!(openSettings:), ",", delegate));
    // Its own action, not terminate:, which macOS 26 decorates with an icon of its own.
    menu.addItem(&menu_item(mtm, "Quit Livae", sel!(quitLivae:), "q", delegate));
    status.setMenu(Some(&menu));
    MENU.with(|m| *m.borrow_mut() = Some(menu.clone()));

    crate::launcher::install(mtm);
    crate::clipboard::install(mtm);
    crate::breaks::install(mtm);
    crate::journal::install(mtm);
    crate::sleep::install(mtm);
    crate::night::install();
    // A test copy leaves the real devices alone unless a check asks for them.
    if !test_mode() || std::env::var_os("LIVAE_TEST_SOUND").is_some() {
        crate::sound::install();
    }
    crate::journal::on_change(refresh_mark);
    crate::sleep::on_change(refresh_mark);
    if !test_mode() {
        crate::gate::install_manifest();
    }

    // First run: open at login, as a menu-bar utility should.
    let marker = config::support_dir().join(".first-run-done");
    let first_run = !marker.exists() && !test_mode();
    if first_run {
        // Once, whether or not macOS accepts the login item (it can be turned on in Settings), so Welcome shows once.
        crate::access::set_open_at_login(true);
        let _ = std::fs::write(&marker, "");
    }

    // Global shortcuts. Events arrive on the main thread (Carbon, application event target).
    let manager = GlobalHotKeyManager::new().expect("hotkey manager");
    GlobalHotKeyEvent::set_event_handler(Some(|e: GlobalHotKeyEvent| {
        if e.state != HotKeyState::Pressed || MainThreadMarker::new().is_none() {
            return;
        }
        if e.id == LAUNCHER_ID.load(Ordering::SeqCst) {
            crate::launcher::toggle();
        } else if e.id == CLIPBOARD_ID.load(Ordering::SeqCst) {
            crate::clipboard::toggle();
        } else if let Some(def) = COMMANDS.with(|c| c.borrow().get(&e.id).copied()) {
            let front = objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication();
            crate::launcher::run_command(def, front.as_deref());
        }
    }));
    SHORTCUTS.with(|cell| {
        *cell.borrow_mut() = Some(Shortcuts { manager, active: Vec::new(), pending: Vec::new(), suspended: test_mode(), status, dot, search, clip, last_mark: RefCell::new(None) })
    });
    if test_mode() {
        // A test copy is the same bundle, so while it runs, opening Livae.app only activates it (02.11.2026): it quits
        // itself after 15 minutes and can never stand in for the everyday copy.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(15 * 60));
            std::process::exit(0)
        });
    } else {
        apply_shortcuts();
    }
    livae_core::currency::load_from(&config::support_dir(), !test_mode());
    crate::expand::apply();
    crate::update::start();
    schedule_housekeeping();

    // Close an open panel on any click in another app (not for an offscreen check copy: the owner's clicks are not for it).
    let click = RcBlock::new(|_e: NonNull<NSEvent>| {
        crate::launcher::with(|l| l.hide());
        crate::clipboard::with(|c| c.hide());
    });
    let monitor = if offscreen() { None } else { NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
        NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown,
        &click,
    ) };
    std::mem::forget(monitor); // lives as long as the app

    // Test aids: `--show`, `--clipboard`, `--settings` open a panel; `--query text` fills the launcher field.
    let args: Vec<String> = std::env::args().collect();
    if first_run || args.iter().any(|a| a == "--welcome") {
        crate::welcome::show();
    }
    if args.iter().any(|a| a == "--show") {
        crate::launcher::toggle();
    }
    if args.iter().any(|a| a == "--clipboard") {
        crate::clipboard::show();
    }
    if args.iter().any(|a| a == "--settings") {
        crate::settings::show();
    }
    if let Some(pane) = args.iter().position(|a| a == "--settings-pane").and_then(|i| args.get(i + 1)).filter(|_| test_mode()) {
        crate::settings::show_pane(pane);
    }
    if let Some(dir) = args.iter().position(|a| a == "--design-dump").and_then(|i| args.get(i + 1)).cloned().filter(|_| test_mode()) {
        let after = dispatch2::DispatchTime::NOW.time(2_000_000_000);
        let _ = dispatch2::DispatchQueue::main().after(after, move || design_dump(&dir));
    }
    if args.iter().any(|a| a == "--ask-microphone") {
        crate::sound::ask_microphone();
    }
    if args.iter().any(|a| a == "--equalizer") {
        crate::equalizer::show();
    }
    // `--sound-dump file`: the devices, the ones in use and the equaliser's state, once it has settled.
    if let Some(path) = args.iter().position(|a| a == "--sound-dump").and_then(|i| args.get(i + 1)).cloned() {
        let after = dispatch2::DispatchTime::NOW.time(4_000_000_000);
        let _ = dispatch2::DispatchQueue::main().after(after, move || {
            let _ = std::fs::write(&path, crate::sound::dump());
        });
    }
    if args.iter().any(|a| a == "--year") {
        crate::year::show_test(&args);
    }
    // `--game run|board` opens the test note too, then that game in it.
    let game = args.iter().position(|a| a == "--game").and_then(|i| args.get(i + 1)).and_then(|id| livae_core::games::view::Place::from_id(id));
    let journal = args.iter().position(|a| a == "--journal");
    if journal.is_some() || game.is_some() {
        crate::journal::show_test(journal.and_then(|i| args.get(i + 1)).filter(|a| !a.starts_with("--")).map(std::path::PathBuf::from));
    }
    if let Some(id) = game {
        crate::journal::show_game_test(id);
    }
    // `--snooze-pill [seconds]`: a test copy shows the snooze capsule counting down; a click, or the countdown
    // running out, opens the test note.
    if let Some(i) = args.iter().position(|a| a == "--snooze-pill").filter(|_| test_mode()) {
        crate::pill::show_test(args.get(i + 1).and_then(|s| s.parse().ok()));
    }
    // `--sleep-nudge [minutes_past]`: open a Sleep Nudge preview cleanly at bedtime + minutes_past.
    if let Some(i) = args.iter().position(|a| a == "--sleep-nudge") {
        crate::sleep::show_test(args.get(i + 1).and_then(|s| s.parse().ok()));
    }
    if let Some(i) = args.iter().position(|a| a == "--update-notice").filter(|_| test_mode()) {
        crate::update::show_test(args.get(i + 1).filter(|a| !a.starts_with("--")).map(String::as_str));
    }
    if test_mode() && args.iter().any(|a| a == "--update-now") {
        crate::update::test_now();
    }
    if let Some(i) = args.iter().position(|a| a == "--notice").filter(|_| test_mode()) {
        crate::breaks::show_test_notice(args.get(i + 1).is_some_and(|a| a == "long"));
    }
    // `--hud text`: an offscreen test copy shows the confirmation capsule, outside every screen.
    if let Some(text) = args.iter().position(|a| a == "--hud").and_then(|i| args.get(i + 1)).filter(|_| offscreen()) {
        crate::hud::show(text, NSPoint::new(crate::ui::OFFSCREEN, crate::ui::OFFSCREEN));
    }
    if let Some(kind) = args.iter().position(|a| a == "--break").and_then(|i| args.get(i + 1)) {
        if kind == "look-away" {
            crate::breaks::show_test_look_away();
        } else {
            crate::breaks::show_test_break(kind == "long");
        }
    }
    if let Some(q) = args.iter().position(|a| a == "--query").and_then(|i| args.get(i + 1)) {
        let q = q.clone();
        crate::launcher::with(|l| l.set_query(&q));
    }
    // `--dump file`: the launcher's rows once its search settles, for checks over SSH.
    if let Some(path) = args.iter().position(|a| a == "--dump").and_then(|i| args.get(i + 1)).cloned() {
        let after = dispatch2::DispatchTime::NOW.time(1_500_000_000);
        let _ = dispatch2::DispatchQueue::main().after(after, move || {
            let _ = std::fs::write(&path, crate::launcher::dump());
        });
    }
    // `--hide-after s`: close the launcher after s seconds, to check its exit.
    if let Some(secs) = args.iter().position(|a| a == "--hide-after").and_then(|i| args.get(i + 1)).and_then(|s| s.parse::<f64>().ok()) {
        let after = dispatch2::DispatchTime::NOW.time((secs * 1e9) as i64);
        let _ = dispatch2::DispatchQueue::main().after(after, || crate::launcher::with(|l| l.hide()));
    }
    // `--post-scroll dy`: a test copy scrolls its clipboard list 6 times by dy points, as a trackpad would.
    if let Some(dy) = args.iter().position(|a| a == "--post-scroll").and_then(|i| args.get(i + 1)).and_then(|d| d.parse::<i32>().ok()).filter(|_| test_mode()) {
        let after = dispatch2::DispatchTime::NOW.time(2_500_000_000);
        let _ = dispatch2::DispatchQueue::main().after(after, move || {
            for _ in 0..6 {
                let mut hit = None;
                crate::clipboard::with(|c| hit = c.test_scroll(dy));
                if let Some((view, event)) = hit {
                    view.scrollWheel(&event);
                }
            }
        });
    }
    // `--type-keys text`: a test copy types it after 2.5 s into the app in front (a check's own throwaway window).
    if let Some(text) = args.iter().position(|a| a == "--type-keys").and_then(|i| args.get(i + 1)).filter(|_| test_mode()).cloned() {
        let after = dispatch2::DispatchTime::NOW.time(2_500_000_000);
        let _ = dispatch2::DispatchQueue::main().after(after, move || crate::expand::type_as_person(&text));
    }
    // `--run id,id`: run launcher commands in turn, the way their hotkeys would (a test copy only logs them).
    if let Some(ids) = args.iter().position(|a| a == "--run").and_then(|i| args.get(i + 1)) {
        let pid = args.iter().position(|a| a == "--pid").and_then(|i| args.get(i + 1)).and_then(|p| p.parse().ok());
        for id in ids.split(',') {
            let Some(def) = livae_core::commands::all(livae_core::settings::Platform::Mac).find(|d| d.id == id) else { continue };
            match def.command {
                livae_core::commands::Command::Window(w) => crate::winmgr::run(w, def.id, pid),
                _ => crate::launcher::run_command(def, None),
            }
        }
    }
}

/// Adaptive housekeeping timer: 5 s only while retrying a contended shortcut or while Settings/Welcome is open
/// (so permission grants turn green promptly); 30 s with 10 s coalescing tolerance when idle (120/hr vs 720/hr).
pub(crate) fn schedule_housekeeping() {
    let busy = SHORTCUTS.with(|c| c.try_borrow().ok().is_some_and(|s| s.as_ref().is_some_and(|s| !s.pending.is_empty())))
        || crate::settings::visible()
        || crate::welcome::visible();
    let want = if busy { 5.0 } else { 30.0 };
    HOUSEKEEPING.with(|h| {
        if h.borrow().as_ref().is_some_and(|(_, cur)| (*cur - want).abs() < 0.1) {
            return;
        }
        if let Some((old, _)) = h.borrow_mut().take() {
            old.invalidate();
        }
        let block = RcBlock::new(|_t: NonNull<NSTimer>| {
            config::reload();
            crate::expand::apply();
            crate::sound::recheck();
            crate::night::check();
            claim_pending();
            crate::update::tick();
            crate::welcome::refresh();
            crate::settings::refresh();
            schedule_housekeeping();
        });
        let timer = unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(want, true, &block) };
        timer.setTolerance(if busy { 1.0 } else { 10.0 });
        *h.borrow_mut() = Some((timer, want));
    });
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    let delegate = AppDelegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.run();
}
