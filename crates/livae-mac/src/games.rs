//! Draws a game's `Scene` (`livae_core::games::view`) with AppKit, and passes the pointer on: one flipped view,
//! `Canvas`, that fills a glass panel (a game) or sits inside the evening note (the games picker). The layout comes
//! from the core, the same on the PC; here each shape, text and icon is drawn with the system's own drawing.

use std::cell::{Cell, RefCell};

use livae_core::games::view::{glow_falloff, Action, Align, Color, Item, Scene, Weight};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSAttributedStringNSStringDrawing, NSBezierPath, NSColor, NSCompositingOperation, NSEvent, NSEventType, NSFontAttributeName, NSFontWeightMedium, NSFontWeightSemibold,
    NSForegroundColorAttributeName, NSKernAttributeName, NSLineBreakMode, NSLineCapStyle, NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSResponder,
    NSTextAlignment, NSTrackingArea, NSTrackingAreaOptions, NSView,
};
use objc2_foundation::{MainThreadMarker, NSAttributedString, NSDictionary, NSNumber, NSObject, NSPoint, NSRect, NSSize, NSString};

use crate::ui;

/// What the pointer did on a canvas, in the scene's own points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Down(f32, f32),
    Move(f32, f32),
    Up(f32, f32),
    Leave,
    /// The keyboard came to the canvas or left it (the picker draws or drops its ring).
    Focus,
}

pub struct CanvasIvars {
    scene: RefCell<Scene>,
    /// Who hears about the pointer.
    on_pointer: Cell<Option<fn(Pointer)>>,
    /// A click moves the keyboard here too (a game); otherwise only Tab does (the picker), so a click on a tile
    /// never leaves a keyboard ring behind.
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
            self.send(Pointer::Down(x, y));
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

    /// Show `scene`. The view's own points are the scene's: a frame smaller than the scene (a game shrunk to fit a
    /// low screen) scales the drawing and the pointer alike.
    pub fn show(&self, scene: Scene) {
        if scene.w > 0.0 && scene.h > 0.0 {
            self.setBoundsSize(NSSize::new(scene.w as f64, scene.h as f64));
        }
        *self.ivars().scene.borrow_mut() = scene;
        self.setNeedsDisplay(true);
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

fn point(p: (f32, f32)) -> NSPoint {
    NSPoint::new(p.0 as f64, p.1 as f64)
}

/// Text in the scene's styles: Livae Sans by weight, figures of one width and the caps tracking where asked.
#[allow(clippy::too_many_arguments)]
pub fn styled(text: &str, size: f32, weight: Weight, ink: Color, align: Align, wrap: bool, line: f32, tabular: bool, caps: bool) -> Retained<NSAttributedString> {
    let w = match weight {
        Weight::Regular => 0.0,
        Weight::Medium => unsafe { NSFontWeightMedium },
        Weight::SemiBold => unsafe { NSFontWeightSemibold },
    };
    let font = if tabular { crate::font::digits(size as f64, w) } else { crate::font::sans(size as f64, w) };
    let para = NSMutableParagraphStyle::new();
    para.setAlignment(match align {
        Align::Left => NSTextAlignment::Left,
        Align::Center => NSTextAlignment::Center,
        Align::Right => NSTextAlignment::Right,
    });
    if wrap {
        para.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
        if line > 0.0 {
            para.setMinimumLineHeight(line as f64);
            para.setMaximumLineHeight(line as f64);
        }
    } else {
        para.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    }
    let ink = color(ink);
    let kern = NSNumber::new_f64(if caps { 0.05 * size as f64 } else { 0.0 });
    let keys = unsafe { [NSForegroundColorAttributeName, NSFontAttributeName, NSParagraphStyleAttributeName, NSKernAttributeName] };
    let values: [&AnyObject; 4] = [&ink, &font, &para, &kern];
    let attrs = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values);
    unsafe { NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str(text), Some(&attrs)) }
}

/// Draw `scene` into the current (flipped) graphics context, its top left at the origin.
pub fn draw(scene: &Scene) {
    for item in &scene.items {
        match item {
            Item::Fill { x, y, w, h, radius, color: c } => {
                let r = radius.min(w.min(*h) / 2.0) as f64;
                color(*c).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect(*x, *y, *w, *h), r, r).fill();
            }
            Item::Stroke { x, y, w, h, radius, width, color: c } => {
                // Inside the box: the path runs half the line's width in from the edge.
                let half = width / 2.0;
                let r = (radius.min(w.min(*h) / 2.0) - half).max(0.0) as f64;
                let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect(x + half, y + half, w - width, h - width), r, r);
                path.setLineWidth(*width as f64);
                color(*c).setStroke();
                path.stroke();
            }
            Item::Line { x1, y1, x2, y2, width, color: c } => {
                let path = NSBezierPath::bezierPath();
                path.moveToPoint(point((*x1, *y1)));
                path.lineToPoint(point((*x2, *y2)));
                path.setLineWidth(*width as f64);
                path.setLineCapStyle(NSLineCapStyle::Round);
                color(*c).setStroke();
                path.stroke();
            }
            Item::Curve { from, c1, c2, to, width, color: c } => {
                let path = NSBezierPath::bezierPath();
                path.moveToPoint(point(*from));
                path.curveToPoint_controlPoint1_controlPoint2(point(*to), point(*c1), point(*c2));
                path.setLineWidth(*width as f64);
                path.setLineCapStyle(NSLineCapStyle::Round);
                color(*c).setStroke();
                path.stroke();
            }
            Item::Triangle { a, b, c: third, color: c } => {
                let path = NSBezierPath::bezierPath();
                path.moveToPoint(point(*a));
                path.lineToPoint(point(*b));
                path.lineToPoint(point(*third));
                path.closePath();
                color(*c).setFill();
                path.fill();
            }
            Item::Text { x, y, w, h, text, size, weight, color: c, align, wrap, line, tabular, caps } => {
                let s = styled(text, *size, *weight, *c, *align, *wrap, *line, *tabular, *caps);
                if *wrap {
                    s.drawInRect(rect(*x, *y, *w, *h));
                } else {
                    // One line, centred on the box's height; a point of room on the right for rounded widths.
                    let th = s.size().height as f32;
                    s.drawInRect(rect(*x, y + ((h - th) / 2.0).round(), w + 1.0, th));
                }
            }
            Item::Icon { icon, x, y, size, color: c } => {
                let image = ui::icon_in(*icon, *size as f64, [c.r, c.g, c.b]);
                unsafe { image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(rect(*x, *y, *size, *size), NSRect::ZERO, NSCompositingOperation::SourceOver, c.a as f64, true, None) };
            }
            Item::Lane { x, y, w, h } => {
                let image = ui::lane_image(NSSize::new(*w as f64, *h as f64));
                unsafe { image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(rect(*x, *y, *w, *h), NSRect::ZERO, NSCompositingOperation::SourceOver, 1.0, true, None) };
            }
            Item::Hairline { x, y, w } => {
                let image = ui::hairline_image();
                unsafe { image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(rect(*x, *y, *w, 1.0), NSRect::ZERO, NSCompositingOperation::SourceOver, 1.0, true, None) };
            }
            Item::Glow { cx, cy, r, color: c } => {
                // The core's falloff drawn as 24 concentric rings; below 8-bit quantization steps on OLED.
                const RINGS: usize = 24;
                let rf = *r as f64;
                let (cx, cy) = (*cx as f64, *cy as f64);
                let mut prev = 0.0f64;
                for k in (1..=RINGS).rev() {
                    let u = (k - 1) as f64 / RINGS as f64;
                    let target = (c.a as f64) * glow_falloff(u as f32) as f64;
                    let delta = ((target - prev) / (1.0 - prev).max(1e-3)).clamp(0.0, 1.0);
                    prev = target;
                    if delta <= 0.0005 {
                        continue;
                    }
                    let rad = rf * (k as f64 / RINGS as f64);
                    color(Color { a: delta as f32, ..*c }).setFill();
                    NSBezierPath::bezierPathWithOvalInRect(NSRect::new(NSPoint::new(cx - rad, cy - rad), NSSize::new(2.0 * rad, 2.0 * rad))).fill();
                }
            }
            Item::Arc { cx, cy, r, start_deg, sweep_deg, width, color: c } => {
                let path = NSBezierPath::bezierPath();
                // In our flipped NSView (isFlipped = true), positive angle runs clockwise from +x, matching Scene::Arc.
                let end_deg = start_deg + sweep_deg;
                path.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
                    point((*cx, *cy)),
                    *r as f64,
                    *start_deg as f64,
                    end_deg as f64,
                    *sweep_deg < 0.0,
                );
                path.setLineWidth(*width as f64);
                path.setLineCapStyle(NSLineCapStyle::Round);
                color(*c).setStroke();
                path.stroke();
            }
        }
    }
}
