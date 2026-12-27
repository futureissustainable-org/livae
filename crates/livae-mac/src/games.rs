//! Draws the evening's `Scene` (`livae_core::games::view`) with AppKit, and passes the pointer on: one flipped view,
//! `Canvas`, on the evening's black panel (`crate::pane`, which puts the window's light under it). The layout comes from
//! the core, the same on the PC; here each shape, text and icon is drawn with the system's own drawing.

use std::cell::{Cell, RefCell};

use livae_core::games::view::{metrics, Action, Align, Color, Item, Scene, Style, Weight, CORNER};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSAttributedStringNSStringDrawing, NSBezierPath, NSColor, NSColorSpace, NSCompositingOperation, NSEvent, NSEventModifierFlags, NSEventType, NSFontAttributeName, NSFontWeightBold,
    NSFontWeightMedium, NSFontWeightSemibold, NSForegroundColorAttributeName, NSGradient, NSGradientDrawingOptions, NSGraphicsContext, NSKernAttributeName, NSLineBreakMode,
    NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSRectClip, NSRectFillUsingOperation, NSResponder, NSTextAlignment, NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindingRule,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSAttributedString, NSDictionary, NSNumber, NSObject, NSPoint, NSRect, NSSize, NSString};

use crate::ui;

/// What the pointer did on a canvas, in the scene's own points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Down(f32, f32),
    Move(f32, f32),
    Up(f32, f32),
    Leave,
    /// The other button, or Control and a click.
    Menu(f32, f32),
    /// The keyboard came to the canvas or left it (the face draws or drops its ring).
    Focus,
}

pub struct CanvasIvars {
    scene: RefCell<Scene>,
    /// Who hears about the pointer.
    on_pointer: Cell<Option<fn(Pointer)>>,
    /// A click moves the keyboard here too (a game); otherwise only Tab does (the journal's face), so a click on it
    /// never takes the keyboard from the thought.
    focus_on_click: Cell<bool>,
    focused: Cell<bool>,
}

define_class!(
    /// A scene from the core, drawn top down.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeGameCanvas"]
    #[ivars = CanvasIvars]
    pub struct Canvas;

    impl Canvas {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            self.ivars().focus_on_click.get() || !clicking(self.mtm())
        }

        /// A click acts at once, also when the panel was not in front.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _e: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            let ok: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            self.ivars().focused.set(ok);
            self.send(Pointer::Focus);
            ok
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            let ok: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if ok {
                self.ivars().focused.set(false);
                self.send(Pointer::Focus);
            }
            ok
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            draw(&self.ivars().scene.borrow());
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            let menu = event.modifierFlags().contains(NSEventModifierFlags::Control);
            self.send(if menu { Pointer::Menu(x, y) } else { Pointer::Down(x, y) });
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            self.send(Pointer::Move(x, y));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            self.send(Pointer::Up(x, y));
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            self.send(Pointer::Menu(x, y));
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let (x, y) = self.point(event);
            self.send(Pointer::Move(x, y));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.send(Pointer::Leave);
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            for area in self.trackingAreas().iter() {
                self.removeTrackingArea(&area);
            }
            let options = NSTrackingAreaOptions::MouseMoved | NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveAlways | NSTrackingAreaOptions::InVisibleRect;
            let area = unsafe { NSTrackingArea::initWithRect_options_owner_userInfo(NSTrackingArea::alloc(), NSRect::ZERO, options, Some(self), None) };
            self.addTrackingArea(&area);
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
        }
    }
);

impl Canvas {
    pub fn new(mtm: MainThreadMarker, on_pointer: fn(Pointer), focus_on_click: bool) -> Retained<Self> {
        let ivars = CanvasIvars { scene: RefCell::new(Scene::default()), on_pointer: Cell::new(Some(on_pointer)), focus_on_click: Cell::new(focus_on_click), focused: Cell::new(false) };
        let this = Self::alloc(mtm).set_ivars(ivars);
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] }
    }

    /// Show `scene`; the same one again draws nothing. The view's own points are the scene's: a frame smaller than the
    /// scene (a panel shrunk to fit a low screen) scales the drawing and the pointer alike.
    pub fn show(&self, scene: Scene) {
        if *self.ivars().scene.borrow() == scene {
            return;
        }
        if scene.w > 0.0 && scene.h > 0.0 {
            self.setBoundsSize(NSSize::new(scene.w as f64, scene.h as f64));
        }
        *self.ivars().scene.borrow_mut() = scene;
        self.setNeedsDisplay(true);
    }

    pub fn take_clicks(&self, on: bool) {
        self.ivars().focus_on_click.set(on);
    }

    /// The keyboard is on this canvas.
    pub fn focused(&self) -> bool {
        self.ivars().focused.get()
    }

    /// Hit-test `(x, y)` directly against the currently displayed scene without rebuilding layout.
    pub fn action_at(&self, x: f32, y: f32) -> Option<Action> {
        self.ivars().scene.borrow().action_at(x, y)
    }

    fn point(&self, event: &NSEvent) -> (f32, f32) {
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        (p.x as f32, p.y as f32)
    }

    fn send(&self, pointer: Pointer) {
        if let Some(f) = self.ivars().on_pointer.get() {
            f(pointer);
        }
    }
}

/// The event being handled is a mouse press or release.
fn clicking(mtm: MainThreadMarker) -> bool {
    let mouse = [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp, NSEventType::LeftMouseDragged, NSEventType::RightMouseDown, NSEventType::RightMouseUp];
    NSApplication::sharedApplication(mtm).currentEvent().is_some_and(|e| mouse.contains(&e.r#type()))
}

fn color(c: Color) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c.r as f64 / 255.0, c.g as f64 / 255.0, c.b as f64 / 255.0, c.a as f64)
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> NSRect {
    NSRect::new(NSPoint::new(x as f64, y as f64), NSSize::new(w as f64, h as f64))
}

/// One line of text in the scene's styles: Livae Sans by weight, figures of one width where asked, `track` ems between
/// letters.
pub fn styled(text: &str, size: f32, weight: Weight, ink: Color, align: Align, tabular: bool, track: f32) -> Retained<NSAttributedString> {
    let w = match weight {
        Weight::Regular => 0.0,
        Weight::Medium => unsafe { NSFontWeightMedium },
        Weight::SemiBold => unsafe { NSFontWeightSemibold },
        Weight::Bold => unsafe { NSFontWeightBold },
    };
    let font = if tabular { crate::font::digits(size as f64, w) } else { crate::font::sans(size as f64, w) };
    let para = NSMutableParagraphStyle::new();
    para.setAlignment(match align {
        Align::Left => NSTextAlignment::Left,
        Align::Center => NSTextAlignment::Center,
        Align::Right => NSTextAlignment::Right,
    });
    para.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    let ink = color(ink);
    let kern = NSNumber::new_f64((track * size) as f64);
    let keys = unsafe { [NSForegroundColorAttributeName, NSFontAttributeName, NSParagraphStyleAttributeName, NSKernAttributeName] };
    let values: [&AnyObject; 4] = [&ink, &font, &para, &kern];
    let attrs = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values);
    unsafe { NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str(text), Some(&attrs)) }
}

/// Draw `scene` into the current (flipped) graphics context, its top left at the origin.
pub fn draw(scene: &Scene) {
    items(&scene.items, scene);
}

fn rounded(r: NSRect, radius: f64) -> Retained<NSBezierPath> {
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, radius, radius)
}

/// What `draw` clips and sets is undone after it.
fn kept(draw: impl FnOnce()) {
    NSGraphicsContext::saveGraphicsState_class();
    draw();
    NSGraphicsContext::restoreGraphicsState_class();
}

/// The panel's edge: a hairline inside it, brightest at the top left where the light comes in.
fn edge(w: f32, h: f32) {
    let corner = CORNER as f64;
    let ring = rounded(rect(0.0, 0.0, w, h), corner);
    ring.appendBezierPath(&rounded(rect(1.0, 1.0, w - 2.0, h - 2.0), corner - 1.0));
    ring.setWindingRule(NSWindingRule::EvenOdd);
    let colors = [0.62, 0.10, 0.05, 0.30].map(|a| NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, a));
    let stops = [0.0, 0.26, 0.58, 1.0];
    let gradient = unsafe { NSGradient::initWithColors_atLocations_colorSpace(NSGradient::alloc(), &NSArray::from_retained_slice(&colors), stops.as_ptr(), &NSColorSpace::sRGBColorSpace()) };
    // From corner to corner, with the other two corners exactly half way.
    let k = 2.0 * w * h / (w * w + h * h);
    let to = NSPoint::new((k * h) as f64, (k * w) as f64);
    kept(|| {
        ring.addClip();
        if let Some(g) = gradient {
            g.drawFromPoint_toPoint_options(NSPoint::new(0.0, 0.0), to, NSGradientDrawingOptions::DrawsBeforeStartingLocation | NSGradientDrawingOptions::DrawsAfterEndingLocation);
        }
    });
}

fn items(list: &[Item], scene: &Scene) {
    for item in list {
        match item {
            // The light lies under the canvas (`crate::pane`).
            Item::Window => {}
            Item::Edge => edge(scene.w, scene.h),
            Item::Fill { x, y, w, h, radius, color: c } => {
                color(*c).setFill();
                if *radius <= 0.0 {
                    NSRectFillUsingOperation(rect(*x, *y, *w, *h), NSCompositingOperation::SourceOver);
                } else {
                    rounded(rect(*x, *y, *w, *h), radius.min(w.min(*h) / 2.0) as f64).fill();
                }
            }
            Item::Stroke { x, y, w, h, radius, width, color: c } => {
                // Inside the box: the path runs half the line's width in from the edge.
                let half = width / 2.0;
                let path = rounded(rect(x + half, y + half, w - width, h - width), (radius.min(w.min(*h) / 2.0) - half).max(0.0) as f64);
                path.setLineWidth(*width as f64);
                color(*c).setStroke();
                path.stroke();
            }
            Item::Text { x, y, w, h, text, size, weight, color: c, align, wrap, line, tabular, track } => {
                let style = Style { size: *size, weight: *weight, line: *line, tabular: *tabular, track: *track };
                // A little room on the right for widths that round up.
                let (rows, h, spare) = if *wrap { (metrics::broken(text, *w, style), *line, 12.0) } else { (vec![text.as_str()], *h, 1.0) };
                for (i, row) in rows.into_iter().enumerate() {
                    let s = styled(row, *size, *weight, *c, *align, *tabular, *track);
                    // Centred on its line's height.
                    let th = s.size().height as f32;
                    s.drawInRect(rect(*x, y + i as f32 * h + (h - th) / 2.0, w + spare, th));
                }
            }
            Item::Icon { icon, x, y, size, color: c } => {
                let image = ui::icon_in(*icon, *size as f64, [c.r, c.g, c.b]);
                unsafe { image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(rect(*x, *y, *size, *size), NSRect::ZERO, NSCompositingOperation::SourceOver, c.a as f64, true, None) };
            }
            Item::Clip { x, y, w, h, items: inside } => kept(|| {
                NSRectClip(rect(*x, *y, *w, *h));
                items(inside, scene);
            }),
        }
    }
}
