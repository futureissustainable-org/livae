//! For the checks: whether a scene fits its panel, and pictures of it as SVG with the real font.

use super::*;

/// Every text fits its box and every shape its panel, nothing says it with an em dash, and every place that can be
/// pressed is large enough.
pub(crate) fn fits(scene: &Scene) {
    fn item(scene: &Scene, i: &Item) {
        match i {
            Item::Window | Item::Edge => {}
            Item::Text { x, y, w, h, text, size, weight, wrap, line, tabular, track, .. } => {
                assert!(!text.contains('\u{2014}') && !text.contains('\u{2013}'), "a dash in {text:?}");
                let style = Style { size: *size, weight: *weight, line: *line, tabular: *tabular, track: *track };
                if *wrap {
                    assert!(style.lines(text, *w) as f32 * line <= h + 0.5, "{text:?} needs more lines");
                    assert!(text.split(' ').all(|word| style.width(word) <= *w), "a word of {text:?} is wider than {w}");
                } else {
                    assert!(style.width(text) <= w + 1.0, "{text:?} is {:.1} wide, {w:.1} allowed", style.width(text));
                }
                assert!(*x >= 0.0 && x + w <= scene.w + 6.0 && *y >= 0.0 && y + h <= scene.h + 0.5, "{text:?} leaves the panel");
            }
            Item::Fill { x, y, w, h, .. } | Item::Stroke { x, y, w, h, .. } | Item::Clip { x, y, w, h, .. } => {
                assert!(*x >= -6.0 && x + w <= scene.w + 6.0 && *y >= 0.0 && y + h <= scene.h + 0.5, "{i:?} leaves the panel ({} x {})", scene.w, scene.h);
                if let Item::Clip { items, .. } = i {
                    items.iter().for_each(|i| item(scene, i));
                }
            }
            Item::Icon { x, y, size, .. } => assert!(*x >= 0.0 && x + size <= scene.w && y + size <= scene.h),
        }
    }
    scene.items.iter().for_each(|i| item(scene, i));
    for hit in &scene.hits {
        assert!(hit.w >= 44.0 && hit.h >= 44.0, "{hit:?} is too small to press");
        assert!(hit.x >= 0.0 && hit.y >= 0.0 && hit.x + hit.w <= scene.w + 0.5 && hit.y + hit.h <= scene.h + 0.5, "{hit:?} leaves the panel");
    }
}

fn css(c: Color) -> String {
    format!("rgba({},{},{},{:.3})", c.r, c.g, c.b, c.a)
}

fn esc(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            out.push(if k <= chunk.len() { T[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn draw(items: &[Item], scene: &Scene, id: &str, light: Option<&str>, out: &mut String) {
    for (n, item) in items.iter().enumerate() {
        *out += &match item {
            Item::Window => light.map_or(String::new(), |l| format!(r#"<image width="{}" href="{l}"/>"#, scene.w)),
            Item::Edge => format!(
                r#"<rect x=".5" y=".5" width="{}" height="{}" rx="{}" fill="none" stroke="url(#{id}-edge)"/>"#,
                scene.w - 1.0,
                scene.h - 1.0,
                CORNER - 0.5
            ),
            Item::Fill { x, y, w, h, radius, color } => format!(r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{radius}" fill="{}"/>"#, css(*color)),
            Item::Stroke { x, y, w, h, radius, width, color } => format!(
                r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="none" stroke="{}" stroke-width="{width}"/>"#,
                x + width / 2.0,
                y + width / 2.0,
                w - width,
                h - width,
                (radius - width / 2.0).max(0.0),
                css(*color)
            ),
            Item::Text { x, y, w, h, text, size, weight, color, align, wrap, line, tabular, track } => {
                let weight = [400, 500, 600, 700][*weight as usize];
                let (justify, side) = [("flex-start", "left"), ("center", "center"), ("flex-end", "right")][*align as usize];
                let figures = if *tabular { "font-variant-numeric:tabular-nums;" } else { "" };
                let body = if *wrap {
                    format!(r#"<div style="width:{w}px;line-height:{line}px;text-align:{side}">{}</div>"#, esc(text))
                } else {
                    format!(r#"<div style="width:{w}px;height:{h}px;display:flex;align-items:center;justify-content:{justify};white-space:nowrap;line-height:1">{}</div>"#, esc(text))
                };
                format!(
                    r#"<foreignObject x="{x}" y="{y}" width="{}" height="{h}" style="overflow:visible"><div xmlns="http://www.w3.org/1999/xhtml" style="font:{weight} {size}px 'Livae Sans';color:{};letter-spacing:{track}em;{figures}">{body}</div></foreignObject>"#,
                    w + 2.0,
                    css(*color)
                )
            }
            Item::Icon { icon, x, y, size, color } => {
                let img = crate::icons::icon(*icon, (size * 3.0) as u32, [color.r, color.g, color.b]);
                format!(r#"<image x="{x}" y="{y}" width="{size}" height="{size}" opacity="{}" href="data:image/png;base64,{}"/>"#, color.a, b64(&img.png()))
            }
            Item::Clip { x, y, w, h, items } => {
                let id = format!("{id}-{n}");
                let mut inner = String::new();
                draw(items, scene, &id, light, &mut inner);
                format!(r##"<clipPath id="{id}"><rect x="{x}" y="{y}" width="{w}" height="{h}"/></clipPath><g clip-path="url(#{id})">{inner}</g>"##)
            }
        };
    }
}

/// `scene` as an SVG; `light` is the address of the window's picture.
pub(crate) fn svg(scene: &Scene, id: &str, light: Option<&str>) -> String {
    let (w, h) = (scene.w, scene.h);
    let mut inner = String::new();
    draw(&scene.items, scene, id, light, &mut inner);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><defs><clipPath id="{id}-panel"><rect width="{w}" height="{h}" rx="{CORNER}"/></clipPath>
<linearGradient id="{id}-edge" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".62"/><stop offset=".26" stop-color="#fff" stop-opacity=".1"/><stop offset=".58" stop-color="#fff" stop-opacity=".05"/><stop offset="1" stop-color="#fff" stop-opacity=".3"/></linearGradient></defs>
<g clip-path="url(#{id}-panel)"><rect width="{w}" height="{h}"/>{inner}</g></svg>"##
    )
}

/// The page around the pictures, with the real font.
pub(crate) fn page(figures: &[(String, String)]) -> String {
    let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts").canonicalize().unwrap();
    let faces: String = [(400, "Regular"), (500, "Medium"), (600, "SemiBold"), (700, "Bold")]
        .iter()
        .map(|(w, n)| format!("@font-face{{font-family:'Livae Sans';font-weight:{w};src:url('file://{}/LivaeSans-{n}.ttf')}}", fonts.display()))
        .collect();
    let body: String = figures.iter().map(|(name, svg)| format!("<figure><figcaption>{name}</figcaption>{svg}</figure>")).collect();
    format!("<!doctype html><meta charset=utf-8><style>{faces}body{{margin:0;padding:24px;background:#050505;color:#cdd0d6;font:13px 'Livae Sans';display:flex;flex-wrap:wrap;gap:24px;align-items:flex-start}}figure{{margin:0}}figcaption{{margin:0 0 8px}}svg{{display:block}}</style>{body}")
}
