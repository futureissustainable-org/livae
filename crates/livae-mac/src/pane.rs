//! What the evening's two panels (the journal with its games, and the sleep nudge) share on the Mac: a pure black panel
//! with round corners, the window's light on its head (`livae_light`, drawn on a thread of its own and shown as a
//! layer), the scene over it, the dimmed, blurred screen behind it, and the clock that moves them.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use livae_core::games::view::{Clock, Scene, Sky, CORNER, W};
use livae_light::{Pane, Window};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSEvent, NSFloatingWindowLevel, NSPanel,
    NSScreen, NSView, NSViewLayerContentsRedrawPolicy, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::CFData;
use objc2_core_graphics::{kCGColorSpaceSRGB, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo};
use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize, NSTimer};
use objc2_quartz_core::CADisplayLink;

use crate::games::{Canvas, Pointer};
use crate::ui;

/// Black over the blurred screen: the panel and its light are what is there.
const WASH: f64 = 0.86;
/// Air the panel keeps to the screen's edges.
const MARGIN: f64 = 8.0;

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

/// The screen with the mouse: whole frame for the blur, visible frame for the panel.
pub fn screen_frames(mtm: MainThreadMarker) -> (NSRect, NSRect) {
    let p = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    let screen = screens.iter().find(|s| {
        let f = s.frame();
        p.x >= f.origin.x && p.x <= f.origin.x + f.size.width && p.y >= f.origin.y && p.y <= f.origin.y + f.size.height
    });
    let fallback = rect(0.0, 0.0, W as f64, 900.0);
    let (frame, visible) = screen.or_else(|| NSScreen::mainScreen(mtm)).map(|s| (s.frame(), s.visibleFrame())).unwrap_or((fallback, fallback));
    if crate::app::offscreen() {
        let away = NSRect::new(NSPoint::new(ui::OFFSCREEN, ui::OFFSCREEN), frame.size);
        (away, away)
    } else {
        (frame, visible)
    }
}

/// A clear, dark window over the others on every space.
pub fn panel_like(window: &NSWindow) {
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(false);
    window.setLevel(NSFloatingWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::Stationary,
    );
    unsafe { window.setReleasedWhenClosed(false) };
    window.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
}

/// The full-screen blur behind a panel; clicks pass through it.
pub fn veil(mtm: MainThreadMarker) -> Retained<NSPanel> {
    let start = rect(0.0, 0.0, 100.0, 100.0);
    let veil = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        start,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel_like(&veil);
    veil.setIgnoresMouseEvents(true);
    veil.setHidesOnDeactivate(false);
    let blur = objc2_app_kit::NSVisualEffectView::new(mtm);
    blur.setMaterial(NSVisualEffectMaterial::HUDWindow);
    blur.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    blur.setState(NSVisualEffectState::Active);
    let wash = NSView::initWithFrame(NSView::alloc(mtm), start);
    wash.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    wash.setWantsLayer(true);
    if let Some(l) = wash.layer() {
        l.setBackgroundColor(Some(&NSColor::colorWithWhite_alpha(0.0, WASH).CGColor()));
    }
    veil.setContentView(Some(&blur));
    wash.setFrame(blur.bounds());
    blur.addSubview(&wash);
    veil
}

/// The screen's own pace, or sixty a second for an offscreen test copy, which no screen shows.
enum Pace {
    Screen(Retained<CADisplayLink>),
    Timer(Retained<NSTimer>),
}

struct BeatIvars {
    on: fn(),
    pace: RefCell<Option<Pace>>,
}

define_class!(
    /// A panel's clock: once for every frame the screen shows, only while something moves.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaePaneBeat"]
    #[ivars = BeatIvars]
    struct Beat;

    unsafe impl NSObjectProtocol for Beat {}

    impl Beat {
        #[unsafe(method(beat:))]
        fn beat(&self, _link: Option<&AnyObject>) {
            (self.ivars().on)();
        }
    }
);

/// The window's light on one panel, from the panel's opening until it is gone.
struct Light {
    window: Window,
    /// The picture on the layer.
    shown: u64,
}

/// The black panel: its light, and the canvas over it.
pub struct Stage {
    /// The window's content view.
    pub root: Retained<NSView>,
    body: Retained<NSView>,
    lit: Retained<NSView>,
    pub canvas: Retained<Canvas>,
    light: RefCell<Option<Light>>,
    beat: Retained<Beat>,
    last: Cell<Instant>,
    w: f64,
    /// Points of the screen to one of the panel's: 1, or less where the screen is too low for it.
    zoom: Cell<f64>,
}

impl Stage {
    /// A panel `w` points wide. `on_beat` is called for every frame while something moves (`start`).
    pub fn new(mtm: MainThreadMarker, w: f32, on_pointer: fn(Pointer), take_clicks: bool, on_beat: fn()) -> Self {
        let plain = || NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, w as f64, 400.0));
        let (root, body, lit) = (plain(), plain(), plain());
        root.setWantsLayer(true);
        body.setWantsLayer(true);
        lit.setWantsLayer(true);
        // Its layer shows the light's pictures: AppKit draws nothing into it.
        lit.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::Never);
        if let Some(l) = body.layer() {
            l.setBackgroundColor(Some(&NSColor::blackColor().CGColor()));
            l.setMasksToBounds(true);
        }
        root.addSubview(&body);
        body.addSubview(&lit);
        let canvas = Canvas::new(mtm, on_pointer, take_clicks);
        body.addSubview(&canvas);
        let this = Beat::alloc(mtm).set_ivars(BeatIvars { on: on_beat, pace: RefCell::new(None) });
        let beat = unsafe { msg_send![super(this), init] };
        Self { root, body, lit, canvas, light: RefCell::new(None), beat, last: Cell::new(Instant::now()), w: w as f64, zoom: Cell::new(1.0) }
    }

    /// The panel `window` opens on `visible`: `h` points high now and `tall` at most, centred as it opens but never so
    /// low that it could grow past the screen's edge.
    pub fn place(&self, window: &NSWindow, visible: NSRect, h: f32, tall: f32) {
        let zoom = ((visible.size.height - 2.0 * MARGIN) / tall as f64).clamp(0.5, 1.0);
        self.zoom.set(zoom);
        let (w, h, tall) = ((self.w * zoom).round(), (h as f64 * zoom).round(), tall as f64 * zoom);
        let top = visible.origin.y + visible.size.height;
        let below = ((visible.size.height - h) / 2.0).min(visible.size.height - tall - MARGIN).max(0.0);
        let x = visible.origin.x + ((visible.size.width - w) / 2.0).round();
        window.setFrame_display(rect(x, (top - below).round() - h, w, h), false);
        self.fit(h);
    }

    /// The views fill a panel `h` screen points high.
    fn fit(&self, h: f64) {
        let zoom = self.zoom.get();
        let w = (self.w * zoom).round();
        self.root.setFrame(rect(0.0, 0.0, w, h));
        self.body.setFrame(rect(0.0, 0.0, w, h));
        if let Some(l) = self.body.layer() {
            l.setCornerRadius(CORNER as f64 * zoom);
        }
        self.canvas.setFrame(rect(0.0, 0.0, w, h));
        let reach = self.lit.frame().size.height;
        self.lit.setFrame(rect(0.0, h - reach, w, reach));
    }

    /// Show `scene`, the panel as high as it: `window` keeps its top edge.
    pub fn show(&self, window: &NSWindow, mut scene: Scene) {
        let h = (scene.h as f64 * self.zoom.get()).round();
        // Whole points of the screen, also while the height glides: the letters keep still.
        scene.h = (h / self.zoom.get()) as f32;
        let f = window.frame();
        if (f.size.height - h).abs() > 0.5 {
            window.setFrame_display(rect(f.origin.x, f.origin.y + f.size.height - h, f.size.width, h), false);
            self.fit(h);
        }
        self.canvas.show(scene);
    }

    /// The light of `clock` comes in on the panel; `wake` is called on another thread for each new picture. With
    /// Reduce Motion it is simply there.
    pub fn light_up(&self, pane: Pane, scale: f64, clock: Clock, sky: Sky, wake: impl Fn() + Send + 'static) {
        let mut window = Window::new(pane, self.w as f32, (scale * self.zoom.get()) as f32, clock, sky, wake);
        if !crate::motion::reduce() {
            window.enter();
        }
        if let Some(l) = self.lit.layer() {
            unsafe { l.setContents(None) };
        }
        *self.light.borrow_mut() = Some(Light { window, shown: 0 });
    }

    /// The light goes out for good, once its panel is gone.
    pub fn light_off(&self) {
        *self.light.borrow_mut() = None;
    }

    /// Where the light should go from here. True when that is somewhere new.
    pub fn aim(&self, sky: Sky) -> bool {
        self.light.borrow_mut().as_mut().is_some_and(|l| l.window.aim(sky, crate::motion::reduce()))
    }

    /// The light's newest picture goes on the panel.
    pub fn picture(&self) {
        let mut light = self.light.borrow_mut();
        let Some(l) = light.as_mut() else { return };
        let Some((frame, h)) = l.window.frame() else {
            // The graphics card is gone: the head is black, not the last picture.
            if std::mem::take(&mut l.shown) != 0
                && let Some(layer) = self.lit.layer()
            {
                unsafe { layer.setContents(None) };
            }
            return;
        };
        if frame.serial == l.shown {
            return;
        }
        l.shown = frame.serial;
        let reach = h as f64 * self.zoom.get();
        let at = self.lit.frame();
        if (at.size.height - reach).abs() > 0.01 {
            let top = self.body.frame().size.height;
            self.lit.setFrame(rect(0.0, top - reach, self.body.frame().size.width, reach));
        }
        if let (Some(layer), Some(image)) = (self.lit.layer(), image(frame.w as usize, frame.h as usize, &frame.bgra)) {
            let image: &AnyObject = image.as_ref();
            unsafe { layer.setContents(Some(image)) };
        }
    }

    /// Something starts to move.
    pub fn start(&self) {
        let mut pace = self.beat.ivars().pace.borrow_mut();
        if pace.is_some() {
            return;
        }
        self.last.set(Instant::now());
        let (target, tick): (&AnyObject, _) = (&self.beat, sel!(beat:));
        *pace = Some(if crate::app::offscreen() {
            Pace::Timer(unsafe { NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(1.0 / 60.0, target, tick, None, true) })
        } else {
            let link = unsafe { self.root.displayLinkWithTarget_selector(target, tick) };
            unsafe { link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };
            Pace::Screen(link)
        });
    }

    pub fn stop(&self) {
        match self.beat.ivars().pace.borrow_mut().take() {
            Some(Pace::Screen(link)) => link.invalidate(),
            Some(Pace::Timer(timer)) => timer.invalidate(),
            None => {}
        }
    }

    /// The light's step, `ms` after the last one: that many milliseconds, and whether the light still moves.
    pub fn step(&self) -> (u32, bool) {
        let ms = self.last.get().elapsed().as_millis() as u64;
        self.last.set(self.last.get() + std::time::Duration::from_millis(ms));
        let ms = ms.min(100) as u32;
        (ms, self.light.borrow_mut().as_mut().is_some_and(|l| l.window.tick(ms)))
    }
}

/// An opaque BGRA picture as Core Graphics' own.
fn image(w: usize, h: usize, bgra: &[u8]) -> Option<objc2_core_foundation::CFRetained<CGImage>> {
    let data = CFData::from_bytes(bgra);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let info = CGBitmapInfo(CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::NoneSkipFirst.0);
    unsafe { CGImage::new(w, h, 8, 32, w * 4, Some(&space), info, Some(&provider), std::ptr::null(), false, CGColorRenderingIntent::RenderingIntentDefault) }
}
