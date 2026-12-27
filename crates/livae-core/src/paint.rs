//! Livae's own painted marks, drawn here once for both apps (Mateus, 04.11.2026): the lit lane under the selected
//! row, the hairline that parts groups, and Livae's logo with its dot. Each app shows the bitmap (or, for
//! the hairline, the same stops), so the Mac and the PC draw the same pixels.

use resvg::tiny_skia::{self, Pixmap, Transform};
use resvg::usvg;

/// A drawn bitmap: `w` x `h` pixels, premultiplied RGBA.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    /// As a PNG file (straight alpha), for the Mac's `NSImage`.
    pub fn png(&self) -> Vec<u8> {
        let size = tiny_skia::IntSize::from_wh(self.w, self.h);
        size.and_then(|s| Pixmap::from_vec(self.rgba.clone(), s)).and_then(|p| p.encode_png().ok()).unwrap_or_default()
    }

    /// Premultiplied BGRA, for a Direct2D bitmap.
    pub fn bgra(&self) -> Vec<u8> {
        let mut out = self.rgba.clone();
        for p in out.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
        }
        out
    }

    /// The pixel at (x, y), premultiplied RGBA.
    pub fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.w + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }
}

/// `svg` drawn into `w` x `h` pixels (its own size stretched to fit); an empty image if it cannot be read.
pub fn render(svg: &str, w: u32, h: u32) -> Image {
    let (w, h) = (w.max(1), h.max(1));
    let Some(mut pixmap) = Pixmap::new(w, h) else { return Image { w, h, rgba: vec![0; (w * h * 4) as usize] } };
    if let Ok(tree) = usvg::Tree::from_str(svg, &usvg::Options::default()) {
        let size = tree.size();
        let t = Transform::from_scale(w as f32 / size.width(), h as f32 / size.height());
        resvg::render(&tree, t, &mut pixmap.as_mut());
    }
    Image { w, h, rgba: pixmap.take() }
}

/// "#e6e8ea".
pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// Selected text: white. Nothing else in a list is this bright.
pub const SELECTED: [u8; 3] = [0xff, 0xff, 0xff];

/// The lit lane's white, left to right: (position across the lane, alpha).
pub const LANE_STOPS: [(f32, f32); 4] = [(0.0, 0.16), (0.22, 0.06), (0.50, 0.02), (0.85, 0.0)];
/// The lane's right corners; its left side runs flush into the panel's edge.
pub const LANE_RADIUS: f32 = 12.0;
/// The lane's top and bottom keep this much as drawn (soft edge, bar end, glow) when it stretches to a taller row.
pub const LANE_CAP: f32 = 14.0;

/// The selected row: a lane of light from the panel's left edge, `w` x `h` DIPs drawn at `scale`. A white wash
/// fading right (16% at the edge, 6% at 22%, 2% at half, clear by 85%), row-exact with a 1 DIP soft top and bottom
/// edge, the right corners rounded; on its left edge a 2 DIP white bar, 3 DIP in from top and bottom, with a small
/// glow (4 DIP blur, then 10 DIP at 30%).
pub fn lane(w: f32, h: f32, scale: f32) -> Image {
    let (w, h) = (w.max(2.0 * LANE_RADIUS), h.max(8.0));
    let stops: String = LANE_STOPS.iter().map(|(at, a)| format!(r##"<stop offset="{at}" stop-color="#fff" stop-opacity="{a}"/>"##)).collect();
    let r = LANE_RADIUS;
    let (edge, bar_h) = (1.0 / h, h - 6.0);
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">
<defs>
<linearGradient id="wash" x1="0" y1="0" x2="1" y2="0">{stops}</linearGradient>
<linearGradient id="edge" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity="0"/><stop offset="{edge}" stop-color="#fff"/><stop offset="{inner}" stop-color="#fff"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></linearGradient>
<mask id="soft" maskUnits="userSpaceOnUse" x="0" y="0" width="{w}" height="{h}"><rect width="{w}" height="{h}" fill="url(#edge)"/></mask>
<filter id="glow" filterUnits="userSpaceOnUse" x="-20" y="-20" width="44" height="{fh}" color-interpolation-filters="sRGB">
<feGaussianBlur in="SourceGraphic" stdDeviation="5" result="wide"/>
<feComponentTransfer in="wide" result="wide"><feFuncA type="linear" slope="0.3"/></feComponentTransfer>
<feGaussianBlur in="SourceGraphic" stdDeviation="2" result="near"/>
<feComponentTransfer in="near" result="near"><feFuncA type="linear" slope="0.8"/></feComponentTransfer>
<feMerge><feMergeNode in="wide"/><feMergeNode in="near"/><feMergeNode in="SourceGraphic"/></feMerge>
</filter>
</defs>
<g mask="url(#soft)">
<path d="M0 0H{a}A{r} {r} 0 0 1 {w} {r}V{b}A{r} {r} 0 0 1 {a} {h}H0Z" fill="url(#wash)"/>
<path d="M0 3H1A1 1 0 0 1 2 4V{c}A1 1 0 0 1 1 {d}H0Z" fill="#fff" filter="url(#glow)"/>
</g>
</svg>"##,
        inner = 1.0 - edge,
        fh = h + 40.0,
        a = w - r,
        b = h - r,
        c = 3.0 + bar_h - 1.0,
        d = 3.0 + bar_h,
    );
    render(&svg, (w * scale).round() as u32, (h * scale).round() as u32)
}

/// A group's hairline, left to right: (position across the panel, alpha of white). It starts at the panel's edge.
pub const HAIRLINE_STOPS: [(f32, f32); 3] = [(0.0, 0.17), (0.45, 0.08), (1.0, 0.0)];

/// The hairline as a `w` x 1 pixel strip of white (stretch it to any width and to 1 DIP of height).
pub fn hairline(w: u32) -> Image {
    let stops: String = HAIRLINE_STOPS.iter().map(|(at, a)| format!(r##"<stop offset="{at}" stop-color="#fff" stop-opacity="{a}"/>"##)).collect();
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="1"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="0">{stops}</linearGradient></defs><rect width="{w}" height="1" fill="url(#g)"/></svg>"#
    );
    render(&svg, w, 1)
}

/// Livae's logo (Mateus, 26.12.2026): evening light through a window of six panes, the lit ones an L. This is the light on
/// the wall, so the sides are upright and the bars climb to the right by `SLOPE`.
const SLOPE: f32 = 0.42;
/// An unlit pane, against a lit one.
const UNLIT: f32 = 0.35;

/// The menu-bar mark's dot (see `needs`): its centre and diameter as parts of the mark's side. It takes the place of the
/// top-right pane, and `DOT_CUT` is the clear ring around it.
pub const DOT_CENTER: (f32, f32) = (0.71, 0.155);
pub const DOT_SIZE: f32 = 0.28;
const DOT_CUT: f32 = 0.20;

/// What stands in the mark's top-right pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    Pane,
    /// Nothing: the Mac lays the dot over it, as its menu bar colours the mark by itself.
    Cut,
    Dot([u8; 3]),
}

/// The six panes as SVG paths in a box `side` high, their left top corner at (`x`, `y`): each with its row, its column.
fn panes(side: f32, x: f32, y: f32) -> impl Iterator<Item = (usize, usize, String)> {
    // As drawn: 214 by 196 with 30 between, 840 high. Small, the upright sides stand on whole pixels and the gaps stay wide
    // enough to see.
    let (w, gap, bar) = if side > 64.0 { (side * 0.2548, side * 0.0357, side * 0.0357) } else { ((side * 0.285).round(), (side * 0.055).round().max(1.0), (side * 0.068).max(1.3)) };
    let wide = 2.0 * w + gap;
    let h = (side - 2.0 * bar - wide * SLOPE) / 3.0;
    let x = x + if side > 64.0 { (side - wide) / 2.0 } else { ((side - wide) / 2.0).floor() };
    let top = move |at: f32, row: usize| y + (wide - (at - x)) * SLOPE + row as f32 * (h + bar);
    (0..3).flat_map(move |row| {
        (0..2).map(move |col| {
            let a = x + col as f32 * (w + gap);
            let b = a + w;
            let (ta, tb) = (top(a, row), top(b, row));
            (row, col, format!("M{a} {ta}L{b} {tb}V{}L{a} {}Z", tb + h, ta + h))
        })
    })
}

/// The mark for the menu bar and the tray, `px` square, in `ink` at `strength` (0 to 1). `done`: the day is written, and
/// every pane is lit.
pub fn mark(px: u32, ink: [u8; 3], strength: f32, done: bool, corner: Corner) -> Image {
    let (side, ink) = (px as f32, hex(ink));
    let edge = side * 0.02;
    let mut body = String::new();
    for (row, col, d) in panes(side - 2.0 * edge, 0.0, edge) {
        if corner != Corner::Pane && (row, col) == (0, 1) {
            continue;
        }
        let light = if done || col == 0 || row == 2 { strength } else { strength * UNLIT };
        body += &format!(r#"<path d="{d}" fill="{ink}" fill-opacity="{light}"/>"#);
    }
    if corner != Corner::Pane {
        let (x, y) = (DOT_CENTER.0 * side, DOT_CENTER.1 * side);
        body = format!(
            r##"<mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="{px}" height="{px}"><path d="M0 0H{px}V{px}H0Z" fill="#fff"/><circle cx="{x}" cy="{y}" r="{}" fill="#000"/></mask><g mask="url(#m)">{body}</g>"##,
            DOT_CUT * side
        );
        if let Corner::Dot(color) = corner {
            body += &format!(r#"<circle cx="{x}" cy="{y}" r="{}" fill="{}"/>"#, DOT_SIZE / 2.0 * side, hex(color));
        }
    }
    render(&format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{px}" height="{px}" viewBox="0 0 {px} {px}">{body}</svg>"#), px, px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_lights_the_edge_and_fades_out() {
        let l = lane(400.0, 44.0, 2.0);
        assert_eq!((l.w, l.h), (800, 88));
        let mid = 44;
        // The bar is white at the very edge; the wash then fades to nothing by 85% of the width.
        assert!(l.at(1, mid)[3] > 230, "bar {:?}", l.at(1, mid));
        let wash = |x: f32| l.at((x * 800.0) as u32, mid)[3];
        assert!(wash(0.05) > wash(0.3) && wash(0.3) > wash(0.6), "{} {} {}", wash(0.05), wash(0.3), wash(0.6));
        assert_eq!(wash(0.9), 0);
        // Soft top edge: the first pixel row is fainter than the row below it.
        assert!(l.at(200, 0)[3] < l.at(200, 3)[3]);
    }

    #[test]
    fn the_mark_is_a_lit_l_and_its_dot_stands_clear() {
        for px in [16, 18, 20, 24, 32, 36, 40, 64] {
            let ink = |corner, done| mark(px, SELECTED, 1.0, done, corner);
            // The brightest point a little above and below (x, y): the bars between the panes pass there too.
            let alpha = |m: &Image, x: f32, y: f32| (-6..=6).map(|d| m.at((x * px as f32) as u32, ((y + d as f32 / 100.0) * px as f32) as u32)[3]).max().unwrap();
            let m = ink(Corner::Pane, false);
            // The left column and the foot are lit, the top right is not; once the day is written it is.
            assert!(alpha(&m, 0.35, 0.45) > 200 && alpha(&m, 0.65, 0.78) > 200, "{px}");
            assert!((60..=110).contains(&alpha(&m, 0.65, 0.18)), "{px}: {}", alpha(&m, 0.65, 0.18));
            assert!(alpha(&ink(Corner::Pane, true), 0.65, 0.18) > 200, "{px}");
            // Nothing is cut off at the edges, and the panes' upright sides are not blurred.
            let edge = (0..px).any(|i| m.at(0, i)[3] > 0 || m.at(px - 1, i)[3] > 0);
            let column = |x: u32| (0..px).map(|y| m.at(x, y)[3]).max().unwrap();
            let first = (0..px).find(|x| column(*x) > 0).unwrap();
            assert!(!edge && (px == 64 || column(first) > 200), "{px}: {}", column(first));
            // The dot is there, and a ring of nothing around it.
            let dot = ink(Corner::Dot([255, 0, 0]), false);
            let (cx, cy) = DOT_CENTER;
            assert_eq!(dot.at((cx * px as f32) as u32, (cy * px as f32) as u32), [255, 0, 0, 255], "{px}");
            assert_eq!(ink(Corner::Cut, true).at((cx * px as f32) as u32, (cy * px as f32) as u32)[3], 0, "{px}");
        }
    }

    /// The app's icon, `px` square: the mark on Livae's black, a little larger where there are few pixels for it.
    fn app_icon(px: u32) -> Image {
        let s = px as f32;
        let small = px <= 48;
        let edge = if small { (s * 0.06).round() } else { s * 0.0977 };
        let (a, c, r) = (s / 2.0 - edge, s / 2.0, 4.6);
        let round: String = (0..256)
            .map(|i| {
                let (sin, cos) = (i as f32 / 128.0 * std::f32::consts::PI).sin_cos();
                let at = |v: f32| c + a * v.signum() * v.abs().powf(2.0 / r);
                format!("{}{} {}", if i == 0 { "M" } else { "L" }, at(cos), at(sin))
            })
            .collect();
        let share = match px {
            ..=20 => 0.86,
            21..=24 => 0.78,
            25..=48 => 0.72,
            _ => 0.605,
        };
        let side = if small { (2.0 * a * share).round() } else { 2.0 * a * share };
        let at = |v: f32| if small { v.round() } else { v };
        let body: String = panes(side, at(c - side / 2.0), at(c - side / 2.0))
            .map(|(row, col, d)| format!(r##"<path d="{d}" fill="#ecedf0" fill-opacity="{}"/>"##, if col == 0 || row == 2 { 1.0 } else { 0.2 }))
            .collect();
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{px}" height="{px}" viewBox="0 0 {px} {px}"><defs><linearGradient id="b" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#151516"/><stop offset="1" stop-color="#070708"/></linearGradient></defs><path d="{round}Z" fill="url(#b)"/>{body}</svg>"##
        );
        render(&svg, px, px)
    }

    /// `LIVAE_ASSETS=<the repo> cargo test -p livae-core -- --ignored write_icons`: every icon file, from the one drawing.
    #[test]
    #[ignore]
    fn write_icons() {
        let Some(repo) = std::env::var_os("LIVAE_ASSETS").map(std::path::PathBuf::from) else { return };
        let save = |name: &str, bytes: Vec<u8>| std::fs::write(repo.join(name), bytes).unwrap();
        save("assets/icon-1024.png", app_icon(1024).png());
        for px in [16, 32, 48, 128] {
            save(&format!("extensions/livae-for-zen/icons/icon-{px}.png"), app_icon(px).png());
        }
        // Windows: a directory of pictures. The small ones are plain bitmaps, as some programs read no others: a header for
        // twice the height, the rows from the bottom up in straight alpha, and an empty mask.
        let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
        let bitmap = |px: u32| -> Vec<u8> {
            let image = app_icon(px);
            let mut out: Vec<u8> = [40, px, px * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
            for (x, y) in (0..px).rev().flat_map(|y| (0..px).map(move |x| (x, y))) {
                let [r, g, b, a] = image.at(x, y);
                let straight = |v: u8| (v as u32 * 255 + a as u32 / 2).checked_div(a as u32).unwrap_or(0).min(255) as u8;
                out.extend([straight(b), straight(g), straight(r), a]);
            }
            out.resize(out.len() + (px.div_ceil(32) * 4 * px) as usize, 0);
            out
        };
        let files: Vec<Vec<u8>> = sizes.iter().map(|px| if *px <= 64 { bitmap(*px) } else { app_icon(*px).png() }).collect();
        let mut ico = [0u16, 1, sizes.len() as u16].map(u16::to_le_bytes).concat();
        let mut at = 6 + 16 * sizes.len() as u32;
        for (px, file) in sizes.iter().zip(&files) {
            ico.extend([*px as u8, *px as u8, 0, 0, 1, 0, 32, 0]); // 256 is written as 0
            ico.extend((file.len() as u32).to_le_bytes());
            ico.extend(at.to_le_bytes());
            at += file.len() as u32;
        }
        save("assets/livae.ico", [ico, files.concat()].concat());
        // The Mac: each size by its name, the "@2x" ones too.
        let kinds = [("ic07", 128), ("ic08", 256), ("ic09", 512), ("ic10", 1024), ("ic11", 32), ("ic12", 64), ("ic13", 256), ("ic14", 512)];
        let chunks: Vec<u8> = kinds
            .iter()
            .flat_map(|(name, px)| {
                let png = app_icon(*px).png();
                [name.as_bytes().to_vec(), (png.len() as u32 + 8).to_be_bytes().to_vec(), png].concat()
            })
            .collect();
        save("assets/Livae.icns", [b"icns".to_vec(), (chunks.len() as u32 + 8).to_be_bytes().to_vec(), chunks].concat());
    }

    /// `LIVAE_PROOF_DIR=dir cargo test -p livae-core -- --ignored proof`: every bitmap the apps draw, as PNG files,
    /// for checking by eye.
    #[test]
    #[ignore]
    fn proof() {
        let Some(dir) = std::env::var_os("LIVAE_PROOF_DIR").map(std::path::PathBuf::from) else { return };
        std::fs::create_dir_all(dir.join("icons")).unwrap();
        let save = |name: &str, img: &Image| std::fs::write(dir.join(name), img.png()).unwrap();
        for &i in crate::icons::Icon::ALL {
            for px in [16, 20, 40] {
                save(&format!("icons/{}-{px}.png", i.name()), &crate::icons::icon(i, px, crate::tokens::color::dark::TEXT));
            }
        }
        for need in crate::needs::needs(true, true, true, chrono::NaiveTime::from_hms_opt(20, 0, 0), chrono::NaiveTime::from_hms_opt(23, 0, 0), None) {
            save(&format!("menu-{}-32.png", need.icon().name()), &crate::icons::icon(need.icon(), 32, need.color()));
        }
        // The launcher and clipboard lane (720 wide panels, 8 inset on the right), a two-line clipboard row, and the
        // Settings sidebar's, all at 2x.
        for (w, h) in [(712.0, 44.0), (712.0, 46.0), (712.0, 60.0), (184.0, 32.0)] {
            save(&format!("lane-{w}x{h}@2x.png"), &lane(w, h, 2.0));
        }
        save("hairline-512.png", &hairline(512));
        for px in [16, 20, 24, 32, 36, 40] {
            for (name, corner, done) in [("plain", Corner::Pane, false), ("done", Corner::Pane, true), ("dot", Corner::Dot([0x55, 0xce, 0x75]), false), ("cut", Corner::Cut, true)] {
                save(&format!("mark-{name}-{px}.png"), &mark(px, SELECTED, 1.0, done, corner));
                save(&format!("mark-{name}-{px}-dark.png"), &mark(px, [0x14, 0x17, 0x1c], 1.0, done, corner));
            }
        }
    }
}
