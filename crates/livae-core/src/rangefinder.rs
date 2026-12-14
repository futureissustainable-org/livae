//! Shared full-white Rangefinder live-face geometry and smoked-glass silhouette processing
//! for Look-away breaks (used identically by macOS Metal and Windows Direct2D).
//!
//! Operates strictly in RAM on the live webcam frame and 478 MediaPipe landmarks already
//! computed for gaze detection; zero extra models and zero retained frames.

use crate::gaze::FaceMeshFrame;

/// Downscaled monochrome silhouette texture size (`160x120` = 19.2 KB).
pub const LUMA_W: usize = 160;
pub const LUMA_H: usize = 120;

/// Exact 36-vertex outer face boundary loop (MediaPipe FaceMesh `FACE_OVAL`).
pub const FACE_OVAL: [u16; 36] = [
    10, 338, 297, 332, 284, 251, 389, 356, 454, 323, 361, 288,
    397, 365, 379, 378, 400, 377, 152, 148, 176, 149, 150, 136,
    172, 58, 132, 93, 234, 127, 162, 21, 54, 103, 67, 109,
];

/// Sparse 29 structural facial anchor landmarks for the Rangefinder optics overlay.
pub const RANGEFINDER_ANCHORS: [u16; 29] = [
    10, 338, 297, 284, 389, 454, 361, 397, 379, 152,
    150, 172, 132, 234, 162, 54, 103, 67,
    70, 105, 107, 336, 334, 300,
    50, 280, 168, 6, 4,
];

/// Live camera update passed from the capture thread to the break window (~15 Hz).
pub struct RangefinderUpdate {
    pub mesh: Option<FaceMeshFrame>,
    /// Pre-blurred, tightly face-masked monochrome silhouette (`LUMA_W * LUMA_H`, unmirrored camera space).
    pub luma_u8: Vec<u8>,
    /// True when face tracking was lost on this update or an earlier coalesced update that was overwritten before
    /// the UI drained it; forces renderers to invalidate any previously uploaded portrait texture.
    pub invalidated: bool,
}

/// Coalesce a live visual update into one replaceable pending slot while preserving any prior face-loss
/// invalidation so renderers never sample a pre-loss portrait if reacquisition arrives before UI drain.
pub fn coalesce_visual_update(slot: &mut Option<RangefinderUpdate>, mut update: RangefinderUpdate) {
    let prev_invalidated = slot
        .as_ref()
        .is_some_and(|prev| prev.invalidated || prev.mesh.is_none());
    update.invalidated = update.invalidated || update.mesh.is_none() || prev_invalidated;
    *slot = Some(update);
}

/// Resolved 60 fps screen-space geometry for one rendered Rangefinder frame.
#[derive(Clone, Copy, Debug)]
pub struct RangefinderGeometry {
    pub scale_ui: f32,
    pub away_t: f32,
    pub face_present: f32,
    pub bg_dim: f32,
    pub ov_alpha: f32,
    pub cam_size: [f32; 2],
    pub stage_eye: [f32; 2],
    pub target_eye: [f32; 2],
    pub stage_scale: f32,
    pub eye_l: [f32; 2],
    pub eye_r: [f32; 2],
    pub nose: [f32; 2],
    pub triad_x: [f32; 2],
    pub triad_y: [f32; 2],
    pub triad_z: [f32; 2],
    pub bbox: [f32; 4],
    pub anchors: [[f32; 2]; 29],
}

/// 60 fps stateful smoother that tracks the live mirrored landmarks, stage framing, and look-away fade.
pub struct RangefinderSmoother {
    looking_away: bool,
    away_t: f32,
    face_present_t: f32,
    has_mesh: bool,
    cam_w: f32,
    cam_h: f32,
    smooth_lm: Vec<[f32; 3]>,
    target_lm: Vec<[f32; 3]>,
    smooth_yaw: f32,
    smooth_pitch: f32,
    smooth_roll: f32,
    target_yaw: f32,
    target_pitch: f32,
    target_roll: f32,
    smooth_eye: [f32; 2],
    smooth_scale: f32,
    has_stage: bool,
}

impl Default for RangefinderSmoother {
    fn default() -> Self {
        Self::new()
    }
}

impl RangefinderSmoother {
    pub fn new() -> Self {
        Self {
            looking_away: false,
            away_t: 0.0,
            face_present_t: 0.0,
            has_mesh: false,
            cam_w: 640.0,
            cam_h: 480.0,
            smooth_lm: vec![[0.0; 3]; 478],
            target_lm: vec![[0.0; 3]; 478],
            smooth_yaw: 0.0,
            smooth_pitch: 0.0,
            smooth_roll: 0.0,
            target_yaw: 0.0,
            target_pitch: 0.0,
            target_roll: 0.0,
            smooth_eye: [320.0, 240.0],
            smooth_scale: 1.0,
            has_stage: false,
        }
    }

    pub fn set_looking_away(&mut self, away: bool) {
        self.looking_away = away;
    }

    pub fn clear(&mut self) {
        self.looking_away = true;
        self.away_t = 1.0;
        self.face_present_t = 0.0;
        self.has_mesh = false;
        self.has_stage = false;
        self.smooth_lm.fill([0.0; 3]);
        self.target_lm.fill([0.0; 3]);
        self.smooth_yaw = 0.0;
        self.smooth_pitch = 0.0;
        self.smooth_roll = 0.0;
        self.target_yaw = 0.0;
        self.target_pitch = 0.0;
        self.target_roll = 0.0;
    }

    pub fn push_mesh(&mut self, mesh: Option<&FaceMeshFrame>) {
        if let Some(m) = mesh.filter(|m| is_valid_mesh(m)) {
            self.cam_w = m.frame_w as f32;
            self.cam_h = m.frame_h as f32;
            // Horizontally mirror landmarks so the live reflection moves like a mirror.
            for (dst, src) in self.target_lm.iter_mut().zip(m.landmarks.iter()) {
                *dst = [self.cam_w - src[0], src[1], src[2]];
            }
            if !self.has_mesh {
                self.smooth_lm.clone_from(&self.target_lm);
                self.smooth_yaw = m.head_yaw_deg;
                self.smooth_pitch = m.head_pitch_deg;
                self.smooth_roll = m.head_roll_deg;
            }
            self.target_yaw = m.head_yaw_deg;
            self.target_pitch = m.head_pitch_deg;
            self.target_roll = m.head_roll_deg;
            self.has_mesh = true;
        } else {
            self.has_mesh = false;
            self.target_lm.fill([0.0; 3]);
            self.smooth_lm.fill([0.0; 3]);
            self.face_present_t = 0.0;
            self.smooth_yaw = 0.0;
            self.smooth_pitch = 0.0;
            self.smooth_roll = 0.0;
            self.target_yaw = 0.0;
            self.target_pitch = 0.0;
            self.target_roll = 0.0;
        }
    }

    pub fn telemetry(&self) -> (f32, f32, bool) {
        (self.smooth_yaw, self.smooth_pitch, self.has_mesh)
    }

    /// Advance smoothing by one 60 fps tick and project all Rangefinder optics into `(w, h)` coordinates.
    /// `scale_ui` is `h / 800.0` (so logical DIPs or Retina pixels scale identically).
    pub fn step(&mut self, w: f32, h: f32) -> RangefinderGeometry {
        let scale_ui = (h / 800.0).max(0.25);

        let away_goal = if self.looking_away { 1.0 } else { 0.0 };
        let away_rate = if self.looking_away { 0.055 } else { 0.14 };
        self.away_t += (away_goal - self.away_t) * away_rate;

        let present_goal = if self.has_mesh { 1.0 } else { 0.0 };
        self.face_present_t += (present_goal - self.face_present_t) * 0.15;

        if self.has_mesh {
            let k = 0.28f32;
            for (s, t) in self.smooth_lm.iter_mut().zip(self.target_lm.iter()) {
                s[0] += (t[0] - s[0]) * k;
                s[1] += (t[1] - s[1]) * k;
                s[2] += (t[2] - s[2]) * k;
            }
            self.smooth_yaw += (self.target_yaw - self.smooth_yaw) * 0.22;
            self.smooth_pitch += (self.target_pitch - self.smooth_pitch) * 0.22;
            self.smooth_roll += (self.target_roll - self.smooth_roll) * 0.22;

            let eye_mid = [
                0.5 * (self.smooth_lm[468][0] + self.smooth_lm[473][0]),
                0.5 * (self.smooth_lm[468][1] + self.smooth_lm[473][1]),
            ];
            let face_h = (self.smooth_lm[152][0] - self.smooth_lm[10][0])
                .hypot(self.smooth_lm[152][1] - self.smooth_lm[10][1])
                .max(32.0);
            let target_scale = (h * 0.40) / face_h;
            if !self.has_stage {
                self.smooth_eye = eye_mid;
                self.smooth_scale = target_scale;
                self.has_stage = true;
            } else {
                self.smooth_eye[0] += (eye_mid[0] - self.smooth_eye[0]) * 0.07;
                self.smooth_eye[1] += (eye_mid[1] - self.smooth_eye[1]) * 0.07;
                self.smooth_scale += (target_scale - self.smooth_scale) * 0.06;
            }
        }

        let target_eye = [w * 0.5, h * 0.34];
        let cam_to_screen = |p: [f32; 3]| -> [f32; 2] {
            [
                target_eye[0] + (p[0] - self.smooth_eye[0]) * self.smooth_scale,
                target_eye[1] + (p[1] - self.smooth_eye[1]) * self.smooth_scale,
            ]
        };

        let eye_l = cam_to_screen(self.smooth_lm[468]);
        let eye_r = cam_to_screen(self.smooth_lm[473]);
        let nose = cam_to_screen(self.smooth_lm[1]);

        let (mut fx0, mut fy0, mut fx1, mut fy1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for p in self.smooth_lm.iter().take(468) {
            let s = cam_to_screen(*p);
            fx0 = fx0.min(s[0]);
            fy0 = fy0.min(s[1]);
            fx1 = fx1.max(s[0]);
            fy1 = fy1.max(s[1]);
        }
        if !fx0.is_finite() {
            fx0 = target_eye[0] - 120.0 * scale_ui;
            fx1 = target_eye[0] + 120.0 * scale_ui;
            fy0 = target_eye[1] - 110.0 * scale_ui;
            fy1 = target_eye[1] + 150.0 * scale_ui;
        }
        let pad_x = 42.0 * scale_ui;
        let pad_top = 46.0 * scale_ui;
        let pad_bot = 28.0 * scale_ui;

        let mut anchors = [[0.0f32; 2]; 29];
        for (i, &idx) in RANGEFINDER_ANCHORS.iter().enumerate() {
            anchors[i] = cam_to_screen(self.smooth_lm[idx as usize]);
        }

        // Positive `head_yaw_deg` is user turning right, which moves the nose toward `+x` in the mirrored view.
        let yr = self.smooth_yaw.to_radians();
        let pr = self.smooth_pitch.to_radians();
        let rr = (-self.smooth_roll).to_radians();
        let triad_len = 24.0 * scale_ui;
        let project_axis = |v: [f32; 3]| -> [f32; 2] {
            let (sr, cr) = rr.sin_cos();
            let (sp, cp) = pr.sin_cos();
            let (sy, cy) = yr.sin_cos();
            let x1 = v[0] * cr - v[1] * sr;
            let y1 = v[0] * sr + v[1] * cr;
            let z1 = v[2];
            let y2 = y1 * cp - z1 * sp;
            let z2 = y1 * sp + z1 * cp;
            let x3 = x1 * cy + z2 * sy;
            [x3 * triad_len, y2 * triad_len]
        };

        let bg_dim = 1.0 - 0.93 * self.away_t;
        let s_away = (self.away_t / 0.72).clamp(0.0, 1.0);
        let smooth_away = s_away * s_away * (3.0 - 2.0 * s_away);
        let ov_alpha = self.face_present_t * (1.0 - smooth_away);

        RangefinderGeometry {
            scale_ui,
            away_t: self.away_t,
            face_present: self.face_present_t,
            bg_dim,
            ov_alpha,
            cam_size: [self.cam_w, self.cam_h],
            stage_eye: self.smooth_eye,
            target_eye,
            stage_scale: self.smooth_scale,
            eye_l,
            eye_r,
            nose,
            triad_x: project_axis([1.0, 0.0, 0.0]),
            triad_y: project_axis([0.0, -1.0, 0.0]),
            triad_z: project_axis([0.14, 0.42, 0.85]),
            bbox: [fx0 - pad_x, fy0 - pad_top, fx1 + pad_x, fy1 + pad_bot],
            anchors,
        }
    }
}

/// Validate that a FaceMesh frame has finite, non-degenerate, in-frame face geometry before masking or rendering.
/// Prevents collapsed or bogus 478-point outputs from exposing room pixels through the face or neck mask.
pub fn is_valid_mesh(m: &FaceMeshFrame) -> bool {
    if m.landmarks.len() < 478 || m.frame_w < 16 || m.frame_h < 16 {
        return false;
    }
    if !m.head_yaw_deg.is_finite()
        || !m.head_pitch_deg.is_finite()
        || !m.head_roll_deg.is_finite()
        || !m.iris_left.iter().all(|v| v.is_finite())
        || !m.iris_right.iter().all(|v| v.is_finite())
    {
        return false;
    }
    for &idx in FACE_OVAL
        .iter()
        .chain(RANGEFINDER_ANCHORS.iter())
        .chain(&[1u16, 10, 152, 234, 454, 468, 473])
    {
        let p = m.landmarks[idx as usize];
        if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
            return false;
        }
    }
    let sx = LUMA_W as f32 / m.frame_w as f32;
    let sy = LUMA_H as f32 / m.frame_h as f32;
    let fh = ((m.landmarks[10][0] - m.landmarks[152][0]) * sx)
        .hypot((m.landmarks[10][1] - m.landmarks[152][1]) * sy);
    let fw = ((m.landmarks[454][0] - m.landmarks[234][0]) * sx)
        .hypot((m.landmarks[454][1] - m.landmarks[234][1]) * sy);
    let ipd = ((m.landmarks[473][0] - m.landmarks[468][0]) * sx)
        .hypot((m.landmarks[473][1] - m.landmarks[468][1]) * sy);
    if fh < 8.0 || fw < 6.0 || ipd < 2.0 {
        return false;
    }
    let mut area2 = 0.0f32;
    let (mut cx, mut cy) = (0.0f32, 0.0f32);
    let mut in_frame_verts = 0usize;
    let w_f = LUMA_W as f32;
    let h_f = LUMA_H as f32;
    for i in 0..FACE_OVAL.len() {
        let a = m.landmarks[FACE_OVAL[i] as usize];
        let b = m.landmarks[FACE_OVAL[(i + 1) % FACE_OVAL.len()] as usize];
        let (ax, ay) = (a[0] * sx, a[1] * sy);
        let (bx, by) = (b[0] * sx, b[1] * sy);
        area2 += ax * by - bx * ay;
        cx += ax;
        cy += ay;
        if (0.0..w_f).contains(&ax) && (0.0..h_f).contains(&ay) {
            in_frame_verts += 1;
        }
    }
    cx /= FACE_OVAL.len() as f32;
    cy /= FACE_OVAL.len() as f32;
    let poly_area = 0.5 * area2.abs();
    let center_in_frame = (0.0..w_f).contains(&cx) && (0.0..h_f).contains(&cy);
    poly_area >= 40.0 && center_in_frame && in_frame_verts >= 12
}

/// Build a downscaled, softly blurred, tightly face-masked monochrome portrait (`160x120`) in ~0.25 ms.
/// Strictly requires valid non-degenerate face geometry: when no face is locked, returns pure black (zero room pixels).
/// Pixels outside the feathered face silhouette are exact zero.
pub fn build_rangefinder_luma(rgb: &[u8], w: usize, h: usize, mesh: Option<&FaceMeshFrame>) -> Vec<u8> {
    let Some(m) = mesh.filter(|m| is_valid_mesh(m)) else {
        return vec![0u8; LUMA_W * LUMA_H];
    };
    if w < 16 || h < 16 || rgb.len() < w * h * 3 {
        return vec![0u8; LUMA_W * LUMA_H];
    }
    let mut luma = vec![0.0f32; LUMA_W * LUMA_H];
    for dy in 0..LUMA_H {
        let sy0 = (dy * h) / LUMA_H;
        let sy1 = (((dy + 1) * h) / LUMA_H).max(sy0 + 1).min(h);
        for dx in 0..LUMA_W {
            let sx0 = (dx * w) / LUMA_W;
            let sx1 = (((dx + 1) * w) / LUMA_W).max(sx0 + 1).min(w);
            let mut sum = 0.0f32;
            let mut cnt = 0.0f32;
            for sy in sy0..sy1 {
                let row = sy * w * 3;
                for sx in sx0..sx1 {
                    let i = row + sx * 3;
                    sum += 0.299 * rgb[i] as f32 + 0.587 * rgb[i + 1] as f32 + 0.114 * rgb[i + 2] as f32;
                    cnt += 1.0;
                }
            }
            luma[dy * LUMA_W + dx] = (sum / (cnt.max(1.0) * 255.0)).clamp(0.0, 1.0);
        }
    }

    let mut tmp = vec![0.0f32; LUMA_W * LUMA_H];
    blur_separable(&mut luma, &mut tmp, LUMA_W, LUMA_H, 2);

    let mut low = luma.clone();
    blur_separable(&mut low, &mut tmp, LUMA_W, LUMA_H, 4);
    for (v, &l) in luma.iter_mut().zip(low.iter()) {
        let sculpted = (*v + (*v - l) * 0.34).clamp(0.0, 1.0);
        let c = ((sculpted - 0.05) / 0.86).clamp(0.0, 1.0);
        *v = c.powf(1.22);
    }

    let mut mask = vec![0.0f32; LUMA_W * LUMA_H];
    let sx = LUMA_W as f32 / m.frame_w as f32;
    let sy = LUMA_H as f32 / m.frame_h as f32;
    let chin = [m.landmarks[152][0] * sx, m.landmarks[152][1] * sy];
    let forehead = [m.landmarks[10][0] * sx, m.landmarks[10][1] * sy];
    let up = [forehead[0] - chin[0], forehead[1] - chin[1]];
    let fh = up[0].hypot(up[1]);
    let up_u = [up[0] / fh, up[1] / fh];
    let right_u = [-up_u[1], up_u[0]];
    let fw = ((m.landmarks[454][0] - m.landmarks[234][0]) * sx)
        .hypot((m.landmarks[454][1] - m.landmarks[234][1]) * sy);

    let mut poly = [[0.0f32; 2]; 36];
    let mut center = [0.0f32; 2];
    for (i, &idx) in FACE_OVAL.iter().enumerate() {
        let p = m.landmarks[idx as usize];
        poly[i] = [p[0] * sx, p[1] * sy];
        center[0] += poly[i][0];
        center[1] += poly[i][1];
    }
    center[0] /= 36.0;
    center[1] /= 36.0;

    for p in &mut poly {
        let vx = p[0] - center[0];
        let vy = p[1] - center[1];
        let along_up = vx * up_u[0] + vy * up_u[1];
        let along_r = vx * right_u[0] + vy * right_u[1];
        let (sr, su) = if along_up > 0.0 {
            (1.08, 1.05 + 0.28 * (along_up / (fh * 0.52)))
        } else {
            (1.02, 1.03)
        };
        p[0] = center[0] + right_u[0] * (along_r * sr) + up_u[0] * (along_up * su);
        p[1] = center[1] + right_u[1] * (along_r * sr) + up_u[1] * (along_up * su);
    }

    let neck_cx = chin[0] - up_u[0] * fh * 0.28;
    let neck_cy = chin[1] - up_u[1] * fh * 0.28;
    let rx_n = fw * 0.48;
    let ry_n = fh * 0.50;

    let mut inside_pixels = 0usize;
    for py in 0..LUMA_H {
        let fy = py as f32 + 0.5;
        let below = ((fy - (center[1] + fh * 0.12)) / (fh * 0.24)).clamp(0.0, 1.0);
        for px in 0..LUMA_W {
            let fx = px as f32 + 0.5;
            let inside = point_in_poly(fx, fy, &poly);
            if inside {
                inside_pixels += 1;
            }
            let dx = (fx - neck_cx) / rx_n;
            let dy = (fy - neck_cy) / ry_n;
            let neck = (-0.5 * (dx * dx + dy * dy)).exp() * 0.52 * below;
            mask[py * LUMA_W + px] = if inside { 1.0 } else if neck > 0.03 { neck } else { 0.0 };
        }
    }
    if inside_pixels < 16 {
        return vec![0u8; LUMA_W * LUMA_H];
    }
    blur_separable(&mut mask, &mut tmp, LUMA_W, LUMA_H, 4);

    let mut out = vec![0u8; LUMA_W * LUMA_H];
    for ((dst, &lum), &m_val) in out.iter_mut().zip(luma.iter()).zip(mask.iter()) {
        if m_val > 0.008 {
            let v = (lum * m_val * 0.52).clamp(0.0, 1.0);
            *dst = (v * 255.0) as u8;
        }
    }
    out
}

/// Convert an unmirrored `LUMA_W * LUMA_H` luma buffer into horizontally mirrored cool-silver premultiplied BGRA
/// (ready for Direct2D bitmap upload on Windows).
pub fn luma_to_mirrored_bgra(luma: &[u8], out_bgra: &mut Vec<u8>) {
    out_bgra.resize(LUMA_W * LUMA_H * 4, 0);
    if luma.len() < LUMA_W * LUMA_H {
        out_bgra.fill(0);
        return;
    }
    for y in 0..LUMA_H {
        let row = y * LUMA_W;
        for x in 0..LUMA_W {
            let v = luma[row + (LUMA_W - 1 - x)] as f32 / 255.0;
            let r = (v * 0.93 * 255.0).clamp(0.0, 255.0) as u8;
            let g = (v * 0.96 * 255.0).clamp(0.0, 255.0) as u8;
            let b = (v * 1.05 * 255.0).clamp(0.0, 255.0) as u8;
            let dst = (row + x) * 4;
            out_bgra[dst] = b;
            out_bgra[dst + 1] = g;
            out_bgra[dst + 2] = r;
            out_bgra[dst + 3] = 255;
        }
    }
}

fn point_in_poly(x: f32, y: f32, poly: &[[f32; 2]]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = (poly[i][0], poly[i][1]);
        let (xj, yj) = (poly[j][0], poly[j][1]);
        let hit = ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / ((yj - yi) + 1e-6) + xi);
        if hit {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn blur_separable(buf: &mut [f32], tmp: &mut [f32], w: usize, h: usize, passes: usize) {
    for _ in 0..passes {
        for y in 0..h {
            let row = &buf[y * w..(y + 1) * w];
            let dst = &mut tmp[y * w..(y + 1) * w];
            for x in 0..w {
                let xm2 = x.saturating_sub(2);
                let xm1 = x.saturating_sub(1);
                let xp1 = (x + 1).min(w - 1);
                let xp2 = (x + 2).min(w - 1);
                dst[x] = (row[xm2] + 4.0 * row[xm1] + 6.0 * row[x] + 4.0 * row[xp1] + row[xp2]) * 0.0625;
            }
        }
        for y in 0..h {
            let ym2 = y.saturating_sub(2) * w;
            let ym1 = y.saturating_sub(1) * w;
            let y0 = y * w;
            let yp1 = (y + 1).min(h - 1) * w;
            let yp2 = (y + 2).min(h - 1) * w;
            for x in 0..w {
                buf[y0 + x] =
                    (tmp[ym2 + x] + 4.0 * tmp[ym1 + x] + 6.0 * tmp[y0 + x] + 4.0 * tmp[yp1 + x] + tmp[yp2 + x]) * 0.0625;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_mesh() -> FaceMeshFrame {
        let mut lm = vec![[320.0, 240.0, 0.0]; 478];
        // Populate a real 36-vertex face oval around (320, 240) with rx=90, ry=120.
        for (i, &idx) in FACE_OVAL.iter().enumerate() {
            let theta = -std::f32::consts::FRAC_PI_2 + (i as f32 / FACE_OVAL.len() as f32) * std::f32::consts::TAU;
            lm[idx as usize] = [320.0 + 90.0 * theta.cos(), 240.0 + 120.0 * theta.sin(), 0.0];
        }
        lm[10] = [320.0, 120.0, 0.0];
        lm[152] = [320.0, 360.0, 0.0];
        lm[234] = [230.0, 240.0, 0.0];
        lm[454] = [410.0, 240.0, 0.0];
        lm[468] = [280.0, 220.0, 0.0];
        lm[473] = [360.0, 220.0, 0.0];
        lm[1] = [320.0, 260.0, -20.0];
        FaceMeshFrame {
            landmarks: lm,
            frame_w: 640,
            frame_h: 480,
            head_yaw_deg: 2.0,
            head_pitch_deg: -4.0,
            head_roll_deg: 1.5,
            iris_left: [280.0, 220.0, 8.0],
            iris_right: [360.0, 220.0, 8.0],
        }
    }

    #[test]
    fn rangefinder_smoother_dims_on_look_away_and_stays_finite() {
        let mut sm = RangefinderSmoother::new();
        let mesh = synthetic_mesh();
        sm.push_mesh(Some(&mesh));
        let mut g = sm.step(1280.0, 800.0);
        for _ in 0..30 {
            g = sm.step(1280.0, 800.0);
        }
        assert!(g.ov_alpha > 0.9, "paused overlay should be visible: {}", g.ov_alpha);
        assert!(g.bg_dim > 0.99);
        // Mirror check: landmark 468 (x=280 in 640) mirrors to 360 (right of eye_r at 280)
        assert!(g.eye_l[0] > g.eye_r[0]);

        sm.set_looking_away(true);
        for _ in 0..120 {
            g = sm.step(1280.0, 800.0);
        }
        assert!(g.ov_alpha < 0.01, "optics must fade out on look-away: {}", g.ov_alpha);
        assert!(g.bg_dim < 0.10, "silhouette must dim to calm near-black: {}", g.bg_dim);
    }

    #[test]
    fn rangefinder_luma_masks_background_strictly_and_blacks_out_without_face() {
        let rgb = vec![220u8; 640 * 480 * 3];
        // Missing face must return exact black (never expose the room).
        let empty = build_rangefinder_luma(&rgb, 640, 480, None);
        assert_eq!(empty.len(), LUMA_W * LUMA_H);
        assert!(empty.iter().all(|&b| b == 0), "missing mesh must yield pure black");

        // With a face mesh, far corners outside the face silhouette must be exact 0.
        let mesh = synthetic_mesh();
        let luma = build_rangefinder_luma(&rgb, 640, 480, Some(&mesh));
        assert_eq!(luma.len(), LUMA_W * LUMA_H);
        assert_eq!(luma[0], 0, "top-left corner must be exact zero");
        assert_eq!(luma[LUMA_W - 1], 0, "top-right corner must be exact zero");
        let mut bgra = Vec::new();
        luma_to_mirrored_bgra(&luma, &mut bgra);
        assert_eq!(bgra.len(), LUMA_W * LUMA_H * 4);
    }

    #[test]
    fn mirrored_nose_yaw_points_right_for_positive_user_right_yaw_and_clears_landmarks() {
        let mut sm = RangefinderSmoother::new();
        let mut mesh = synthetic_mesh();
        mesh.head_yaw_deg = 0.0;
        mesh.head_pitch_deg = 0.0;
        mesh.head_roll_deg = 0.0;
        sm.push_mesh(Some(&mesh));
        let g0 = sm.step(1280.0, 800.0);

        mesh.head_yaw_deg = 25.0; // user turns right -> mirrored nose moves toward +x (right)
        sm.push_mesh(Some(&mesh));
        let mut g_right = g0;
        for _ in 0..30 {
            g_right = sm.step(1280.0, 800.0);
        }
        assert!(g_right.triad_z[0] > g0.triad_z[0] + 5.0, "expected +x shift, got {} vs {}", g_right.triad_z[0], g0.triad_z[0]);

        // Clearing or losing face must zero stored landmarks immediately.
        sm.push_mesh(None);
        assert!(sm.smooth_lm.iter().all(|p| *p == [0.0; 3]));
        assert!(sm.target_lm.iter().all(|p| *p == [0.0; 3]));
    }

    #[test]
    fn degenerate_and_collapsed_meshes_produce_pure_black() {
        let rgb = vec![235u8; 640 * 480 * 3];

        // 1. Collapsed 478-point mesh at center (would previously expose room pixels via neck Gaussian)
        let mut collapsed = synthetic_mesh();
        collapsed.landmarks.fill([320.0, 240.0, 0.0]);
        assert!(!is_valid_mesh(&collapsed));
        assert!(build_rangefinder_luma(&rgb, 640, 480, Some(&collapsed)).iter().all(|&b| b == 0));

        // 2. Collapsed all-zero mesh
        let mut zeros = synthetic_mesh();
        zeros.landmarks.fill([0.0, 0.0, 0.0]);
        assert!(!is_valid_mesh(&zeros));
        assert!(build_rangefinder_luma(&rgb, 640, 480, Some(&zeros)).iter().all(|&b| b == 0));

        // 3. Collinear / zero-area oval
        let mut collinear = synthetic_mesh();
        for p in &mut collinear.landmarks {
            p[0] = 320.0;
        }
        assert!(!is_valid_mesh(&collinear));
        assert!(build_rangefinder_luma(&rgb, 640, 480, Some(&collinear)).iter().all(|&b| b == 0));

        // 4. NaN landmark
        let mut nan_mesh = synthetic_mesh();
        nan_mesh.landmarks[10][0] = f32::NAN;
        assert!(!is_valid_mesh(&nan_mesh));
        assert!(build_rangefinder_luma(&rgb, 640, 480, Some(&nan_mesh)).iter().all(|&b| b == 0));

        // 5. Out-of-frame mesh (including AABB-clipping corner translation (-400, -340))
        for (dx, dy) in [(-2000.0, -2000.0), (-400.0, -340.0)] {
            let mut offscreen = synthetic_mesh();
            for p in &mut offscreen.landmarks {
                p[0] += dx;
                p[1] += dy;
            }
            assert!(!is_valid_mesh(&offscreen), "offset ({dx}, {dy}) must be rejected");
            assert!(
                build_rangefinder_luma(&rgb, 640, 480, Some(&offscreen)).iter().all(|&b| b == 0),
                "offset ({dx}, {dy}) must return pure black"
            );
        }

        // Smoother must also reject collapsed meshes and clear stored geometry.
        let mut sm = RangefinderSmoother::new();
        sm.push_mesh(Some(&synthetic_mesh()));
        assert!(sm.has_mesh);
        sm.push_mesh(Some(&collapsed));
        assert!(!sm.has_mesh);
        assert!(sm.smooth_lm.iter().all(|p| *p == [0.0; 3]));
    }

    #[test]
    fn coalesced_visual_update_preserves_face_loss_invalidation() {
        let mut slot = None;
        let mesh = synthetic_mesh();

        // Steady updates without face loss do not invalidate.
        coalesce_visual_update(&mut slot, RangefinderUpdate { mesh: Some(mesh.clone()), luma_u8: vec![1; 4], invalidated: false });
        coalesce_visual_update(&mut slot, RangefinderUpdate { mesh: Some(mesh.clone()), luma_u8: vec![2; 4], invalidated: false });
        let steady = slot.take().unwrap();
        assert!(!steady.invalidated);

        // Face loss followed by reacquisition before drain must preserve `invalidated = true`.
        coalesce_visual_update(&mut slot, RangefinderUpdate { mesh: None, luma_u8: vec![0; 4], invalidated: true });
        coalesce_visual_update(&mut slot, RangefinderUpdate { mesh: Some(mesh), luma_u8: vec![3; 4], invalidated: false });
        let reacquired = slot.take().unwrap();
        assert!(reacquired.mesh.is_some());
        assert!(reacquired.invalidated, "invalidation must survive coalesced overwrite");
    }
}
