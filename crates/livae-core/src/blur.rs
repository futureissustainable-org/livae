//! The Windows panel glass in plain pixels: a screen copy shrunk `SCALE` times, box-blurred three times (close to a
//! Gaussian of `SIGMA_DIP`) and dimmed; and that blur stretched back to full size under a black wash. Pixels are
//! BGRA, top row first; alpha comes out 255.

/// The blur works on a copy this many times smaller in each direction.
pub const SCALE: usize = 4;
/// About the Gaussian sigma of the blur, in DIPs.
pub const SIGMA_DIP: f32 = 18.0;

/// A blurred picture at 1/SCALE size.
pub struct Small {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

/// `data` (`w` x `h`, at `scale` pixels per DIP) shrunk SCALE times, blurred and dimmed to `dim` (1 keeps it as
/// bright).
pub fn blur(data: &[u8], w: usize, h: usize, scale: f32, dim: f32) -> Small {
    let k = SCALE;
    let (sw, sh) = (w.div_ceil(k), h.div_ceil(k));
    if sw == 0 || sh == 0 || data.len() < w * h * 4 {
        return Small { w: 0, h: 0, px: Vec::new() };
    }
    // Shrink row-by-row in linear memory order (L1-friendly): average each k x k block.
    const _: () = assert!(SCALE == 4);
    let mut a = vec![[0f32; 3]; sw * sh];
    let mut row_acc = vec![[0u32; 3]; sw];
    let full_blocks = w / k;
    let rem_cols = w % k;
    for sy in 0..sh {
        row_acc.fill([0u32; 3]);
        let y0 = sy * k;
        let y1 = (y0 + k).min(h);
        let row_cnt = (y1 - y0) as f32;
        for yy in y0..y1 {
            let line = &data[yy * w * 4..(yy + 1) * w * 4];
            let chunks = line.as_chunks::<4>().0;
            for (sx, dst) in row_acc[..full_blocks].iter_mut().enumerate() {
                let base = sx * k;
                let s = &chunks[base..base + k];
                dst[0] += s[0][0] as u32 + s[1][0] as u32 + s[2][0] as u32 + s[3][0] as u32;
                dst[1] += s[0][1] as u32 + s[1][1] as u32 + s[2][1] as u32 + s[3][1] as u32;
                dst[2] += s[0][2] as u32 + s[1][2] as u32 + s[2][2] as u32 + s[3][2] as u32;
            }
            if rem_cols > 0 {
                let dst = &mut row_acc[full_blocks];
                for p in &chunks[full_blocks * k..] {
                    dst[0] += p[0] as u32;
                    dst[1] += p[1] as u32;
                    dst[2] += p[2] as u32;
                }
            }
        }
        let inv_full = 1.0 / (row_cnt * k as f32).max(1.0);
        let out_row = &mut a[sy * sw..(sy + 1) * sw];
        for (dst, src) in out_row[..full_blocks].iter_mut().zip(&row_acc[..full_blocks]) {
            *dst = [src[0] as f32 * inv_full, src[1] as f32 * inv_full, src[2] as f32 * inv_full];
        }
        if rem_cols > 0 {
            let inv_rem = 1.0 / (row_cnt * rem_cols as f32).max(1.0);
            let src = row_acc[full_blocks];
            out_row[full_blocks] = [src[0] as f32 * inv_rem, src[1] as f32 * inv_rem, src[2] as f32 * inv_rem];
        }
    }
    // Three box blurs approach a Gaussian; sigma of three passes of radius r is about 1.12 r.
    let r = ((SIGMA_DIP * scale / k as f32) / 1.12).round().max(1.0) as usize;
    let mut b = vec![[0f32; 3]; a.len()];
    let mut acc = vec![[0f32; 3]; sw];
    for _ in 0..3 {
        box_rows(&a, &mut b, sw, r);
        box_columns(&b, &mut a, sw, sh, r, &mut acc);
    }
    let mut px = Vec::with_capacity(a.len() * 4);
    for p in &a {
        px.extend_from_slice(&[(p[0] * dim) as u8, (p[1] * dim) as u8, (p[2] * dim) as u8, 255]);
    }
    Small { w: sw, h: sh, px }
}

/// One box-blur pass along each row, edges clamped.
fn box_rows(src: &[[f32; 3]], out: &mut [[f32; 3]], w: usize, r: usize) {
    let inv = 1.0 / (2 * r + 1) as f32;
    let mid_end = w.saturating_sub(r + 1);
    for (s, o) in src.chunks_exact(w).zip(out.chunks_exact_mut(w)) {
        let mut acc = [0f32; 3];
        for i in 0..=2 * r {
            let p = s[i.saturating_sub(r).min(w - 1)];
            acc[0] += p[0];
            acc[1] += p[1];
            acc[2] += p[2];
        }
        if r < mid_end {
            for i in 0..r {
                o[i] = [acc[0] * inv, acc[1] * inv, acc[2] * inv];
                let add = s[i + r + 1];
                let sub = s[0];
                acc[0] += add[0] - sub[0];
                acc[1] += add[1] - sub[1];
                acc[2] += add[2] - sub[2];
            }
            for i in r..mid_end {
                o[i] = [acc[0] * inv, acc[1] * inv, acc[2] * inv];
                let add = s[i + r + 1];
                let sub = s[i - r];
                acc[0] += add[0] - sub[0];
                acc[1] += add[1] - sub[1];
                acc[2] += add[2] - sub[2];
            }
            for i in mid_end..w {
                o[i] = [acc[0] * inv, acc[1] * inv, acc[2] * inv];
                let add = s[(i + r + 1).min(w - 1)];
                let sub = s[i.saturating_sub(r)];
                acc[0] += add[0] - sub[0];
                acc[1] += add[1] - sub[1];
                acc[2] += add[2] - sub[2];
            }
        } else {
            for i in 0..w {
                o[i] = [acc[0] * inv, acc[1] * inv, acc[2] * inv];
                let add = s[(i + r + 1).min(w - 1)];
                let sub = s[i.saturating_sub(r)];
                acc[0] += add[0] - sub[0];
                acc[1] += add[1] - sub[1];
                acc[2] += add[2] - sub[2];
            }
        }
    }
}

/// One box-blur pass down each column, edges clamped. It walks row by row with one running sum per column, so
/// memory is read in order; each column's sums are the same as walking it alone.
fn box_columns(src: &[[f32; 3]], out: &mut [[f32; 3]], w: usize, h: usize, r: usize, acc: &mut [[f32; 3]]) {
    let inv = 1.0 / (2 * r + 1) as f32;
    let row = |y: usize| &src[y * w..(y + 1) * w];
    acc.fill([0f32; 3]);
    for i in 0..=2 * r {
        for (a, p) in acc.iter_mut().zip(row(i.saturating_sub(r).min(h - 1))) {
            a[0] += p[0];
            a[1] += p[1];
            a[2] += p[2];
        }
    }
    for i in 0..h {
        let add_row = row((i + r + 1).min(h - 1));
        let sub_row = row(i.saturating_sub(r));
        let out_row = &mut out[i * w..(i + 1) * w];
        for (((o, a), add), sub) in out_row.iter_mut().zip(acc.iter_mut()).zip(add_row).zip(sub_row) {
            *o = [a[0] * inv, a[1] * inv, a[2] * inv];
            a[0] += add[0] - sub[0];
            a[1] += add[1] - sub[1];
            a[2] += add[2] - sub[2];
        }
    }
}

impl Small {
    /// The blur back at `w` x `h` pixels (bilinear), under `wash` black, as BGRA with alpha 255.
    pub fn full_size(&self, w: usize, h: usize, wash: f32) -> Vec<u8> {
        let mut out = vec![0u8; w * h * 4];
        if self.w == 0 || self.h == 0 || w == 0 || h == 0 {
            return out;
        }
        let keep = 1.0 - wash.clamp(0.0, 1.0);
        let (fx, fy) = (self.w as f32 / w as f32, self.h as f32 / h as f32);
        // Fixed-point 8-bit weights (0..=256) let both horizontal and vertical bilinear runs stay in fast integer ops.
        let taps: Vec<(usize, usize, u32)> = (0..w)
            .map(|x| {
                let sx = ((x as f32 + 0.5) * fx - 0.5).clamp(0.0, (self.w - 1) as f32);
                let x0 = sx as usize;
                let t = (sx.fract() * 256.0).round() as u32;
                (x0 * 4, (x0 + 1).min(self.w - 1) * 4, t)
            })
            .collect();
        // A source row stretched across the output width (pre-scaled by 256); consecutive output rows reuse the same two.
        let stretch = |y: usize, line: &mut Vec<[u16; 3]>| {
            let src = &self.px[y * self.w * 4..(y + 1) * self.w * 4];
            line.clear();
            for &(a, b, t) in &taps {
                let inv_t = 256 - t;
                line.push([
                    (src[a] as u32 * inv_t + src[b] as u32 * t) as u16,
                    (src[a + 1] as u32 * inv_t + src[b + 1] as u32 * t) as u16,
                    (src[a + 2] as u32 * inv_t + src[b + 2] as u32 * t) as u16,
                ]);
            }
        };
        let (mut top, mut bottom) = (Vec::with_capacity(w), Vec::with_capacity(w));
        let mut have = (usize::MAX, usize::MAX);
        // keep_q in 0..=256 so final shift is >> 24 (8 bits x-interp + 8 bits y-interp + 8 bits wash).
        let keep_q = (keep * 256.0).round() as u32;
        for (y, o) in out.chunks_exact_mut(w * 4).enumerate() {
            let sy = ((y as f32 + 0.5) * fy - 0.5).clamp(0.0, (self.h - 1) as f32);
            let y0 = sy as usize;
            let y1 = (y0 + 1).min(self.h - 1);
            let ty = (sy.fract() * 256.0).round() as u32;
            let inv_ty = 256 - ty;
            if have != (y0, y1) {
                if have.1 == y0 {
                    std::mem::swap(&mut top, &mut bottom);
                    if y1 == y0 {
                        bottom.clone_from(&top);
                    } else {
                        stretch(y1, &mut bottom);
                    }
                } else {
                    stretch(y0, &mut top);
                    if y1 == y0 {
                        bottom.clone_from(&top);
                    } else {
                        stretch(y1, &mut bottom);
                    }
                }
                have = (y0, y1);
            }
            let wt = inv_ty * keep_q; // wt + wb == 256 * keep_q <= 65536; t * wt + b * wb <= 65280 * 65536 < u32::MAX
            let wb = ty * keep_q;
            for ((p, t), b) in o.as_chunks_mut::<4>().0.iter_mut().zip(&top).zip(&bottom) {
                p[0] = ((t[0] as u32 * wt + b[0] as u32 * wb) >> 24) as u8;
                p[1] = ((t[1] as u32 * wt + b[1] as u32 * wb) >> 24) as u8;
                p[2] = ((t[2] as u32 * wt + b[2] as u32 * wb) >> 24) as u8;
                p[3] = 255;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_picture_stays_flat_and_dims() {
        let (w, h) = (37, 23);
        let data: Vec<u8> = (0..w * h).flat_map(|_| [200, 100, 50, 0]).collect();
        let s = blur(&data, w, h, 1.0, 0.5);
        assert_eq!((s.w, s.h), (10, 6));
        assert!(s.px.as_chunks::<4>().0.iter().all(|p| *p == [100, 50, 25, 255]));
        let full = s.full_size(w, h, 0.5);
        assert_eq!(full.len(), w * h * 4);
        assert!(full.as_chunks::<4>().0.iter().all(|p| *p == [50, 25, 12, 255]));
        assert!(blur(&[], 0, 0, 1.0, 1.0).full_size(4, 4, 0.0).iter().all(|&v| v == 0));
    }

    #[test]
    fn gradient_picture_matches_reference_within_one_lsb() {
        fn ref_blur(data: &[u8], w: usize, h: usize, scale: f32, dim: f32) -> (usize, usize, Vec<u8>) {
            let k = SCALE;
            let (sw, sh) = (w.div_ceil(k), h.div_ceil(k));
            let mut a = vec![[0f64; 3]; sw * sh];
            for sy in 0..sh {
                for sx in 0..sw {
                    let (mut sum, mut n) = ([0f64; 3], 0.0);
                    for yy in (sy * k)..((sy + 1) * k).min(h) {
                        for xx in (sx * k)..((sx + 1) * k).min(w) {
                            let i = (yy * w + xx) * 4;
                            for c in 0..3 {
                                sum[c] += data[i + c] as f64;
                            }
                            n += 1.0;
                        }
                    }
                    a[sy * sw + sx] = [sum[0] / n, sum[1] / n, sum[2] / n];
                }
            }
            let r = ((SIGMA_DIP * scale / k as f32) / 1.12).round().max(1.0) as isize;
            let div = (2 * r + 1) as f64;
            let mut b = vec![[0f64; 3]; sw * sh];
            for _ in 0..3 {
                for y in 0..sh {
                    for x in 0..sw {
                        let mut acc = [0f64; 3];
                        for d in -r..=r {
                            let xi = (x as isize + d).clamp(0, sw as isize - 1) as usize;
                            for c in 0..3 {
                                acc[c] += a[y * sw + xi][c];
                            }
                        }
                        b[y * sw + x] = [acc[0] / div, acc[1] / div, acc[2] / div];
                    }
                }
                for y in 0..sh {
                    for x in 0..sw {
                        let mut acc = [0f64; 3];
                        for d in -r..=r {
                            let yi = (y as isize + d).clamp(0, sh as isize - 1) as usize;
                            for c in 0..3 {
                                acc[c] += b[yi * sw + x][c];
                            }
                        }
                        a[y * sw + x] = [acc[0] / div, acc[1] / div, acc[2] / div];
                    }
                }
            }
            let mut px = Vec::with_capacity(a.len() * 4);
            for p in &a {
                px.extend_from_slice(&[(p[0] * dim as f64) as u8, (p[1] * dim as f64) as u8, (p[2] * dim as f64) as u8, 255]);
            }
            (sw, sh, px)
        }
        fn ref_upscale(sw: usize, sh: usize, px: &[u8], w: usize, h: usize, wash: f32) -> Vec<u8> {
            let keep = (1.0 - wash.clamp(0.0, 1.0)) as f64;
            let (fx, fy) = (sw as f64 / w as f64, sh as f64 / h as f64);
            let mut out = vec![0u8; w * h * 4];
            for y in 0..h {
                let sy = ((y as f64 + 0.5) * fy - 0.5).clamp(0.0, (sh - 1) as f64);
                let (y0, ty) = (sy as usize, sy.fract());
                let y1 = (y0 + 1).min(sh - 1);
                for x in 0..w {
                    let sx = ((x as f64 + 0.5) * fx - 0.5).clamp(0.0, (sw - 1) as f64);
                    let (x0, tx) = (sx as usize, sx.fract());
                    let x1 = (x0 + 1).min(sw - 1);
                    let (i00, i10, i01, i11) = ((y0 * sw + x0) * 4, (y0 * sw + x1) * 4, (y1 * sw + x0) * 4, (y1 * sw + x1) * 4);
                    let o = (y * w + x) * 4;
                    for c in 0..3 {
                        let top = px[i00 + c] as f64 * (1.0 - tx) + px[i10 + c] as f64 * tx;
                        let bot = px[i01 + c] as f64 * (1.0 - tx) + px[i11 + c] as f64 * tx;
                        out[o + c] = ((top * (1.0 - ty) + bot * ty) * keep) as u8;
                    }
                    out[o + 3] = 255;
                }
            }
            out
        }

        // Test non-multiple-of-SCALE dimensions too so remainder columns/rows are proven exact.
        let (w, h) = (67, 51);
        let mut data = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                data[i] = ((x * 3 + y) & 0xff) as u8;
                data[i + 1] = ((y * 5) & 0xff) as u8;
                data[i + 2] = (((x + y) * 2) & 0xff) as u8;
                data[i + 3] = 255;
            }
        }
        let s = blur(&data, w, h, 1.0, 0.8);
        let (rsw, rsh, rpx) = ref_blur(&data, w, h, 1.0, 0.8);
        assert_eq!((s.w, s.h), (rsw, rsh));
        for (a, b) in s.px.iter().zip(&rpx) {
            assert!(a.abs_diff(*b) <= 1, "small blur channel mismatch: {a} vs {b}");
        }
        let full = s.full_size(w, h, 0.25);
        let ref_full = ref_upscale(rsw, rsh, &rpx, w, h, 0.25);
        assert_eq!(full.len(), ref_full.len());
        for (a, b) in full.iter().zip(&ref_full) {
            assert!(a.abs_diff(*b) <= 1, "upscale channel mismatch: {a} vs {b}");
        }
    }
}
