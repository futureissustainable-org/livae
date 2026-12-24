//! Small AppKit helpers shared by the launcher, the clipboard and Settings.

use std::cell::RefCell;
use std::collections::HashMap;

use livae_core::icons::{self, Icon};
use livae_core::paint::{self, Image};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, MainThreadOnly};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSApplication, NSBackingStoreType, NSBitmapImageRep, NSBox, NSBoxType, NSColor,
    NSColorSpace, NSDeviceRGBColorSpace, NSFocusRingType, NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSImage, NSImageResizingMode,
    NSImageScaling, NSImageView, NSLineBreakMode, NSResponder, NSScreen, NSTextField, NSTextView, NSTitlePosition, NSWindow, NSWindowStyleMask,
    NSWindowTitleVisibility,
};
use objc2_foundation::{ns_string, MainThreadMarker, NSAttributedString, NSDictionary, NSEdgeInsets, NSObject, NSPoint, NSRect, NSSize, NSString};

use crate::panel::Controller;
use livae_core::tokens;

pub const TEXT: [u8; 3] = tokens::color::dark::TEXT;
pub const SECONDARY: [u8; 3] = tokens::color::dark::TEXT_SECONDARY;
pub const TERTIARY: [u8; 3] = tokens::color::dark::TEXT_TERTIARY;

pub fn rgb(c: [u8; 3]) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c[0] as f64 / 255.0, c[1] as f64 / 255.0, c[2] as f64 / 255.0, 1.0)
}

pub fn white(alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithWhite_alpha(1.0, alpha)
}

pub fn label(mtm: MainThreadMarker, size: f64, color: [u8; 3]) -> Retained<NSTextField> {
    let t = NSTextField::labelWithString(ns_string!(""), mtm);
    t.setFont(Some(&crate::font::regular(size)));
    t.setTextColor(Some(&rgb(color)));
    t.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    t
}

/// Copy a core premultiplied RGBA `Image` directly into an AppKit-owned sRGB `NSBitmapImageRep` (no PNG round-trip).
fn bitmap_rep(rep: &Image, size: NSSize) -> Option<Retained<NSBitmapImageRep>> {
    let (w, h) = (isize::try_from(rep.w).ok()?, isize::try_from(rep.h).ok()?);
    let src_row = (rep.w as usize).checked_mul(4)?;
    if w <= 0 || h <= 0 || rep.rgba.len() != src_row.checked_mul(rep.h as usize)? {
        return None;
    }
    let row_bytes = isize::try_from(src_row).ok()?;
    let plain = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            w,
            h,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            row_bytes,
            32,
        )
    }?;
    let dst = plain.bitmapData();
    let stride = usize::try_from(plain.bytesPerRow()).ok()?;
    if dst.is_null() || stride < src_row {
        return None;
    }
    unsafe {
        for y in 0..rep.h as usize {
            std::ptr::copy_nonoverlapping(rep.rgba.as_ptr().add(y * src_row), dst.add(y * stride), src_row);
        }
    }
    let out = plain.bitmapImageRepByRetaggingWithColorSpace(&NSColorSpace::sRGBColorSpace()).unwrap_or(plain);
    out.setSize(size);
    Some(out)
}

/// An image `size` points big from bitmaps drawn at 1x and 2x; AppKit picks the one for the screen.
pub fn image(reps: [Image; 2], size: NSSize) -> Retained<NSImage> {
    let img = NSImage::initWithSize(NSImage::alloc(), size);
    for rep in &reps {
        if let Some(r) = bitmap_rep(rep, size) {
            img.addRepresentation(&r);
        }
    }
    img
}

/// An icon, its size in quarter points, its colour (none: a template).
type IconKey = (Icon, u32, Option<[u8; 3]>);

thread_local! {
    static ICONS: RefCell<HashMap<IconKey, Retained<NSImage>>> = RefCell::new(HashMap::new());
    static LANES: RefCell<HashMap<(u32, u32), Retained<NSImage>>> = RefCell::new(HashMap::new());
}

/// A Lucide icon `pt` points square: a template that the view's tint colours, or drawn in `color`. Made once.
fn lucide(icon: Icon, pt: f64, color: Option<[u8; 3]>) -> Retained<NSImage> {
    ICONS.with(|c| {
        c.borrow_mut()
            .entry((icon, (pt * 4.0).round() as u32, color))
            .or_insert_with(|| {
                let draw = |scale: f64| icons::icon(icon, (pt * scale).round() as u32, color.unwrap_or([0, 0, 0]));
                let img = image([draw(1.0), draw(2.0)], NSSize::new(pt, pt));
                img.setTemplate(color.is_none());
                img
            })
            .clone()
    })
}

/// A Lucide icon as a template image: set the image view's tint for its colour.
pub fn icon(icon: Icon, pt: f64) -> Retained<NSImage> {
    lucide(icon, pt, None)
}

/// A Lucide icon in a state colour (the menu's first lines), whatever the menu's look.
pub fn icon_in(icon: Icon, pt: f64, color: [u8; 3]) -> Retained<NSImage> {
    lucide(icon, pt, Some(color))
}

/// The selection: a lit lane from the panel's left edge (`livae_core::paint::lane`), one view that slides between
/// rows. `place_lane` puts it on a row.
pub fn lane(mtm: MainThreadMarker) -> Retained<NSImageView> {
    let v = NSImageView::new(mtm);
    v.setImageScaling(NSImageScaling::ScaleAxesIndependently);
    v.setHidden(true);
    v
}

/// Put the lane on `to`, sliding there when `animate`, drawn for that row's size. While it slides to a row of
/// another height, its top and bottom stay as drawn and only the middle stretches.
pub fn place_lane(lane: &NSImageView, to: NSRect, animate: bool) {
    if lane.image().map(|i| i.size()) != Some(to.size) {
        lane.setImage(Some(&lane_image(to.size)));
    }
    crate::motion::slide(lane, to, animate);
}

/// The lit lane drawn for a row of `size` (made once per size): for `place_lane`, and for views that draw it
/// themselves (a game's chosen answer).
pub fn lane_image(size: NSSize) -> Retained<NSImage> {
    let key = ((size.width * 2.0).round() as u32, (size.height * 2.0).round() as u32);
    LANES.with(|c| {
        c.borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let (w, h) = (size.width as f32, size.height as f32);
                let img = image([paint::lane(w, h, 1.0), paint::lane(w, h, 2.0)], size);
                let cap = f64::from(paint::LANE_CAP);
                img.setCapInsets(NSEdgeInsets { top: cap, left: 0.0, bottom: cap, right: 0.0 });
                img.setResizingMode(NSImageResizingMode::Stretch);
                img
            })
            .clone()
    })
}

/// A group's hairline (`livae_core::paint::hairline`): 1 pt tall, starting at the panel's edge and fading right, in
/// `tint` (white on Livae's panels). Give it its frame.
pub fn hairline(mtm: MainThreadMarker, tint: &NSColor) -> Retained<NSImageView> {
    thread_local! {
        static TEMPLATE: Retained<NSImage> = {
            let strip = paint::hairline(512);
            let img = image([strip.clone(), strip], NSSize::new(512.0, 1.0));
            img.setTemplate(true);
            img
        };
    }
    let v = NSImageView::new(mtm);
    TEMPLATE.with(|img| v.setImage(Some(img)));
    v.setImageScaling(NSImageScaling::ScaleAxesIndependently);
    v.setContentTintColor(Some(tint));
    v
}

pub fn placeholder(text: &str, font: &NSFont) -> Retained<NSAttributedString> {
    let color = rgb(TERTIARY);
    let keys = unsafe { [NSForegroundColorAttributeName, NSFontAttributeName] };
    let attrs = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &[&*color as &AnyObject, font as &AnyObject]);
    unsafe { NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str(text), Some(&attrs)) }
}

/// A rounded fill (white 12% until set): a colour swatch, the break warning's surfaces.
pub fn band(mtm: MainThreadMarker, radius: f64) -> Retained<NSBox> {
    let b = NSBox::new(mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setTitlePosition(NSTitlePosition::NoTitle);
    b.setBorderWidth(0.0);
    b.setCornerRadius(radius);
    b.setFillColor(&white(0.12));
    b
}

/// The search capsule's icon and field (`size` pt text, a type-scale step: 24 launcher, 20 clipboard), wired to `controller`.
pub fn search_field(mtm: MainThreadMarker, controller: &Controller, hint: &str, width: f64, size: f64, height: f64) -> (Retained<NSImageView>, Retained<NSTextField>, Retained<NSFont>) {
    let icon = NSImageView::new(mtm);
    icon.setImage(Some(&self::icon(Icon::Search, 20.0)));
    icon.setContentTintColor(Some(&rgb(SECONDARY)));
    icon.setFrame(NSRect::new(NSPoint::new(20.0, (height - 22.0) / 2.0), NSSize::new(22.0, 22.0)));
    let field = NSTextField::textFieldWithString(ns_string!(""), mtm);
    field.setBezeled(false);
    field.setDrawsBackground(false);
    field.setFocusRingType(NSFocusRingType::None);
    let font = crate::font::regular(size);
    field.setFont(Some(&font));
    field.setTextColor(Some(&rgb(TEXT)));
    field.setPlaceholderAttributedString(Some(&placeholder(hint, &font)));
    unsafe { field.setDelegate(Some(ProtocolObject::from_ref(controller))) };
    let h = size + 8.0;
    field.setFrame(NSRect::new(NSPoint::new(56.0, (height - h) / 2.0), NSSize::new(width - 56.0 - 20.0, h)));
    (icon, field, font)
}

/// Give the field's caret the text colour (AppKit's default follows the accent colour). It is the system insertion
/// point, blinking the way macOS blinks it: the glowing 3 pt bar that stood in for it was removed on 03.11.2026
/// (Mateus found its size, motion and position off).
pub fn color_caret(field: &NSTextField) {
    if let Some(editor) = field.currentEditor().and_then(|e| e.downcast::<NSTextView>().ok()) {
        editor.setInsertionPointColor(Some(&rgb(TEXT)));
    }
}

/// An ordinary button (DESIGN.md 7): transparent, a 1 pt line-strong edge (white 15% over glass), the text colour,
/// the label style (14 medium), the control corner. Its frame sets its height (32 pt for desktop controls).
pub fn make_ordinary(button: &objc2_app_kit::NSButton) {
    button.setBordered(false);
    button.setWantsLayer(true);
    if let Some(l) = button.layer() {
        l.setBackgroundColor(None);
        l.setBorderWidth(1.0);
        l.setBorderColor(Some(&white(0.15).CGColor()));
        l.setCornerRadius(tokens::radius::CONTROL);
    }
    set_title(button, &button.title().to_string(), tokens::color::dark::TEXT);
}

/// A button's title in the label style and `color`, centred; also while pressed.
pub fn set_title(button: &objc2_app_kit::NSButton, text: &str, color: [u8; 3]) {
    use objc2_app_kit::{NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSTextAlignment};
    let para = NSMutableParagraphStyle::new();
    para.setAlignment(NSTextAlignment::Center);
    let font = crate::font::sans(tokens::text::LABEL.size, unsafe { objc2_app_kit::NSFontWeightMedium });
    let color = rgb(color);
    let keys = unsafe { [NSForegroundColorAttributeName, NSFontAttributeName, NSParagraphStyleAttributeName] };
    let values: [&AnyObject; 3] = [&*color, &*font, &*para];
    let attrs = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values);
    let title = unsafe { NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str(text), Some(&attrs)) };
    button.setAttributedTitle(&title);
    button.setAttributedAlternateTitle(&title);
}

/// A menu of choices drawn as a field (DESIGN.md 7): a faint fill and the line-strong edge, the control corner, its
/// arrows from AppKit. Its frame sets its height.
pub fn make_field(popup: &objc2_app_kit::NSPopUpButton) {
    popup.setBordered(false);
    popup.setWantsLayer(true);
    if let Some(l) = popup.layer() {
        l.setBackgroundColor(Some(&white(0.07).CGColor()));
        l.setBorderWidth(1.0);
        l.setBorderColor(Some(&white(0.15).CGColor()));
        l.setCornerRadius(tokens::radius::CONTROL);
    }
}

/// A view's one primary action as the light pill the journal's Save uses: the action colour, its dark label in the
/// label style (14 medium), corners at `radius`.
pub fn make_primary(button: &objc2_app_kit::NSButton, radius: f64) {
    button.setBordered(false);
    button.setWantsLayer(true);
    if let Some(l) = button.layer() {
        l.setBackgroundColor(Some(&rgb(tokens::color::dark::ACTION).CGColor()));
        l.setBorderWidth(0.0);
        l.setCornerRadius(radius);
    }
    set_title(button, &button.title().to_string(), tokens::color::dark::ACTION_TEXT);
}

/// A cross inside `box_` (a check box answered No), in `color`, drawn in the current graphics context.
pub fn cross(box_: NSRect, color: &NSColor) {
    let (x, y, s) = (box_.origin.x, box_.origin.y, box_.size.width);
    let (a, b) = (0.32 * s, 0.68 * s);
    let path = objc2_app_kit::NSBezierPath::bezierPath();
    path.moveToPoint(NSPoint::new(x + a, y + a));
    path.lineToPoint(NSPoint::new(x + b, y + b));
    path.moveToPoint(NSPoint::new(x + b, y + a));
    path.lineToPoint(NSPoint::new(x + a, y + b));
    path.setLineWidth((s * 0.11).max(1.5));
    path.setLineCapStyle(objc2_app_kit::NSLineCapStyle::Round);
    color.setStroke();
    path.stroke();
}

/// A check mark inside `box_` (a check box's square), in `color`, drawn in the current graphics context; `flipped`
/// for views whose y runs down.
pub fn check(box_: NSRect, color: &NSColor, flipped: bool) {
    let (x, y, s) = (box_.origin.x, box_.origin.y, box_.size.width);
    let at = |fx: f64, fy: f64| NSPoint::new(x + fx * s, if flipped { y + fy * s } else { y + (1.0 - fy) * s });
    let path = objc2_app_kit::NSBezierPath::bezierPath();
    path.moveToPoint(at(0.26, 0.53));
    path.lineToPoint(at(0.43, 0.70));
    path.lineToPoint(at(0.75, 0.33));
    path.setLineWidth((s * 0.13).max(1.5));
    path.setLineCapStyle(objc2_app_kit::NSLineCapStyle::Round);
    path.setLineJoinStyle(objc2_app_kit::NSLineJoinStyle::Round);
    color.setStroke();
    path.stroke();
}

/// `/Users/me/x` → `~/x`; anything outside the home folder unchanged.
pub fn tilde(path: &str) -> String {
    let home = crate::config::home().to_string_lossy().to_string();
    match path.strip_prefix(&home) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// `v` limited to [lo, hi]; never panics when the range is empty (no screen, or a screen narrower than the panel).
pub fn fit(v: f64, lo: f64, hi: f64) -> f64 {
    v.min(hi).max(lo)
}

/// Far outside every screen, for `--offscreen` test copies.
pub const OFFSCREEN: f64 = -30000.0;

define_class!(
    /// A titled window that an `--offscreen` test copy may keep outside every screen (AppKit otherwise pulls
    /// titled windows back on screen whenever they are shown or moved).
    #[unsafe(super(NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "LivaeTitledWindow"]
    struct TitledWindow;

    impl TitledWindow {
        #[unsafe(method(constrainFrameRect:toScreen:))]
        fn constrain(&self, frame: NSRect, screen: Option<&NSScreen>) -> NSRect {
            if crate::app::offscreen() {
                return frame;
            }
            unsafe { msg_send![super(self), constrainFrameRect: frame, toScreen: screen] }
        }

        /// Never in an offscreen test copy: it must not take the owner's typing.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            !crate::app::offscreen()
        }

        /// An offscreen test copy draws its controls as they look in front (AppKit greys every control of a window
        /// that is not key), though it still never takes the keyboard (above).
        #[unsafe(method(isKeyWindow))]
        fn is_key_window(&self) -> bool {
            let key: bool = unsafe { msg_send![super(self), isKeyWindow] };
            key || crate::app::offscreen()
        }

        #[unsafe(method(isMainWindow))]
        fn is_main_window(&self) -> bool {
            let main: bool = unsafe { msg_send![super(self), isMainWindow] };
            main || crate::app::offscreen()
        }
    }
);

/// A titled, closable window with its content under a clear title bar, dark and see-through for its glass (Settings,
/// Welcome, the Equaliser). It moves by any empty place in it.
pub fn titled_window(mtm: MainThreadMarker, size: NSSize) -> Retained<NSWindow> {
    let this = TitledWindow::alloc(mtm).set_ivars(());
    let window: Retained<TitledWindow> = unsafe {
        msg_send![super(this), initWithContentRect: NSRect::new(NSPoint::new(0.0, 0.0), size),
            styleMask: NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::FullSizeContentView,
            backing: NSBackingStoreType::Buffered, defer: false]
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitlebarAppearsTransparent(true);
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setMovableByWindowBackground(true);
    window.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
    Retained::into_super(window)
}

/// Close a window that brought Livae forward: it fades out, then the focus goes back to the app the user came from,
/// so the next paste lands there. Not while another of Livae's windows or the evening's prompt is open: hiding the app
/// takes them all.
pub fn leave(window: &NSWindow) {
    crate::motion::hide_then(window, crate::motion::Kind::Bloom, || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let app = NSApplication::sharedApplication(mtm);
        let prompt = crate::journal::showing() || crate::sleep::showing() || crate::breaks::on_screen();
        if !prompt && !app.windows().iter().any(|w| w.isVisible() && w.canBecomeMainWindow()) {
            app.hide(None);
        }
    });
}

/// The window of a capsule (the break warning, the snooze countdown, a new version, "Copied"): clear, over the others
/// in `spaces`, never bringing Livae forward. It stays up when Livae stops being the app in front or hides (`leave`): a
/// panel goes then unless told not to, and the break warning would come back a second later with a second chime.
pub fn capsule_panel(mtm: MainThreadMarker, size: NSSize, spaces: objc2_app_kit::NSWindowCollectionBehavior) -> Retained<objc2_app_kit::NSPanel> {
    let panel = objc2_app_kit::NSPanel::initWithContentRect_styleMask_backing_defer(
        objc2_app_kit::NSPanel::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), size),
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHidesOnDeactivate(false);
    panel.setCanHide(false);
    panel.setLevel(objc2_app_kit::NSStatusWindowLevel);
    panel.setCollectionBehavior(spaces);
    unsafe { panel.setReleasedWhenClosed(false) };
    panel
}

/// Show a window and give it the keyboard; an `--offscreen` test copy shows it outside every screen instead,
/// without the focus.
pub fn present(window: &objc2_app_kit::NSWindow) {
    if crate::app::offscreen() {
        // Order first, then move: ordering a titled window front pulls it back onto a screen. Both land in
        // the same frame, so nothing flashes.
        window.orderFrontRegardless();
        window.setFrameOrigin(NSPoint::new(OFFSCREEN, OFFSCREEN));
    } else {
        window.makeKeyAndOrderFront(None);
    }
}

/// Offscreen test copies with `LIVAE_TEST_BACKDROP=png` only: that wallpaper behind the window's content, laid out
/// as on the main screen with the window centred and its top at 22% of the height (full-screen windows fill it),
/// so a capture shows the real glass over a desktop instead of over nothing. Once per window.
pub fn test_backdrop(window: &NSWindow) {
    use objc2_app_kit::{NSAutoresizingMaskOptions, NSWindowOrderingMode};
    let Some(path) = std::env::var_os("LIVAE_TEST_BACKDROP").filter(|_| crate::app::offscreen()) else { return };
    let Some(content) = window.contentView() else { return };
    let Some(frame_view) = (unsafe { content.superview() }) else { return };
    thread_local! {
        static DONE: RefCell<std::collections::HashSet<isize>> = RefCell::new(std::collections::HashSet::new());
    }
    if !DONE.with(|d| d.borrow_mut().insert(window.windowNumber())) {
        return;
    }
    let Some(img) = NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(&path.to_string_lossy())) else { return };
    let mtm = window.mtm();
    let screen = NSScreen::mainScreen(mtm).map(|s| s.frame().size).unwrap_or(NSSize::new(1728.0, 1117.0));
    let size = window.frame().size;
    let (vx, vy) = if size.width >= screen.width - 1.0 { (0.0, 0.0) } else { (((screen.width - size.width) / 2.0).round(), (screen.height * 0.22).round()) };
    let v = NSImageView::new(mtm);
    v.setImage(Some(&img));
    v.setImageScaling(NSImageScaling::ScaleAxesIndependently);
    v.setFrame(NSRect::new(NSPoint::new(-vx, size.height + vy - screen.height), screen));
    // The window grows and shrinks at its bottom edge; the wallpaper stays put under its top.
    v.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinYMargin);
    frame_view.addSubview_positioned_relativeTo(&v, NSWindowOrderingMode::Below, Some(&content));
    // A blur of what is behind the window (the break, the journal's dimmed screen) blurs the wallpaper inside it.
    fn within(view: &objc2_app_kit::NSView, depth: u32) {
        if let Some(fx) = view.downcast_ref::<objc2_app_kit::NSVisualEffectView>() {
            fx.setBlendingMode(objc2_app_kit::NSVisualEffectBlendingMode::WithinWindow);
        }
        if depth < 6 {
            for sub in view.subviews().iter() {
                within(&sub, depth + 1);
            }
        }
    }
    within(&content, 0);
}

/// Visible frame of the screen that contains `p` (else the main screen).
pub fn visible_frame_at(mtm: MainThreadMarker, p: NSPoint) -> NSRect {
    let screens = NSScreen::screens(mtm);
    let screen = screens.iter().find(|s| {
        let f = s.frame();
        p.x >= f.origin.x && p.x <= f.origin.x + f.size.width && p.y >= f.origin.y && p.y <= f.origin.y + f.size.height
    });
    screen.or_else(|| NSScreen::mainScreen(mtm)).map(|s| s.visibleFrame()).unwrap_or(NSRect::ZERO)
}

/// Height of the primary screen (the one with the menu bar), for flipping Accessibility coordinates.
pub fn primary_height(mtm: MainThreadMarker) -> f64 {
    NSScreen::screens(mtm).iter().next().map(|s| s.frame().size.height).unwrap_or(0.0)
}

/// "Shift+Cmd+C" → "⇧⌘C", "Opt+Space" → "⌥ Space", "Hyper+V" → "⌃⌥⇧⌘V": the macOS symbols, in the menu's order
/// (⌃⌥⇧⌘), so Settings and Welcome write a shortcut the way the menu-bar menu draws it. Text that is no shortcut stays
/// as it is.
pub fn shortcut_label(text: &str) -> String {
    use livae_core::shortcut::{self, Key};
    let Some(s) = shortcut::parse(text, shortcut::HYPER_MAC) else { return text.to_string() };
    let mut out: String = [(s.mods.ctrl, '⌃'), (s.mods.alt, '⌥'), (s.mods.shift, '⇧'), (s.mods.meta, '⌘')].iter().filter(|(on, _)| *on).map(|(_, sign)| *sign).collect();
    match s.key {
        Key::Space => out.push_str(" Space"),
        Key::Letter(c) => out.push(c),
        Key::Digit(d) => out.push_str(&d.to_string()),
        Key::Left => out.push('←'),
        Key::Right => out.push('→'),
        Key::Up => out.push('↑'),
        Key::Down => out.push('↓'),
        Key::Return => out.push('↩'),
    }
    out
}
