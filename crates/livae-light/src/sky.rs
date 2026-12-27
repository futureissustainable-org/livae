//! Where the sun or the moon stands, what the air and the clouds do to its light, and what season the tree is in;
//! then where the window's light falls on a panel.

use std::f64::consts::{PI, TAU};

use crate::tree::{BEARING, WALL, WALL_X};

const RAD: f64 = PI / 180.0;
/// Livae's sky is Bucharest's.
const LATITUDE: f64 = 44.43 * RAD;
const LONGITUDE: f64 = 26.10;

/// A run goes from sunrise to nightfall in any season: its sun takes the path of 20.09, by Romania's summer time.
pub const LONG_DAY: (f64, f64) = (263.0, 3.0);
/// After dark the window never goes black: with the moon down or thin, it has the light of a half moon this high
/// (degrees).
const MOON: (f64, f64) = (16.0, 0.5);

/// One moment of the light on a panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    pub year: i32,
    /// 1 to 366: the tree's season and the moon's phase.
    pub day: u32,
    /// The day whose path the sun takes: this one, or `LONG_DAY`.
    pub sun: f64,
    /// The local hour, 0 to 24, and how many hours the clock is ahead of UTC.
    pub hour: f64,
    pub utc: f64,
    /// Clouds: 0 clear, 1 closed.
    pub cover: f64,
    /// Hours the light is behind the clock: while it is, it is out of focus and stands further right.
    pub lag: f64,
    /// How much of the light is in: 0 dark, 1 all of it.
    pub glow: f64,
    pub wind: f64,
    /// Seconds, for the wind.
    pub time: f64,
}

impl Default for Moment {
    fn default() -> Self {
        Self { year: 2026, day: 263, sun: 263.0, hour: 17.0, utc: 3.0, cover: 0.16, lag: 0.0, glow: 1.0, wind: 0.0, time: 3.0 }
    }
}

/// Which panel the light falls on: how wide the design drew it, how high its light reaches as a share of that, and
/// where its fade begins and how long it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pane {
    Evening,
    Nudge,
}

impl Pane {
    fn drawn(self) -> f64 {
        match self {
            Pane::Evening => 608.0,
            Pane::Nudge => 640.0,
        }
    }

    /// The wall the light is worked out on, in points: higher than what is drawn, since the fade has let go of the
    /// rest.
    fn wall(self) -> f64 {
        match self {
            Pane::Evening => 556.0,
            Pane::Nudge => 312.0,
        }
    }

    /// Where the fade starts on the left and on the right, how long it is, and from where across it hangs lower.
    fn melt(self, width: f64) -> [f64; 4] {
        let q = width / self.drawn();
        let [a, b, c, d] = match self {
            Pane::Evening => [52.5, 118.0, 79.5, 0.315],
            Pane::Nudge => [60.5, 131.5, 89.0, 0.41],
        };
        [a * q, b * q, c * q, d]
    }

    /// How far down a panel `width` points wide any light reaches: what is drawn.
    pub fn height(self, width: f64) -> f64 {
        let m = self.melt(width);
        (m[1] + 3.1 * m[2]).ceil()
    }
}

fn clamp01(x: f64) -> f64 {
    x.clamp(0.0, 1.0)
}

fn smooth(a: f64, b: f64, x: f64) -> f64 {
    let t = clamp01((x - a) / (b - a));
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn times(a: [f64; 3], k: f64) -> [f64; 3] {
    a.map(|v| v * k)
}

fn most(a: [f64; 3]) -> f64 {
    a.into_iter().fold(f64::MIN, f64::max)
}

/// Days from 01.01.1970 to 01.01 of `year`.
fn days_to(year: i32) -> i64 {
    let y = year as i64 - 1;
    y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) - 719_162
}

/// The light itself, before a panel is chosen.
struct Light {
    /// Towards it.
    toward: [f64; 3],
    sun: [f64; 3],
    sky: [f64; 3],
    ambient: [f64; 3],
    /// The disc's and its aureole's half width (tangent), and the aureole's share.
    core: f64,
    aureole: f64,
    share: f64,
    exposure: f64,
    /// Leaves on the tree, and what light comes through one.
    leaves: f64,
    leaf: [f64; 3],
    /// The sun's height in degrees.
    height: f64,
}

fn light(m: &Moment, day: f64, hour: f64) -> Light {
    let b = TAU * (m.sun - 81.0) / 364.0;
    let equation = 9.87 * (2.0 * b).sin() - 7.53 * b.cos() - 1.5 * b.sin();
    let tilt = -23.44 * (TAU * (m.sun + 10.0) / 365.0).cos() * RAD;
    // Outside Romania's hours the sky keeps the same latitude and the zone's own noon.
    let ahead = if (2.0..=3.0).contains(&m.utc) { LONGITUDE / 15.0 - m.utc + equation / 60.0 } else { 0.0 };
    let turn = ((hour + ahead) - 12.0) * 15.0 * RAD;
    let height = |d: f64, a: f64| (LATITUDE.sin() * d.sin() + LATITUDE.cos() * d.cos() * a.cos()).asin() / RAD;
    let el = height(tilt, turn);
    // The moon, from the new moon of 06.01.2000, 18:14 UTC.
    let days = days_to(m.year) as f64 + day - 1.0 + (hour - m.utc) / 24.0 - (days_to(2000) as f64 + 5.0 + (18.0 + 14.0 / 60.0) / 24.0);
    let phase = (days / 29.53059).rem_euclid(1.0);
    let moon_turn = turn - TAU * phase;
    let moon = height(tilt * (TAU * phase).cos(), moon_turn).max(MOON.0);
    let lit = ((1.0 - (TAU * phase).cos()) / 2.0).max(MOON.1);

    let c = m.cover;
    let daylight = smooth(-6.0, 6.0, el);
    let twilight = smooth(-14.0, -3.0, el) * (1.0 - smooth(0.0, 8.0, el));
    // What lights the window: its height, colour, strength and haze.
    let (at, colour, strength, haze) = if el > -1.0 {
        let e = el.max(0.3);
        let air = 1.0 / ((e * RAD).sin() + 0.50572 * (e + 6.07995).powf(-1.6364));
        let hazy = 1.0 + 0.6 * smooth(20.0, 0.0, el);
        let through = [0.0619 + 0.19 * hazy + 0.02, 0.0937 + 0.218 * hazy + 0.035, 0.1833 + 0.271 * hazy + 0.005].map(|t: f64| (-t * air).exp());
        let top = most(through);
        (el, [through[0] / top, through[1] / top * 0.95, through[2] / top * 0.86], top.powf(0.3) * smooth(-1.0, 5.0, el), smooth(25.0, 2.0, el))
    } else {
        (moon, [0.6, 0.73, 1.0], (0.07 + 0.2 * lit) * smooth(-1.0, -8.0, el), 0.2)
    };
    let mut sky = mix(mix([0.3, 0.4, 0.8], [0.4, 0.6, 1.0], daylight), [0.78, 0.5, 0.72], twilight * 0.7);
    sky = mix(sky, [0.82, 0.86, 0.95], c * 0.75);
    let bright = daylight * (0.5 + 0.08 * c) + twilight * 0.3 + (1.0 - daylight) * 0.03;
    let autumn = smooth(255.0, 300.0, day);
    let disc = (0.2665 * RAD).tan();
    let warm = smooth(-11.0, 5.0, el);
    // Thin cloud spreads the light most.
    let thin = 4.0 * c * (1.0 - c);
    // The light always comes from the right, never flat; only the opening swings it, by the hours it is behind.
    let e = (6.0 + 28.0 * (1.0 - (-at.max(0.0) / 28.0).exp())) * RAD;
    let bearing = BEARING + 0.19 * m.lag;
    let sun = times(colour, strength * (1.0 - c).powf(1.4));
    let sky = times(sky, bright);
    Light {
        toward: [e.cos() * bearing.cos(), e.sin(), e.cos() * bearing.sin()],
        sun,
        sky,
        ambient: std::array::from_fn(|i| (sky[i] + sun[i]) * 0.012),
        core: disc,
        aureole: disc * (7.0 + 20.0 * thin + 5.0 * haze),
        share: (0.06 + 0.1 * haze + 0.5 * thin + 0.3 * c).clamp(0.0, 0.9),
        exposure: 0.5 + warm * ((1.05 / (0.4 + if el > -1.0 { most(sun) } else { 0.0 })).min(1.15) - 0.5),
        leaves: smooth(95.0, 135.0, day) * (1.0 - smooth(285.0, 320.0, day)),
        leaf: mix([0.05, 0.13, 0.02], [0.3, 0.16, 0.03], autumn),
        height: el,
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(a: [f64; 3]) -> [f64; 3] {
    times(a, 1.0 / dot(a, a).sqrt())
}

/// How finely a frame is drawn: pixels a point, the light's own pixels a point, rays a pixel, and whether the light
/// is averaged over its neighbours (a moving frame has few rays, and without it they show as a weave).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grade {
    pub scale: f64,
    pub light: f64,
    pub rays: f64,
    pub soft: bool,
}

impl Grade {
    pub fn still(scale: f64) -> Self {
        Self { scale: scale.clamp(1.0, 3.0), light: 1.25, rays: 72.0, soft: false }
    }

    /// `slow`: 0 for a quick graphics card, up to 2.
    pub fn moving(scale: f64, slow: usize) -> Self {
        let k = [1.0, 0.8, 0.6][slow.min(2)];
        Self { scale: scale.clamp(1.0, 2.0), light: 0.85 * k, rays: 40.0 * k, soft: true }
    }
}

/// Everything the shaders are told, in the order of `U` in `window.wgsl`.
pub const UNIFORMS: usize = 19 * 4;

/// A frame's sizes in pixels: the picture and the light behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sizes {
    pub out: (u32, u32),
    pub light: (u32, u32),
}

pub fn sizes(pane: Pane, width: f64, g: &Grade) -> Sizes {
    let h = pane.height(width);
    let px = |v: f64, k: f64| (v * k).round().max(1.0) as u32;
    Sizes { out: (px(width, g.scale), px(h, g.scale)), light: (px(width, g.light), px(h, g.light)) }
}

/// The light of `m` on `pane`, `width` points wide. `tree`: the corners of the box the tree stands in.
pub fn uniforms(pane: Pane, width: f64, m: &Moment, g: &Grade, tree: ([f32; 3], [f32; 3])) -> [f32; UNIFORMS] {
    let (mut day, mut hour) = (m.day as f64, m.hour.rem_euclid(24.0) - m.lag);
    if hour < 0.0 {
        hour += 24.0;
        day = (day + 363.0).rem_euclid(365.0) + 1.0;
    }
    let mut l = light(m, day, hour);
    for v in [&mut l.sun, &mut l.sky, &mut l.ambient] {
        *v = times(*v, m.glow);
    }
    l.core *= 1.0 + 5.0 * m.lag;
    l.aureole = l.aureole.max(l.core * 1.7);
    // The window keeps its place for where the light is going, not for where it still is.
    let settled = light(&Moment { lag: 0.0, ..*m }, m.day as f64, m.hour.rem_euclid(24.0)).toward;

    let (wide, high) = (width, pane.wall());
    let q = wide / pane.drawn();
    let metre = 1.5 / 608.0 / q;
    let per = 1.0 / (BEARING.tan() * metre);
    let right = wide + if pane == Pane::Nudge { 330.0 } else { 324.0 } * q;
    let left = wide * 0.16;
    let centre = (high - 52.0 * q) * metre + 0.82 * settled[1] / settled[2];
    let win = [0.34, (right + 110.0 * q - left) / per, centre - 0.725, centre + 0.715];
    let (wm, hm) = (wide * metre, high * metre);
    let ox = WALL_X - right * metre - 0.63 * m.lag;
    let moon = 1.0 - smooth(-11.0, 3.0, l.height);

    // The tree and the wall as the light sees them.
    let s = l.toward;
    let e1 = norm(cross(s, [0.0, 1.0, 0.0]));
    let e2 = cross(s, e1);
    let spread = l.core.max(l.aureole) + 0.003;
    let (mut lo, mut hi, mut wall) = ([f64::MAX; 2], [f64::MIN; 2], f64::MAX);
    for p in [[ox, 0.0, 0.0], [ox + wm, 0.0, 0.0], [ox + wm, hm, 0.0], [ox, hm, 0.0]] {
        for (k, v) in [dot(p, e1), dot(p, e2)].into_iter().enumerate() {
            (lo[k], hi[k]) = (lo[k].min(v), hi[k].max(v));
        }
        wall = wall.min(dot(p, s));
    }
    let (mut near, mut far) = (f64::MAX, f64::MIN);
    for i in 0..8 {
        let corner: [f64; 3] = std::array::from_fn(|k| if i >> k & 1 == 1 { tree.1[k] } else { tree.0[k] } as f64);
        let d = dot(corner, s);
        (near, far) = (near.min(d), far.max(d));
    }
    let (near, far) = (near - 0.25, far + 0.25);
    let margin = ((far - wall) * spread).min(0.9) + 0.06;
    let hue = if l.sun.iter().any(|v| *v > 0.0) { l.sun } else { l.sky };
    let top = most(hue).max(1e-4);

    let z = sizes(pane, width, g);
    let melt = pane.melt(width);
    let v3 = |a: [f64; 3], w: f64| [a[0], a[1], a[2], w];
    let rows: [[f64; 4]; UNIFORMS / 4] = [
        v3(s, 0.0),
        v3(e1, 0.0),
        v3(e2, 0.0),
        [lo[0] - margin, lo[1] - margin, 1.0 / (hi[0] - lo[0] + 2.0 * margin), 1.0 / (hi[1] - lo[1] + 2.0 * margin)],
        [near, far - near, crate::gpu::TILE as f64, 0.0],
        [m.time, m.wind, l.leaves, g.rays],
        v3(l.leaf, 0.0),
        v3(l.sun, 0.0),
        v3(l.sky, 1.5),
        v3(l.ambient, 0.0),
        [l.core, l.aureole, l.share, 0.0],
        [wm, ox, hm, 0.0],
        win,
        [z.light.0 as f64, z.light.1 as f64, high * g.light, 0.0],
        [z.out.0 as f64, z.out.1 as f64, high * g.scale, g.scale],
        [l.exposure, 0.98 + 1.4 * moon, 2.6 + 2.0 * moon, 0.64],
        melt,
        v3(hue.map(|v| 1.0 + 0.62 * (1.0 - v / top)), 0.0),
        [if g.soft { 1.0 } else { 0.0 }, 22.72, WALL_X, WALL],
    ];
    let mut out = [0.0; UNIFORMS];
    for (to, from) in out.iter_mut().zip(rows.iter().flatten()) {
        *to = *from as f32;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: f64) -> Light {
        let m = Moment { hour, ..Moment::default() };
        light(&m, 263.0, hour)
    }

    #[test]
    fn the_sun_rises_stands_and_sets_over_bucharest() {
        // 20.09: up about 07:00, highest about 13:15, down about 19:15 (summer time).
        assert!(at(6.5).height < 0.0 && at(7.6).height > 0.0);
        assert!(at(19.0).height > 0.0 && at(19.8).height < 0.0);
        let noon = at(13.2).height;
        assert!((45.0..48.0).contains(&noon) && noon > at(12.0).height && noon > at(14.5).height, "{noon}");
    }

    #[test]
    fn no_evening_is_dark() {
        for day in 1..=365 {
            for hour in [18.0, 20.0, 21.5, 23.75, 1.0] {
                let m = Moment { day, sun: day as f64, hour, utc: 2.0, ..Moment::default() };
                let l = light(&m, day as f64, hour);
                assert!(l.height > -8.0 || most(l.sun) > 0.13, "{day} at {hour}: {:?}", l.sun);
            }
        }
    }

    #[test]
    fn the_days_are_counted_right() {
        assert_eq!(days_to(1970), 0);
        assert_eq!(days_to(2000), 10957);
        assert_eq!(days_to(2027), 20819);
    }

    #[test]
    fn nothing_told_to_the_shaders_is_ever_broken() {
        for pane in [Pane::Evening, Pane::Nudge] {
            for day in (1..=366).step_by(5) {
                for hour in 0..48 {
                    for (cover, lag) in [(0.0, 0.0), (1.0, 0.0), (0.46, 1.0)] {
                        let m = Moment { day, hour: hour as f64 / 2.0, cover, lag, utc: 2.0, ..Moment::default() };
                        let u = uniforms(pane, 520.0, &m, &Grade::still(1.5), ([-1.0; 3], [12.0; 3]));
                        assert!(u.iter().all(|v| v.is_finite()), "{pane:?} {m:?}");
                    }
                }
            }
        }
    }
}
