//! Draws the evening's `Scene` (`livae_core::games::view`) with Direct2D and DirectWrite: the layout comes from the
//! core, the same on the Mac; here each shape, text and icon is drawn on the panel's canvas.

use std::cell::OnceCell;

use livae_core::games::view::{metrics, Align, Color, Item, Scene, Style, Weight, CORNER};
use windows::core::Interface;
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextLayout, IDWriteTextLayout1, IDWriteTypography, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_RANGE,
};

use crate::glass::{gfx, Canvas, Font, Rgba};
use crate::pane::Picture;

pub fn rgba(c: Color) -> Rgba {
    Rgba(c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, c.a)
}

thread_local! {
    /// The font's figures of one width, for clocks and numbers that change in place.
    static TABULAR: OnceCell<Option<IDWriteTypography>> = const { OnceCell::new() };
}

fn tabular() -> Option<IDWriteTypography> {
    TABULAR.with(|cell| {
        cell.get_or_init(|| unsafe {
            let t = gfx().dw.CreateTypography().ok()?;
            t.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 }).ok()?;
            Some(t)
        })
        .clone()
    })
}

/// One line of text in a `w` x `h` box, centred vertically and cut with an ellipsis; tabular figures, and `track` ems
/// between letters.
#[allow(clippy::too_many_arguments)] // a box, a style
pub fn text_layout(text: &str, w: f32, h: f32, size: f32, weight: Weight, align: Align, tabular_figures: bool, track: f32) -> Option<IDWriteTextLayout> {
    let weight = match weight {
        Weight::Regular => DWRITE_FONT_WEIGHT_NORMAL,
        Weight::Medium => DWRITE_FONT_WEIGHT_MEDIUM,
        Weight::SemiBold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
        Weight::Bold => DWRITE_FONT_WEIGHT_BOLD,
    };
    let fmt = gfx().format(Font::Sans, size, weight, false, align == Align::Right);
    let layout = gfx().layout(text, &fmt, w, h)?;
    let all = DWRITE_TEXT_RANGE { startPosition: 0, length: text.encode_utf16().count() as u32 };
    unsafe {
        if align == Align::Center {
            let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        if tabular_figures && let Some(t) = tabular() {
            let _ = layout.SetTypography(&t, all);
        }
        if track != 0.0 && let Ok(l1) = layout.cast::<IDWriteTextLayout1>() {
            let _ = l1.SetCharacterSpacing(0.0, track * size, 0.0, all);
        }
    }
    Some(layout)
}

/// Draw `scene` from the panel's top left; `light` is what falls through the window on its head.
pub fn draw(c: &mut Canvas, scene: &Scene, light: Option<&Picture>) {
    items(c, &scene.items, scene, light);
}

fn items(c: &mut Canvas, list: &[Item], scene: &Scene, light: Option<&Picture>) {
    for item in list {
        match item {
            Item::Window => {
                if let Some((frame, h)) = light {
                    c.draw_bgra_cached("window:", frame.serial, &frame.bgra, frame.w, frame.h, 0.0, 0.0, scene.w, *h, 1.0);
                }
            }
            Item::Edge => c.edge(scene.w, scene.h, CORNER),
            Item::Fill { x, y, w, h, radius, color } if *radius <= 0.0 => c.fill(*x, *y, *w, *h, rgba(*color)),
            Item::Fill { x, y, w, h, radius, color } => c.round(*x, *y, *w, *h, radius.min(w.min(*h) / 2.0), rgba(*color)),
            Item::Stroke { x, y, w, h, radius, width, color } => c.outline(*x, *y, *w, *h, radius.min(w.min(*h) / 2.0), *width, rgba(*color), None),
            Item::Text { x, y, w, h, text, size, weight, color, align, wrap, line, tabular, track } => {
                let style = Style { size: *size, weight: *weight, line: *line, tabular: *tabular, track: *track };
                // A little room on the right keeps the last letter from being cut where the font's widths round up.
                let (rows, h, spare) = if *wrap { (metrics::broken(text, *w, style), *line, 12.0) } else { (vec![text.as_str()], *h, 1.0) };
                for (i, row) in rows.into_iter().enumerate() {
                    if let Some(l) = text_layout(row, w + spare, h, *size, *weight, *align, *tabular, *track) {
                        c.layout(&l, *x, y + i as f32 * h, rgba(*color));
                    }
                }
            }
            Item::Icon { icon, x, y, size, color } => c.icon(*icon, *size, *x, *y, rgba(*color)),
            Item::Clip { x, y, w, h, items: inside } => {
                c.push_clip(*x, *y, *w, *h);
                items(c, inside, scene, light);
                c.pop_clip();
            }
        }
    }
}
