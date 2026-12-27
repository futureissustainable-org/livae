//! The tree outside the window, as real geometry: limbs, branches, twigs and single leaves, grown once from a seed,
//! so its shadows are a tree's. World: x along the wall (m), y up, z out from it; the window is in the side wall.

// The approved tree grew with these turns: a truer one would move its leaves.
#![allow(clippy::approx_constant)]

use std::f64::consts::PI;

/// The side wall the window is in, and how thick it is.
pub const WALL_X: f64 = 2.3;
pub const WALL: f64 = 0.28;
/// The light's bearing.
pub const BEARING: f64 = 35.0 * PI / 180.0;
const WINDOW_Z: f64 = 0.9;

type V = [f64; 3];

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn mul(a: V, k: f64) -> V {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn norm(a: V) -> V {
    let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
    mul(a, 1.0 / if l == 0.0 { 1.0 } else { l })
}

fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn lerp(a: V, b: V, t: f64) -> V {
    add(mul(a, 1.0 - t), mul(b, t))
}

/// Floats of one leaf (base, axis, side, then the sway: its bough's phase, how far out it is, its own phase and
/// number) and of one piece of wood (both ends, both radii, phase, how far out each end is).
pub const LEAF: usize = 13;
pub const WOOD: usize = 11;

pub struct Tree {
    pub leaves: Vec<f32>,
    pub wood: Vec<f32>,
    /// The corners of the box all of it stands in.
    pub min: [f32; 3],
    pub max: [f32; 3],
}

struct Grower {
    seed: u32,
    leaves: Vec<f32>,
    wood: Vec<f32>,
    /// Leaves right outside the glass are larger: these are the ones you can read.
    near: f64,
    /// Growing the crown beside the light's corridor, for the hours when its bearing swings.
    beside: bool,
}

impl Grower {
    fn r(&mut self) -> f64 {
        self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.seed as f64 / 4_294_967_296.0
    }

    fn rs(&mut self) -> f64 {
        self.r() * 2.0 - 1.0
    }

    /// Only what the light can pass through on its way to the window matters.
    fn inside(&self, p: V, m: f64) -> bool {
        let (ax, lt) = axes();
        let (dx, dz) = (p[0] - (WALL_X + WALL), p[2] - WINDOW_Z);
        let (a, l) = (dx * ax[0] + dz * ax[2], dx * lt[0] + dz * lt[2]);
        let high = p[1] > 0.3 - m && p[1] < 11.6 + m;
        if self.beside { a > 0.3 - m && a < 12.0 + m && l > 0.95 && l < 0.95 + a * 0.42 + m && high } else { a > 0.3 - m && a < 12.6 + m && l.abs() < 0.95 + m && high }
    }

    #[allow(clippy::too_many_arguments)] // where, which way, which side, how it sways, how large
    fn leaf(&mut self, pos: V, dir: V, u: V, sign: f64, phase: f64, out: f64, big: f64) {
        if !self.inside(pos, 0.0) {
            return;
        }
        let bend = [self.rs() * 0.25, -0.22 + self.rs() * 0.2, self.rs() * 0.25];
        let axis = norm(add(add(mul(dir, 0.4), mul(u, sign * 0.8)), bend));
        let face = norm([self.rs() * 0.6, 1.0, self.rs() * 0.6]);
        let side = norm(cross(face, axis));
        let long = (0.06 + self.r() * 0.05) * big * self.near;
        let wide = long * (0.5 + self.r() * 0.14);
        let (own, number) = (self.r() * 6.2832, self.r());
        self.leaves.extend(pos.into_iter().chain(mul(axis, long)).chain(mul(side, wide)).chain([phase, out, own, number]).map(|v| v as f32));
    }

    #[allow(clippy::too_many_arguments)] // where, which way, how long and thick, which level, how it sways
    fn grow(&mut self, p: V, d: V, length: f64, radius: f64, level: usize, phase: f64, flex: f64) {
        let n = if level < 2 { 7 } else { 5 };
        let nf = n as f64;
        let (mut q, mut dir) = (p, d);
        for i in 0..n {
            let f = i as f64;
            dir = norm(add(dir, [self.rs() * 0.24, self.rs() * 0.2 + if level == 0 { 0.05 } else { -0.06 }, self.rs() * 0.24]));
            let q2 = add(q, mul(dir, length / nf));
            let (r0, r1) = (radius * (1.0 - f / nf * 0.5), radius * (1.0 - (f + 1.0) / nf * 0.5));
            let (f0, f1) = (flex + f / nf * 0.28, flex + (f + 1.0) / nf * 0.28);
            if self.inside(q, 0.1) || self.inside(q2, 0.1) {
                self.wood.extend(q.into_iter().chain(q2).chain([r0, r1, phase, f0, f1]).map(|v| v as f32));
            }
            let any = [self.rs(), self.rs(), self.rs()];
            let u = norm(cross(dir, any));
            if level >= 2 {
                let m = (length / nf / 0.062).round().max(1.0) as usize;
                for j in 0..m {
                    let sign = if (i * m + j) % 2 == 1 { 1.0 } else { -1.0 };
                    self.leaf(lerp(q, q2, (j as f64 + 0.5) / m as f64), dir, u, sign, phase, f1, 1.0);
                }
            }
            if level < 3 && i >= 1 {
                let kids = if level == 0 { 1 + (self.r() < 0.35) as usize } else { (self.r() < 0.62) as usize };
                for _ in 0..kids {
                    let any = [self.rs(), self.rs(), self.rs()];
                    let v = norm(cross(dir, any));
                    let way = norm(add(mul(dir, 0.5 + self.r() * 0.3), mul(v, 0.8)));
                    let long = length * (0.48 + self.r() * 0.22);
                    let thick = (r1 * 0.55).min([0.016, 0.0055, 0.0022][level] * (0.8 + self.r() * 0.5));
                    self.grow(q2, way, long, thick, level + 1, phase, f1);
                }
            }
            q = q2;
        }
        if level >= 2 {
            for j in 0..3 {
                let any = [self.rs(), self.rs(), self.rs()];
                let u = norm(cross(dir, any));
                self.leaf(q, dir, u, if j % 2 == 1 { 1.0 } else { -1.0 }, phase, flex + 0.3, 1.1);
            }
        }
    }
}

/// Along the light, and across it.
fn axes() -> (V, V) {
    ([BEARING.cos(), 0.0, BEARING.sin()], [-BEARING.sin(), 0.0, BEARING.cos()])
}

/// `a` metres out from the window along the light, `h` up, `l` across.
fn place(a: f64, h: f64, l: f64) -> V {
    let (ax, lt) = axes();
    [WALL_X + WALL + a * ax[0] + l * lt[0], h, WINDOW_Z + a * ax[2] + l * lt[2]]
}

impl Tree {
    pub fn grown() -> Self {
        let mut g = Grower { seed: 7, leaves: Vec::new(), wood: Vec::new(), near: 1.0, beside: false };
        for i in 0..30 {
            let big = i < 7;
            let start = place(2.2 + g.r() * 10.4, 0.4 + g.r() * 11.0, g.rs() * if big { 2.4 } else { 1.7 });
            let dir = norm([g.rs(), g.rs() * 0.4 + 0.12, g.rs()]);
            let long = if big { 3.2 + g.r() * 1.6 } else { 1.4 + g.r() * 1.2 };
            let thick = if big { 0.05 + g.r() * 0.045 } else { 0.018 + g.r() * 0.014 };
            let phase = g.r() * 6.2832;
            g.grow(start, dir, long, thick, 0, phase, 0.0);
        }
        g.near = 1.45;
        for i in 0..5 {
            let odd = i % 2 == 1;
            let side = if odd { 1.0 } else { -1.0 };
            let start = place(0.45 + g.r() * 1.5, 0.9 + g.r() * 2.6, side * (0.7 + g.r() * 0.7));
            let dir = norm([g.rs() * 0.5, -0.05 + g.rs() * 0.3, if odd { -0.9 } else { 0.9 }]);
            let way = norm(add(mul(axes().1, if odd { -1.0 } else { 1.0 }), mul(dir, 0.6)));
            let (long, thick, phase) = (1.3 + g.r() * 0.7, 0.012 + g.r() * 0.006, g.r() * 6.2832);
            g.grow(start, way, long, thick, 1, phase, 0.25);
        }
        (g.near, g.beside) = (1.0, true);
        for _ in 0..26 {
            let a = 1.6 + g.r() * 10.0;
            let start = place(a, 0.4 + g.r() * 11.0, 0.9 + g.r() * (a * 0.42 + 0.4));
            let dir = norm([g.rs(), g.rs() * 0.4 + 0.12, g.rs()]);
            let (long, thick, phase) = (1.4 + g.r() * 1.5, 0.018 + g.r() * 0.016, g.r() * 6.2832);
            g.grow(start, dir, long, thick, 0, phase, 0.0);
        }
        let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
        let points = g.leaves.chunks(LEAF).map(|l| &l[..3]).chain(g.wood.chunks(WOOD).flat_map(|w| [&w[..3], &w[3..6]]));
        for p in points {
            for k in 0..3 {
                (min[k], max[k]) = (min[k].min(p[k]), max[k].max(p[k]));
            }
        }
        Self { leaves: g.leaves, wood: g.wood, min, max }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_tree_grows_every_time() {
        let t = Tree::grown();
        let (leaves, wood) = (t.leaves.len() / LEAF, t.wood.len() / WOOD);
        // The approved design's tree (24.12.2026), leaf for leaf.
        assert_eq!((leaves, wood), super::super::APPROVED_TREE);
        assert_eq!(t.leaves, Tree::grown().leaves);
        assert!(t.leaves.iter().chain(&t.wood).all(|v| v.is_finite()));
    }
}
