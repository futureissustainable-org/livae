//! Draws a game's `Scene` (`livae_core::games::view`) with Direct2D and DirectWrite: the layout comes from the
//! core, the same on the Mac; here each shape, text and icon is drawn on the panel's canvas, over its glass.

use std::cell::OnceCell;

use livae_core::games::view::{Align, Color, Item, Scene, Weight};
use windows::core::Interface;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
    D2D1_GRADIENT_STOP, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1PathGeometry, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND,
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextLayout, IDWriteTextLayout1, IDWriteTypography, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_RANGE,
};
use windows_numerics::Vector2;

use crate::glass::{gfx, Canvas, Font, Rgba};

fn rgba(c: Color) -> Rgba {
    Rgba(c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, c.a)
}

fn brush(c: &Canvas, color: Color) -> Option<ID2D1SolidColorBrush> {
    let Rgba(r, g, b, a) = rgba(color);
    unsafe { c.t.CreateSolidColorBrush(&D2D1_COLOR_F { r, g, b, a }, None).ok() }
}

thread_local! {
    /// Round ends for lines and curves.
    static ROUND: OnceCell<Option<ID2D1StrokeStyle>> = const { OnceCell::new() };
    /// The font's figures of one width, for clocks and scores that change in place.
    static TABULAR: OnceCell<Option<IDWriteTypography>> = const { OnceCell::new() };
}

fn round_ends() -> Option<ID2D1StrokeStyle> {
    ROUND.with(|cell| {
        cell.get_or_init(|| {
            let props = D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND, miterLimit: 10.0, ..Default::default() };
            unsafe { gfx().d2d.CreateStrokeStyle(&props, None).ok() }
        })
        .clone()
    })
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

fn path(build: impl FnOnce(&windows::Win32::Graphics::Direct2D::ID2D1GeometrySink)) -> Option<ID2D1PathGeometry> {
    unsafe {
        let path = gfx().d2d.CreatePathGeometry().ok()?;
        let sink = path.Open().ok()?;
        build(&sink);
        sink.Close().ok()?;
        Some(path)
    }
}

/// A text layout in a `w` x `h` box: one line centred vertically and cut with an ellipsis, or wrapped lines from the
/// top, `line` apart; tabular figures and caps tracking where the scene asks for them.
#[allow(clippy::too_many_arguments)]
pub fn text_layout(text: &str, w: f32, h: f32, size: f32, weight: Weight, align: Align, wrap: bool, line: f32, tabular_figures: bool, caps: bool) -> Option<IDWriteTextLayout> {
    let weight = match weight {
        Weight::Regular => DWRITE_FONT_WEIGHT_NORMAL,
        Weight::Medium => DWRITE_FONT_WEIGHT_MEDIUM,
        Weight::SemiBold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
    };
    let fmt = gfx().format(Font::Sans, size, weight, wrap, align == Align::Right);
    let layout = gfx().layout(text, &fmt, w, h)?;
    let all = DWRITE_TEXT_RANGE { startPosition: 0, length: text.encode_utf16().count() as u32 };
    unsafe {
        if align == Align::Center {
            let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        }
        if wrap {
            let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            if line > 0.0 {
                let _ = layout.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line, line * 0.78);
            }
        }
        if tabular_figures && let Some(t) = tabular() {
            let _ = layout.SetTypography(&t, all);
        }
        if caps && let Ok(l1) = layout.cast::<IDWriteTextLayout1>() {
            let _ = l1.SetCharacterSpacing(0.0, 0.05 * size, 0.0, all);
        }
    }
    Some(layout)
}

/// Draw `scene` with its top left at (dx, dy) DIPs, every measure times `zoom` (1 unless the panel had to shrink to
/// fit a small screen).
pub fn draw(c: &mut Canvas, scene: &Scene, dx: f32, dy: f32, zoom: f32) {
    let z = zoom;
    let at = |x: f32, y: f32| Vector2::new(dx + x * z, dy + y * z);
    for item in &scene.items {
        match item {
            Item::Fill { x, y, w, h, radius, color } => c.round(dx + x * z, dy + y * z, w * z, h * z, radius.min(w.min(*h) / 2.0) * z, rgba(*color)),
            Item::Stroke { x, y, w, h, radius, width, color } => c.outline(dx + x * z, dy + y * z, w * z, h * z, radius.min(w.min(*h) / 2.0) * z, width * z, rgba(*color), None),
            Item::Line { x1, y1, x2, y2, width, color } => {
                if let Some(b) = brush(c, *color) {
                    unsafe { c.t.DrawLine(at(*x1, *y1), at(*x2, *y2), &b, width * z, round_ends().as_ref()) };
                }
            }
            Item::Curve { from, c1, c2, to, width, color } => {
                let geometry = path(|sink| unsafe {
                    sink.BeginFigure(at(from.0, from.1), D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: at(c1.0, c1.1), point2: at(c2.0, c2.1), point3: at(to.0, to.1) });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                });
                if let (Some(g), Some(b)) = (geometry, brush(c, *color)) {
                    unsafe { c.t.DrawGeometry(&g, &b, width * z, round_ends().as_ref()) };
                }
            }
            Item::Triangle { a, b, c: third, color } => {
                let geometry = path(|sink| unsafe {
                    sink.BeginFigure(at(a.0, a.1), D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLines(&[at(b.0, b.1), at(third.0, third.1)]);
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                });
                if let (Some(g), Some(b)) = (geometry, brush(c, *color)) {
                    unsafe { c.t.FillGeometry(&g, &b, None) };
                }
            }
            Item::Text { x, y, w, h, text, size, weight, color, align, wrap, line, tabular, caps } => {
                // A point of room on the right keeps the last letter from being cut where the font's widths round up.
                if let Some(l) = text_layout(text, w * z + 1.0, h * z, size * z, *weight, *align, *wrap, line * z, *tabular, *caps) {
                    c.layout(&l, dx + x * z, dy + y * z, rgba(*color));
                }
            }
            Item::Icon { icon, x, y, size, color } => c.icon(*icon, size * z, dx + x * z, dy + y * z, rgba(*color)),
            Item::Lane { x, y, w, h } => c.lane(dx + x * z, dy + y * z, w * z, h * z, h * z),
            Item::Hairline { x, y, w } => c.hairline(dx + x * z, dy + y * z, w * z),
            Item::Glow { cx, cy, r, color: col } => {
                let Rgba(cr, cg, cb, ca) = rgba(*col);
                let stops = [
                    D2D1_GRADIENT_STOP { position: 0.0, color: D2D1_COLOR_F { r: cr, g: cg, b: cb, a: ca } },
                    D2D1_GRADIENT_STOP { position: 0.40, color: D2D1_COLOR_F { r: cr, g: cg, b: cb, a: ca * 0.42 } },
                    D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { r: cr, g: cg, b: cb, a: 0.0 } },
                ];
                let center = at(*cx, *cy);
                let rad = r * z;
                unsafe {
                    if let Ok(coll) = c.t.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                        let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                            center,
                            gradientOriginOffset: Vector2::new(0.0, 0.0),
                            radiusX: rad,
                            radiusY: rad,
                        };
                        if let Ok(b) = c.t.CreateRadialGradientBrush(&props, None, &coll) {
                            c.t.FillEllipse(&D2D1_ELLIPSE { point: center, radiusX: rad, radiusY: rad }, &b);
                        }
                    }
                }
            }
            Item::Arc { cx, cy, r, start_deg, sweep_deg, width, color: col } => {
                let sr = start_deg.to_radians();
                let er = (start_deg + sweep_deg).to_radians();
                let start = at(cx + r * sr.cos(), cy + r * sr.sin());
                let end = at(cx + r * er.cos(), cy + r * er.sin());
                let rad = r * z;
                let geometry = path(|sink| unsafe {
                    sink.BeginFigure(start, D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: end,
                        size: D2D_SIZE_F { width: rad, height: rad },
                        rotationAngle: 0.0,
                        sweepDirection: if *sweep_deg >= 0.0 {
                            D2D1_SWEEP_DIRECTION_CLOCKWISE
                        } else {
                            D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                        },
                        arcSize: if sweep_deg.abs() > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                    });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                });
                if let (Some(g), Some(b)) = (geometry, brush(c, *col)) {
                    unsafe { c.t.DrawGeometry(&g, &b, width * z, round_ends().as_ref()) };
                }
            }
        }
    }
}
