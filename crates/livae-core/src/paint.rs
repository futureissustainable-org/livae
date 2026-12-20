//! Livae's own painted marks, drawn here once for both apps (Mateus, 04.11.2026): the lit lane under the selected
//! row, the hairline that parts groups, and the cut for the menu-bar mark's dot. Each app shows the bitmap (or, for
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

/// The menu-bar mark's dot (see `needs`): its centre and diameter as parts of the mark's side. It takes the place of
/// the top-right day of the 3 x 3 grid, so the cut around it is that day's own space.
pub const DOT_CENTER: (f32, f32) = (0.83, 0.17);
pub const DOT_SIZE: f32 = 0.28;
pub const DOT_CUT: f32 = 0.17;

/// `mark` (a PNG) with the dot's place cut out, as a PNG; None if it cannot be read.
pub fn mark_with_cut(mark: &[u8]) -> Option<Vec<u8>> {
    let mut p = Pixmap::decode_png(mark).ok()?;
    let side = p.width().min(p.height()) as f32;
    let circle = tiny_skia::PathBuilder::from_circle(DOT_CENTER.0 * p.width() as f32, DOT_CENTER.1 * p.height() as f32, DOT_CUT * side)?;
    let paint = tiny_skia::Paint { blend_mode: tiny_skia::BlendMode::Clear, anti_alias: true, ..Default::default() };
    p.fill_path(&circle, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
    p.encode_png().ok()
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
        let mark = include_bytes!("../../livae-mac/src/menubar.png");
        std::fs::write(dir.join("mark-cut.png"), mark_with_cut(mark).unwrap()).unwrap();
    }
}
