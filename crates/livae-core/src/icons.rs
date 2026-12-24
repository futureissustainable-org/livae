//! Livae's icons: Lucide (https://lucide.dev, ISC licence, see `THIRD_PARTY_LUCIDE_LICENSE.md`), the pack T3 Code
//! uses, so the Mac, the PC and T3 show the same marks (Mateus, 04.11.2026). Only the icons Livae shows are vendored,
//! unchanged, in `assets/lucide`: a 24 grid, stroke 2, round caps and joins.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::paint::{self, Image};

macro_rules! icons {
    ($($icon:ident => $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon {
            $($icon),*
        }

        impl Icon {
            pub const ALL: &'static [Icon] = &[$(Icon::$icon),*];

            /// Lucide's name for it ("notebook-pen").
            pub fn name(self) -> &'static str {
                match self {
                    $(Icon::$icon => $file),*
                }
            }

            fn svg(self) -> &'static str {
                match self {
                    $(Icon::$icon => include_str!(concat!("../../../assets/lucide/", $file, ".svg"))),*
                }
            }
        }
    };
}

icons! {
    Activity => "activity",
    AppWindow => "app-window",
    Atom => "atom",
    Book => "book",
    Calculator => "calculator",
    Calendar => "calendar",
    Check => "check",
    ChevronDown => "chevron-down",
    ChevronLeft => "chevron-left",
    ChevronUp => "chevron-up",
    Clipboard => "clipboard",
    Coffee => "coffee",
    Cpu => "cpu",
    Crosshair => "crosshair",
    Delete => "delete",
    Download => "download",
    Factory => "factory",
    FlaskConical => "flask-conical",
    Folder => "folder",
    Gauge => "gauge",
    Globe => "globe",
    Hand => "hand",
    HeartPulse => "heart-pulse",
    History => "history",
    Landmark => "landmark",
    LayoutGrid => "layout-grid",
    Lightbulb => "lightbulb",
    Link => "link",
    Moon => "moon",
    NotebookPen => "notebook-pen",
    Pause => "pause",
    Pin => "pin",
    Play => "play",
    Power => "power",
    Rocket => "rocket",
    RotateCcw => "rotate-ccw",
    Scale => "scale",
    Scroll => "scroll",
    ScanSearch => "scan-search",
    Search => "search",
    Settings => "settings",
    Ship => "ship",
    Shuffle => "shuffle",
    SlidersVertical => "sliders-vertical",
    TextCursorInput => "text-cursor-input",
    TextQuote => "text-quote",
    Timer => "timer",
    TriangleAlert => "triangle-alert",
    Type => "type",
    Volume2 => "volume-2",
    X => "x",
    Zap => "zap",
}

type MaskCache = HashMap<(Icon, u32), Arc<[u8]>>;

/// Cached alpha coverage mask per `(Icon, px)` so repeated draws and color changes never re-parse or re-rasterize SVGs.
fn alpha_mask(icon: Icon, px: u32) -> Arc<[u8]> {
    static CACHE: OnceLock<Mutex<MaskCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.get(&(icon, px))
    {
        return hit.clone();
    }
    let rendered = paint::render(&icon.svg().replace("currentColor", "#ffffff"), px, px);
    let mask: Arc<[u8]> = rendered.rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect::<Vec<u8>>().into();
    if let Ok(mut guard) = cache.lock() {
        // Bound cache against pathological caller sizes while easily holding every icon at every DPI.
        if guard.len() >= 512 {
            guard.clear();
        }
        guard.insert((icon, px), mask.clone());
    }
    mask
}

/// `icon` drawn `px` pixels square in `color` (a Mac template image only needs its shape: any colour will do).
pub fn icon(icon: Icon, px: u32, color: [u8; 3]) -> Image {
    let px = px.max(1);
    let mask = alpha_mask(icon, px);
    let mut rgba = vec![0u8; mask.len() * 4];
    let (r, g, b) = (color[0] as u16, color[1] as u16, color[2] as u16);
    for (dst, &a) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(mask.iter()) {
        if a == 0 {
            continue;
        }
        if a == 255 {
            dst[0] = color[0];
            dst[1] = color[1];
            dst[2] = color[2];
            dst[3] = 255;
        } else {
            let au = a as u16;
            dst[0] = ((r * au + 127) / 255) as u8;
            dst[1] = ((g * au + 127) / 255) as u8;
            dst[2] = ((b * au + 127) / 255) as u8;
            dst[3] = a;
        }
    }
    Image { w: px, h: px, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_draws_at_16_px_in_its_colour() {
        let amber = [0xff, 0xb3, 0x40];
        for &i in Icon::ALL {
            let img = icon(i, 16, amber);
            assert_eq!((img.w, img.h), (16, 16));
            let px = img.rgba.as_chunks::<4>().0;
            let opaque: Vec<&[u8; 4]> = px.iter().filter(|p| p[3] == 255).collect();
            assert!(px.iter().filter(|p| p[3] > 0).count() > 16, "{} draws nothing", i.name());
            assert!(opaque.iter().all(|p| p[..3] == amber), "{} is not drawn in its colour", i.name());
        }
    }
}
