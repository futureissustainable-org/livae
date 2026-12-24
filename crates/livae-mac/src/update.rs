//! Updates on the Mac: the capsule that says a new version is out (once; then it waits in the menu), and the swap of
//! Livae.app. What is newer, the checks and the download live in the core (`livae_core::update`).
//!
//! The capsule is the break warning's: true black with one light pill, at the top of the main screen. It never takes
//! the keyboard, and stays away in Focus, full screen, during a break or a note, and while nobody is at the Mac.

use std::cell::{Cell, RefCell};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use livae_core::games::view::{Align, Color, Weight};
use livae_core::tokens;
use livae_core::update::{self, Error, Release, Setup, Source};
use objc2::rc::Retained;
use objc2::{define_class, msg_send, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSAttributedStringNSStringDrawing, NSBackingStoreType, NSBezierPath, NSColor, NSEvent, NSPanel, NSResponder, NSScreen,
    NSStatusWindowLevel, NSView, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{MainThreadMarker, NSAttributedString, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL};

use crate::{config, ui};

const H: f64 = 48.0;
const PILL_H: f64 = 32.0;
const INSET: f64 = 8.0;
/// How long the capsule stays when nobody presses it.
const HOLD: f64 = 12.0;

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Install,
    Page,
}

impl Action {
    fn title(self) -> &'static str {
        match self {
            Action::Install => "Update",
            Action::Page => "Open Page",
        }
    }
}

#[derive(Default)]
pub struct FaceIvars {
    text: RefCell<String>,
    action: Cell<Option<Action>>,
}

define_class!(
    /// The capsule's face: one line, and the pill that acts.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeUpdateNotice"]
    #[ivars = FaceIvars]
    struct Face;

    impl Face {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// The click counts though the panel is never in front.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let at = self.convertPoint_fromView(event.locationInWindow(), None);
            let pill = self.pill();
            if at.x >= pill.origin.x && at.x <= pill.origin.x + pill.size.width && at.y >= pill.origin.y && at.y <= pill.origin.y + pill.size.height {
                self.press();
            }
        }

        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_press(&self) -> bool {
            self.press();
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let b = self.bounds();
            let round = |r: NSRect| NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, r.size.height / 2.0, r.size.height / 2.0);
            NSColor::blackColor().setFill();
            round(b).fill();
            let edge = round(NSRect::new(NSPoint::new(0.5, 0.5), NSSize::new(b.size.width - 1.0, b.size.height - 1.0)));
            ui::white(0.14).setStroke();
            edge.stroke();
            let title = self.title();
            let size = title.size();
            title.drawInRect(NSRect::new(NSPoint::new(tokens::space::S6, ((H - size.height) / 2.0).round()), NSSize::new(size.width.ceil() + 1.0, size.height)));
            if let Some(label) = self.label() {
                let pill = self.pill();
                ui::rgb(ui::TEXT).setFill();
                round(pill).fill();
                let h = label.size().height;
                label.drawInRect(NSRect::new(NSPoint::new(pill.origin.x, ((H - h) / 2.0).round()), NSSize::new(pill.size.width, h)));
            }
        }
    }
);

impl Face {
    fn title(&self) -> Retained<NSAttributedString> {
        crate::games::styled(&self.ivars().text.borrow(), tokens::text::BODY.size as f32, Weight::SemiBold, Color::rgb(ui::TEXT), Align::Left, false, 0.0, false, false)
    }

    fn label(&self) -> Option<Retained<NSAttributedString>> {
        let action = self.ivars().action.get()?;
        Some(crate::games::styled(action.title(), tokens::text::LABEL.size as f32, Weight::SemiBold, Color::rgb([0, 0, 0]), Align::Center, false, 0.0, false, false))
    }

    /// The pill, at the right end; empty when there is nothing to press.
    fn pill(&self) -> NSRect {
        let w = self.label().map_or(0.0, |l| l.size().width.ceil() + 2.0 * tokens::space::S4);
        NSRect::new(NSPoint::new(self.bounds().size.width - INSET - w, (H - PILL_H) / 2.0), NSSize::new(w, if w > 0.0 { PILL_H } else { 0.0 }))
    }

    /// The capsule's width for what it says.
    fn width(&self) -> f64 {
        let end = self.label().map_or(tokens::space::S6, |l| tokens::space::S4 + l.size().width.ceil() + 2.0 * tokens::space::S4 + INSET);
        tokens::space::S6 + self.title().size().width.ceil() + end
    }

    fn press(&self) {
        let Some(action) = self.ivars().action.get() else { return };
        // After this click's own event is done.
        dispatch2::DispatchQueue::main().exec_async(move || match action {
            Action::Install => install(),
            Action::Page => {
                hide();
                open_page();
            }
        });
    }
}

struct Notice {
    panel: Retained<NSPanel>,
    face: Retained<Face>,
    /// Bumped by every show, so only the last one's end hides the capsule.
    ticket: u64,
}

thread_local! {
    static NOTICE: RefCell<Option<Notice>> = const { RefCell::new(None) };
    /// The update was asked for here: a failure is said on screen, once.
    static ASKED: Cell<bool> = const { Cell::new(false) };
}

fn build(mtm: MainThreadMarker) -> Notice {
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(320.0, H));
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(true);
    panel.setHidesOnDeactivate(false);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setLevel(NSStatusWindowLevel);
    panel.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::Stationary | NSWindowCollectionBehavior::IgnoresCycle);
    unsafe { panel.setReleasedWhenClosed(false) };
    let this = Face::alloc(mtm).set_ivars(FaceIvars::default());
    let face: Retained<Face> = unsafe { msg_send![super(this), initWithFrame: frame] };
    face.setAccessibilityElement(true);
    face.setAccessibilityRole(Some(unsafe { objc2_app_kit::NSAccessibilityButtonRole }));
    panel.setContentView(Some(&face));
    Notice { panel, face, ticket: 0 }
}

/// Show the capsule for `hold` seconds (None: until something else is shown or it is hidden).
fn show(text: &str, action: Option<Action>, hold: Option<f64>) {
    let mtm = MainThreadMarker::new().unwrap();
    let ticket = NOTICE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let n = slot.get_or_insert_with(|| build(mtm));
        *n.face.ivars().text.borrow_mut() = text.to_string();
        n.face.ivars().action.set(action);
        let said = action.map_or(text.to_string(), |a| format!("{text}. {}", a.title()));
        n.face.setAccessibilityLabel(Some(&NSString::from_str(&said)));
        let w = n.face.width();
        let origin = if crate::app::offscreen() {
            NSPoint::new(ui::OFFSCREEN, ui::OFFSCREEN)
        } else {
            let f = NSScreen::screens(mtm).iter().next().map(|s| s.visibleFrame()).unwrap_or(NSRect::ZERO);
            NSPoint::new((f.origin.x + (f.size.width - w) / 2.0).round(), f.origin.y + f.size.height - tokens::space::S4 - H)
        };
        let shown = crate::motion::shown(&n.panel);
        n.panel.setFrame_display(NSRect::new(origin, NSSize::new(w, H)), true);
        n.face.setNeedsDisplay(true);
        if !shown {
            n.panel.orderFrontRegardless();
            crate::motion::show(&n.panel, crate::motion::Kind::Bloom);
        }
        n.ticket += 1;
        n.ticket
    });
    // An offscreen test copy keeps it up, so a check can capture it.
    let Some(hold) = hold.filter(|_| !crate::app::offscreen()) else { return };
    let after = dispatch2::DispatchTime::NOW.time((hold * 1e9) as i64);
    let _ = dispatch2::DispatchQueue::main().after(after, move || {
        if NOTICE.with(|c| c.borrow().as_ref().is_some_and(|n| n.ticket == ticket)) {
            hide();
        }
    });
}

fn hide() {
    NOTICE.with(|c| {
        if let Some(n) = c.borrow_mut().as_mut() {
            n.ticket += 1;
            if crate::motion::shown(&n.panel) {
                crate::motion::hide(&n.panel, crate::motion::Kind::Bloom);
            }
        }
    });
}

/// The Livae.app this runs from; None for a bare binary.
fn installed() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let app = exe.parent()?.parent()?.parent()?;
    app.extension().is_some_and(|e| e == "app").then(|| app.to_path_buf())
}

/// Where this Mac has the "Livae Local Signing" certificate (scripts/build-mac.sh), sign the new copy with it, so
/// macOS keeps the Accessibility permission. Without it the release's own signature stays.
fn sign(app: &Path) -> Result<(), Error> {
    let keychain = config::home().join("Library/Keychains/livae-signing.keychain-db");
    let Ok(pass) = std::fs::read_to_string(config::home().join(".config/livae/keychain-pass")) else { return Ok(()) };
    if !keychain.exists() {
        return Ok(());
    }
    let run = |program: &str, args: &[&str], path: &Path| {
        Command::new(program).args(args).arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    };
    let signed = run("/usr/bin/security", &["unlock-keychain", "-p", pass.trim_end()], &keychain) && run("/usr/bin/codesign", &["--force", "--sign", "Livae Local Signing"], app);
    if signed { Ok(()) } else { Err(Error::Sign) }
}

/// Start the updater. A test copy looks only where `LIVAE_UPDATE_URL` points, and replaces only itself.
pub fn start() {
    let source = match std::env::var("LIVAE_UPDATE_URL").ok().filter(|_| crate::app::test_mode()) {
        Some(url) => Source::test(&url),
        None if crate::app::test_mode() => return,
        None => Source::github(),
    };
    let changed = || dispatch2::DispatchQueue::main().exec_async(refresh);
    if let Some(tag) = update::start(Setup { dir: config::support_dir(), installed: installed(), source, sign, changed }) {
        show(&format!("Livae is now {tag}"), None, Some(5.0));
    }
}

/// Every few seconds: look when it is time, show what was found, put in place what is ready.
pub fn tick() {
    update::tick(config::get().updates);
    settle();
}

fn refresh() {
    settle();
    crate::settings::refresh();
    crate::app::refresh_mark();
}

/// Something of Livae's is open that a restart would close.
fn busy() -> bool {
    let mut open = crate::journal::showing() || crate::breaks::on_screen() || crate::sleep::showing();
    crate::launcher::with(|l| open |= crate::motion::shown(&l.panel));
    crate::clipboard::with(|c| open |= crate::motion::shown(&c.panel));
    open
}

fn settle() {
    let mtm = MainThreadMarker::new().unwrap();
    if !busy()
        && let Some(app) = update::apply()
    {
        return restart(mtm, &app);
    }
    if let Some(e) = update::failure().filter(|_| ASKED.with(|a| a.take())) {
        show(&format!("Livae was not updated: {e}"), Some(Action::Page), Some(HOLD));
        return;
    }
    // Once, and only when it will be seen.
    if busy() || crate::breaks::due() || crate::breaks::quiet(mtm) || (!crate::app::test_mode() && crate::breaks::idle_seconds() > 60.0) {
        return;
    }
    if let Some(r) = update::announce() {
        show(&format!("Livae {} is out", r.tag), Some(Action::Install), Some(HOLD));
    }
}

/// "Update": get it, put it in place and restart. Where Livae does not run from its app, its page opens instead.
pub fn install() {
    let Some(r) = update::available() else { return };
    if installed().is_none() {
        hide();
        return open_page();
    }
    ASKED.with(|a| a.set(true));
    show(&format!("Installing {}\u{2026}", r.tag), None, None);
    update::install();
}

pub fn skip() {
    hide();
    update::skip();
}

/// The new version's page on GitHub: what changed, and the download.
pub fn open_page() {
    let page = update::available().map(|r: Release| r.page);
    if let Some(url) = page.and_then(|p| NSURL::URLWithString(&NSString::from_str(&p))) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

/// Quit, and open the new copy once this one is gone.
fn restart(mtm: MainThreadMarker, app: &Path) {
    let wait = "while kill -0 \"$1\" 2>/dev/null; do sleep 0.1; done; shift; exec /usr/bin/open -n -g \"$@\"";
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", wait, "livae-update"]).arg(std::process::id().to_string()).arg(app);
    // A test copy comes back as a test copy, without asking for the update again.
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--update-now").collect();
    if crate::app::test_mode() {
        cmd.arg("--args").args(args);
    }
    let _ = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn();
    NSApplication::sharedApplication(mtm).terminate(None);
}

/// `--update-notice [text]`: a test copy shows the capsule.
pub fn show_test(text: Option<&str>) {
    show(text.unwrap_or("Livae 0.2.0 (49) is out"), Some(Action::Install), Some(HOLD));
}

/// `--update-now`: a test copy looks at `LIVAE_UPDATE_URL`, and installs what it finds.
pub fn test_now() {
    update::check_now();
    for s in 1..10 {
        let _ = dispatch2::DispatchQueue::main().after(dispatch2::DispatchTime::NOW.time(s * 1_000_000_000), || {
            if !ASKED.with(|a| a.get()) {
                install();
            }
        });
    }
}
