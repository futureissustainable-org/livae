//! Local, zero-frame-retention look-away detection for `BreakMode::LookAway`.
//!
//! Uses Google's MediaPipe Face Landmarker models converted to ONNX (Apache-2.0):
//!   1. `face_detector.onnx` (BlazeFace Short-Range, 128x128) for face acquisition.
//!   2. `face_landmarks_detector.onnx` (FaceMesh V2, 256x256, 478 3D landmarks incl. 10 iris pts).
//!   3. `face_blendshapes.onnx` (Blendshape V2, 146 landmarks -> 52 ARKit coefficients).
//!
//! Executed in pure Rust through `rten` (MIT/Apache-2.0, CPU SIMD, zero C++ runtime dependencies).
//! Models load only when a look-away break starts and are dropped when the break ends (0 idle RAM).
//! Camera frames are processed in reusable in-memory input buffers and never written to disk.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};

use rten::{Model, Value};
use rten_tensor::prelude::*;
use rten_tensor::TensorView;

use crate::breaks::{GazeReason, GazeState};
use crate::update::{curl, verify};

// ---- Model manifest & on-demand SHA-256 download ---------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct ModelSpec {
    pub file: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// Pinned Apache-2.0 ONNX exports of Google's `face_landmarker.task` (float16 v1, immutable commit pin).
pub const MODELS: [ModelSpec; 3] = [
    ModelSpec {
        file: "face_detector.onnx",
        url: "https://huggingface.co/t9749/mediapipe-face-landmarker-onnx/resolve/5c3cc92b90fee044d05504404ed52983b3fd8eab/face_detector.onnx",
        size: 418_475,
        sha256: "c0a93c2f5bbe0fafeb24c0ae3443f9f941f0e3e9019e0ac69453a2e638cb3242",
    },
    ModelSpec {
        file: "face_landmarks_detector.onnx",
        url: "https://huggingface.co/t9749/mediapipe-face-landmarker-onnx/resolve/5c3cc92b90fee044d05504404ed52983b3fd8eab/face_landmarks_detector.onnx",
        size: 4_921_016,
        sha256: "3cdfb2d9d9b3cfea1420e399e4a580b020083f91440ca68d3682bd0f2626a2e3",
    },
    ModelSpec {
        file: "face_blendshapes.onnx",
        url: "https://huggingface.co/t9749/mediapipe-face-landmarker-onnx/resolve/5c3cc92b90fee044d05504404ed52983b3fd8eab/face_blendshapes.onnx",
        size: 1_883_829,
        sha256: "3f2e7be8748d33766f8078f7165ab1da72aad0c90956ad56b0046eca96134715",
    },
];

pub fn model_dir(support_dir: &Path) -> PathBuf {
    support_dir.join("models").join("face-landmarker-v1")
}

/// Fast check: all three model files exist with their exact pinned byte lengths.
pub fn models_ready(support_dir: &Path) -> bool {
    let dir = model_dir(support_dir);
    MODELS.iter().all(|m| std::fs::metadata(dir.join(m.file)).is_ok_and(|meta| meta.len() == m.size))
}

/// Every model against its pinned size and SHA-256. A damaged one is deleted: at its full size it counts as ready, so
/// it would never be downloaded again.
fn verify_models(support_dir: &Path) -> bool {
    let dir = model_dir(support_dir);
    let damaged: Vec<PathBuf> = MODELS.iter().filter(|m| verify(&dir.join(m.file), m.size, m.sha256).is_err()).map(|m| dir.join(m.file)).collect();
    for file in &damaged {
        let _ = std::fs::remove_file(file);
    }
    damaged.is_empty()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadStatus {
    Missing,
    Downloading,
    Ready,
    Failed(String),
}

fn download_slot() -> &'static Mutex<DownloadStatus> {
    static SLOT: OnceLock<Mutex<DownloadStatus>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(DownloadStatus::Missing))
}

pub fn download_status(support_dir: &Path) -> DownloadStatus {
    if models_ready(support_dir) {
        return DownloadStatus::Ready;
    }
    download_slot().lock().map(|s| s.clone()).unwrap_or(DownloadStatus::Missing)
}

/// Kick off an idempotent background download of the 3 ONNX models (7.2 MB total) using the system `curl`,
/// verifying exact size and SHA-256 before moving each file into place. Calls `on_done` once finished.
pub fn ensure_models_async(support_dir: PathBuf, on_done: impl FnOnce() + Send + 'static) {
    if models_ready(&support_dir) {
        if let Ok(mut s) = download_slot().lock() {
            *s = DownloadStatus::Ready;
        }
        on_done();
        return;
    }
    if let Ok(mut s) = download_slot().lock() {
        if *s == DownloadStatus::Downloading {
            return;
        }
        *s = DownloadStatus::Downloading;
    }
    std::thread::spawn(move || {
        let res = download_models_sync(&support_dir);
        if let Ok(mut s) = download_slot().lock() {
            *s = match res {
                Ok(()) => DownloadStatus::Ready,
                Err(e) => DownloadStatus::Failed(e),
            };
        }
        on_done();
    });
}

/// Download any missing/corrupt model files synchronously via the system `curl`, verifying exact size and SHA-256.
pub fn download_models_sync(support_dir: &Path) -> Result<(), String> {
    let dir = model_dir(support_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create model folder: {e}"))?;
    for spec in MODELS {
        let dest = dir.join(spec.file);
        if verify(&dest, spec.size, spec.sha256).is_ok() {
            continue;
        }
        let _ = std::fs::remove_file(&dest);
        let tmp = dir.join(format!("{}.part", spec.file));
        let status = curl()
            .args([
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--connect-timeout",
                "15",
                "--max-redirs",
                "5",
                "--max-time",
                "90",
                "--max-filesize",
                "8388608",
                "--output",
            ])
            .arg(&tmp)
            .arg(spec.url)
            .stdout(Stdio::null())
            .status()
            .map_err(|e| format!("curl failed to start: {e}"))?;
        if !status.success() {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("could not download {}", spec.file));
        }
        if let Err(why) = verify(&tmp, spec.size, spec.sha256) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("{}: {why}", spec.file));
        }
        std::fs::rename(&tmp, &dest).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("cannot save {}: {e}", spec.file)
        })?;
    }
    Ok(())
}

// ---- MediaPipe constants (from google-ai-edge/mediapipe, Apache-2.0) -------------------------------------------

/// The 146 landmarks consumed by `face_blendshapes.onnx` (`face_blendshapes_graph.cc`).
const BLENDSHAPE_INDICES: [usize; 146] = [
    0, 1, 4, 5, 6, 7, 8, 10, 13, 14, 17, 21, 33, 37, 39, 40, 46, 52, 53, 54, 55, 58, 61, 63, 65, 66, 67, 70, 78, 80,
    81, 82, 84, 87, 88, 91, 93, 95, 103, 105, 107, 109, 127, 132, 133, 136, 144, 145, 146, 148, 149, 150, 152, 153,
    154, 155, 157, 158, 159, 160, 161, 162, 163, 168, 172, 173, 176, 178, 181, 185, 191, 195, 197, 234, 246, 249, 251,
    263, 267, 269, 270, 276, 282, 283, 284, 285, 288, 291, 293, 295, 296, 297, 300, 308, 310, 311, 312, 314, 317, 318,
    321, 323, 324, 332, 334, 336, 338, 356, 361, 362, 365, 373, 374, 375, 377, 378, 379, 380, 381, 382, 384, 385, 386,
    387, 388, 389, 390, 397, 398, 400, 402, 405, 409, 415, 454, 466, 468, 469, 470, 471, 472, 473, 474, 475, 476, 477,
];

// Blendshape indices in `face_blendshapes.onnx` output `[52]`.
const BS_EYE_BLINK_L: usize = 9;
const BS_EYE_BLINK_R: usize = 10;
const BS_EYE_LOOK_DOWN_L: usize = 11;
const BS_EYE_LOOK_DOWN_R: usize = 12;
const BS_EYE_LOOK_IN_L: usize = 13;
const BS_EYE_LOOK_IN_R: usize = 14;
const BS_EYE_LOOK_OUT_L: usize = 15;
const BS_EYE_LOOK_OUT_R: usize = 16;
const BS_EYE_LOOK_UP_L: usize = 17;
const BS_EYE_LOOK_UP_R: usize = 18;

const DET_SIZE: usize = 128;
const LM_SIZE: usize = 256;
const NUM_LANDMARKS: usize = 478;

/// BlazeFace Short-Range 896 SSD anchors: 16x16 x 2 (stride 8) + 8x8 x 6 (strides 16, 16, 16).
fn blazeface_anchors() -> Vec<[f32; 2]> {
    let mut anchors = Vec::with_capacity(896);
    for &(grid, per_cell) in &[(16usize, 2usize), (8usize, 6usize)] {
        let g = grid as f32;
        for y in 0..grid {
            let cy = (y as f32 + 0.5) / g;
            for x in 0..grid {
                let cx = (x as f32 + 0.5) / g;
                for _ in 0..per_cell {
                    anchors.push([cx, cy]);
                }
            }
        }
    }
    anchors
}

// ---- Per-frame observation & RTen inference engine -------------------------------------------------------------

/// Compact numerical summary extracted from a single camera frame (no pixels retained).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameObservation {
    pub face_present: bool,
    pub presence_score: f32,
    /// Head yaw in user-centric degrees: 0 = facing camera, positive = user turned right, negative = user turned left.
    pub head_yaw_deg: f32,
    /// Head pitch in degrees: 0 = level, positive = tilted up, negative = tilted down.
    pub head_pitch_deg: f32,
    /// Head roll in degrees.
    pub head_roll_deg: f32,
    /// Estimated horizontal eye-in-head excursion in user-centric degrees (positive = user looking right).
    pub eye_yaw_deg: f32,
    /// Estimated vertical eye-in-head excursion in degrees (positive = up, negative = down).
    pub eye_pitch_deg: f32,
    /// Reliability of eye-region measurements in [0, 1] (drops under glasses glare or dim eyes).
    pub eye_confidence: f32,
    /// True when both eyelids appear closed (blendshapes + geometric EAR).
    pub eyes_closed: bool,
    /// Mean frame brightness in [0, 255].
    pub luma_mean: f32,
    /// Spatial brightness standard deviation in [0, 255] (near 0 when lens is covered).
    pub luma_std: f32,
}

#[derive(Clone, Copy, Debug)]
struct FaceRoi {
    cx: f32,
    cy: f32,
    size: f32,
    rotation: f32,
}

#[derive(Clone, Copy, Debug)]
struct Detection {
    score: f32,
    xmin: f32,
    ymin: f32,
    xmax: f32,
    ymax: f32,
    kp: [[f32; 2]; 6],
}

impl Detection {
    fn area(&self) -> f32 {
        (self.xmax - self.xmin).max(0.0) * (self.ymax - self.ymin).max(0.0)
    }

    fn iou(&self, other: &Self) -> f32 {
        let ix1 = self.xmin.max(other.xmin);
        let iy1 = self.ymin.max(other.ymin);
        let ix2 = self.xmax.min(other.xmax);
        let iy2 = self.ymax.min(other.ymax);
        let inter = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
        let union = self.area() + other.area() - inter;
        if union > 1e-6 { inter / union } else { 0.0 }
    }
}

struct LandmarksOut {
    presence: f32,
    scale: f32,
    crop_lm: Vec<[f32; 3]>,
    frame_lm: Vec<[f32; 2]>,
}

/// Stateful pure-Rust MediaPipe Face Landmarker runner. Created when a break starts, dropped when it ends.
pub struct GazeEngine {
    detector: Model,
    landmarker: Model,
    blendshapes: Model,
    anchors: Vec<[f32; 2]>,
    tracked_roi: Option<FaceRoi>,
    /// Reusable pre-allocated buffers (zero per-frame allocations, overwritten each call).
    det_buf: Vec<f32>,
    lm_buf: Vec<f32>,
    bs_buf: Vec<f32>,
}

/// Per-frame 3D facial geometry returned alongside `FrameObservation` for the live Rangefinder visual.
/// Never persisted to disk or retained past the active break.
#[derive(Clone, Debug)]
pub struct FaceMeshFrame {
    /// All 478 MediaPipe landmarks in camera pixel space `(x, y, z)`, with `z` scaled to pixel units.
    pub landmarks: Vec<[f32; 3]>,
    pub frame_w: usize,
    pub frame_h: usize,
    pub head_yaw_deg: f32,
    pub head_pitch_deg: f32,
    pub head_roll_deg: f32,
}

impl GazeEngine {
    /// Load all three models from `support_dir/models/face-landmarker-v1/`. Verifies SHA-256 before loading; a damaged
    /// model is deleted, so the next look-away break downloads it again.
    pub fn load(support_dir: &Path) -> Result<Self, GazeReason> {
        if !verify_models(support_dir) {
            return Err(GazeReason::ModelMissing);
        }
        Self::load_from_dir(&model_dir(support_dir)).map_err(|_| GazeReason::ModelMissing)
    }

    /// Load directly from a directory holding the three `.onnx` files (used in tests and offline benchmarks).
    pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let load_one = |name: &str| Model::load_file(dir.join(name)).map_err(|e| format!("{name}: {e}"));
        Ok(Self {
            detector: load_one("face_detector.onnx")?,
            landmarker: load_one("face_landmarks_detector.onnx")?,
            blendshapes: load_one("face_blendshapes.onnx")?,
            anchors: blazeface_anchors(),
            tracked_roi: None,
            det_buf: vec![0.0; DET_SIZE * DET_SIZE * 3],
            lm_buf: vec![0.0; LM_SIZE * LM_SIZE * 3],
            bs_buf: vec![0.0; BLENDSHAPE_INDICES.len() * 2],
        })
    }

    /// Analyze one packed RGB24 frame (`rgb.len() >= w * h * 3`), with the live 478-point 3D facial geometry when a
    /// face is locked. Never stores or copies the frame past return.
    pub fn analyze_rgb_visual(&mut self, rgb: &[u8], w: usize, h: usize) -> (FrameObservation, Option<FaceMeshFrame>) {
        let mut obs = FrameObservation::default();
        if w < 16 || h < 16 || rgb.len() < w * h * 3 {
            return (obs, None);
        }
        let (luma_mean, luma_std) = frame_luma_stats(rgb, w, h);
        obs.luma_mean = luma_mean;
        obs.luma_std = luma_std;

        // Run face detector only when we do not currently have a face lock.
        let roi = match self.tracked_roi {
            Some(r) => r,
            None => match self.detect_primary_face(rgb, w, h) {
                Some(r) => r,
                None => return (obs, None),
            },
        };

        let Some(lm) = self.run_landmarks(rgb, w, h, roi) else {
            self.tracked_roi = None;
            return (obs, None);
        };
        obs.presence_score = lm.presence;
        if lm.presence < 0.5 {
            self.tracked_roi = None;
            // Re-try detector once on the same frame if previous tracking ROI drifted.
            if let Some(fresh_roi) = self.detect_primary_face(rgb, w, h)
                && let Some(lm2) = self.run_landmarks(rgb, w, h, fresh_roi)
                && lm2.presence >= 0.5
            {
                obs.presence_score = lm2.presence;
                let obs = self.finish_observation(obs, &lm2.crop_lm, &lm2.frame_lm);
                let mesh = build_face_mesh_frame(&lm2, &obs, w, h);
                return (obs, Some(mesh));
            }
            return (obs, None);
        }
        let obs = self.finish_observation(obs, &lm.crop_lm, &lm.frame_lm);
        let mesh = build_face_mesh_frame(&lm, &obs, w, h);
        (obs, Some(mesh))
    }

    fn finish_observation(&mut self, mut obs: FrameObservation, crop_lm: &[[f32; 3]], frame_lm: &[[f32; 2]]) -> FrameObservation {
        obs.face_present = true;
        self.tracked_roi = roi_from_landmarks(frame_lm);
        let (yaw, pitch, roll) = head_pose_from_crop_landmarks(crop_lm);
        obs.head_yaw_deg = yaw;
        obs.head_pitch_deg = pitch;
        obs.head_roll_deg = roll;

        let bs = self.run_blendshapes(frame_lm);
        let ear = eye_aspect_ratio(crop_lm);
        let (iris_yaw, iris_pitch, iris_conf) = iris_gaze_estimate(crop_lm);

        if let Some(bs) = bs {
            let blink = 0.5 * (bs[BS_EYE_BLINK_L] + bs[BS_EYE_BLINK_R]);
            obs.eyes_closed = (blink > 0.58 && ear < 0.21) || blink > 0.78 || ear < 0.13;

            // Blendshape look-left / look-right (in subject coordinates; combine with iris direction).
            let bs_right = 0.5 * (bs[BS_EYE_LOOK_IN_L] + bs[BS_EYE_LOOK_OUT_R]);
            let bs_left = 0.5 * (bs[BS_EYE_LOOK_OUT_L] + bs[BS_EYE_LOOK_IN_R]);
            let bs_up = 0.5 * (bs[BS_EYE_LOOK_UP_L] + bs[BS_EYE_LOOK_UP_R]);
            let bs_down = 0.5 * (bs[BS_EYE_LOOK_DOWN_L] + bs[BS_EYE_LOOK_DOWN_R]);

            // Agreement between left/right eye blendshapes detects glasses glare / single-eye occlusion.
            let lr_disagree = (bs[BS_EYE_LOOK_OUT_L] - bs[BS_EYE_LOOK_IN_R]).abs().max((bs[BS_EYE_LOOK_IN_L] - bs[BS_EYE_LOOK_OUT_R]).abs());
            let bs_conf = (1.0 - lr_disagree * 1.4).clamp(0.2, 1.0);
            obs.eye_confidence = (0.5 * iris_conf + 0.5 * bs_conf).clamp(0.0, 1.0);

            // Scale blendshapes (~0..1) into approximate eye-in-head degrees (~24 deg full excursion).
            let bs_yaw = (bs_right - bs_left) * 24.0;
            let bs_pitch = (bs_up - bs_down) * 20.0;
            obs.eye_yaw_deg = 0.55 * bs_yaw + 0.45 * iris_yaw;
            obs.eye_pitch_deg = 0.65 * bs_pitch + 0.35 * iris_pitch;
        } else {
            obs.eyes_closed = ear < 0.15;
            obs.eye_confidence = iris_conf;
            obs.eye_yaw_deg = iris_yaw;
            obs.eye_pitch_deg = iris_pitch;
        }
        obs
    }

    fn detect_primary_face(&mut self, rgb: &[u8], w: usize, h: usize) -> Option<FaceRoi> {
        let (pad_x, pad_y) = letterbox_rgb_to_nhwc_neg1_1(rgb, w, h, DET_SIZE, &mut self.det_buf);
        let input_id = *self.detector.input_ids().first()?;
        let output_ids = self.detector.output_ids().to_vec();
        let tensor = TensorView::from_data(&[1, DET_SIZE, DET_SIZE, 3], self.det_buf.as_slice());
        let outs = self.detector.run(vec![(input_id, tensor.into())], &output_ids, None).ok()?;
        let (mut regs, mut scores) = (None, None);
        for o in &outs {
            if let Value::FloatTensor(t) = o {
                let shape = t.shape();
                if shape.last() == Some(&16) {
                    regs = Some(t);
                } else if shape.last() == Some(&1) {
                    scores = Some(t);
                }
            }
        }
        let (regs, scores) = (regs?, scores?);
        let regs_slice: Vec<f32> = regs.iter().copied().collect();
        let scores_slice: Vec<f32> = scores.iter().copied().collect();

        let scale_x = (1.0 - 2.0 * pad_x).max(1e-4);
        let scale_y = (1.0 - 2.0 * pad_y).max(1e-4);
        let mut raw = Vec::new();
        for (i, anchor) in self.anchors.iter().enumerate() {
            let logit = scores_slice.get(i).copied().unwrap_or(-100.0).clamp(-100.0, 100.0);
            let score = sigmoid(logit);
            if score < 0.5 {
                continue;
            }
            let base = i * 16;
            if base + 16 > regs_slice.len() {
                break;
            }
            let r = &regs_slice[base..base + 16];
            let cx = (r[0] / 128.0 + anchor[0] - pad_x) / scale_x;
            let cy = (r[1] / 128.0 + anchor[1] - pad_y) / scale_y;
            let bw = (r[2] / 128.0) / scale_x;
            let bh = (r[3] / 128.0) / scale_y;
            let mut kp = [[0.0f32; 2]; 6];
            for k in 0..6 {
                kp[k] = [
                    (r[4 + 2 * k] / 128.0 + anchor[0] - pad_x) / scale_x,
                    (r[5 + 2 * k] / 128.0 + anchor[1] - pad_y) / scale_y,
                ];
            }
            let det = Detection { score, xmin: cx - bw * 0.5, ymin: cy - bh * 0.5, xmax: cx + bw * 0.5, ymax: cy + bh * 0.5, kp };
            // Reject tiny distant background faces (< 8% of frame width).
            if det.xmax - det.xmin >= 0.08 {
                raw.push(det);
            }
        }
        let merged = weighted_nms(raw, 0.3);
        let best = merged.into_iter().max_by(|a, b| {
            let rank = |d: &Detection| {
                let cx = 0.5 * (d.xmin + d.xmax);
                let cy = 0.5 * (d.ymin + d.ymax);
                let center_dist = ((cx - 0.5).powi(2) + (cy - 0.5).powi(2)).sqrt();
                let center_w = (1.2 - center_dist).max(0.2);
                d.area() * center_w
            };
            rank(a).total_cmp(&rank(b))
        })?;

        let (fw, fh) = (w as f32, h as f32);
        let cx = 0.5 * (best.xmin + best.xmax) * fw;
        let cy = 0.5 * (best.ymin + best.ymax) * fh;
        let bw = (best.xmax - best.xmin) * fw;
        let bh = (best.ymax - best.ymin) * fh;
        let size = bw.max(bh) * 1.5;
        let dx = (best.kp[1][0] - best.kp[0][0]) * fw;
        let dy = (best.kp[1][1] - best.kp[0][1]) * fh;
        let rotation = dy.atan2(dx);
        Some(FaceRoi { cx, cy, size, rotation })
    }

    fn run_landmarks(&mut self, rgb: &[u8], w: usize, h: usize, roi: FaceRoi) -> Option<LandmarksOut> {
        crop_rotated_rgb_to_nhwc_0_1(rgb, w, h, roi, LM_SIZE, &mut self.lm_buf);
        let input_id = *self.landmarker.input_ids().first()?;
        let output_ids = self.landmarker.output_ids().to_vec();
        let tensor = TensorView::from_data(&[1, LM_SIZE, LM_SIZE, 3], self.lm_buf.as_slice());
        let outs = self.landmarker.run(vec![(input_id, tensor.into())], &output_ids, None).ok()?;

        let mut lm_flat: Option<Vec<f32>> = None;
        let mut presence_logit: Option<f32> = None;
        for o in &outs {
            if let Value::FloatTensor(t) = o {
                let len = t.len();
                if len == NUM_LANDMARKS * 3 {
                    lm_flat = Some(t.iter().copied().collect());
                } else if len == 1 && presence_logit.is_none() {
                    // `Identity_1` (shape [1,1,1,1]) comes before `Identity_2` (tongue_out, [1,1]).
                    if t.ndim() >= 3 {
                        presence_logit = t.iter().next().copied();
                    }
                }
            }
        }
        let flat = lm_flat?;
        let presence = presence_logit.map_or(0.0, |v| sigmoid(v.clamp(-80.0, 80.0)));
        let cos = roi.rotation.cos();
        let sin = roi.rotation.sin();
        let scale = roi.size / LM_SIZE as f32;
        let half = LM_SIZE as f32 * 0.5;

        let mut crop_lm = Vec::with_capacity(NUM_LANDMARKS);
        let mut frame_lm = Vec::with_capacity(NUM_LANDMARKS);
        for &[x, y, z] in flat.as_chunks::<3>().0 {
            crop_lm.push([x, y, z]);
            let lx = (x - half) * scale;
            let ly = (y - half) * scale;
            let fx = roi.cx + lx * cos - ly * sin;
            let fy = roi.cy + lx * sin + ly * cos;
            frame_lm.push([fx, fy]);
        }
        Some(LandmarksOut { presence, scale, crop_lm, frame_lm })
    }

    fn run_blendshapes(&mut self, frame_lm: &[[f32; 2]]) -> Option<[f32; 52]> {
        if frame_lm.len() < NUM_LANDMARKS {
            return None;
        }
        for (i, &idx) in BLENDSHAPE_INDICES.iter().enumerate() {
            self.bs_buf[2 * i] = frame_lm[idx][0];
            self.bs_buf[2 * i + 1] = frame_lm[idx][1];
        }
        let input_id = *self.blendshapes.input_ids().first()?;
        let output_ids = self.blendshapes.output_ids().to_vec();
        let tensor = TensorView::from_data(&[1, BLENDSHAPE_INDICES.len(), 2], self.bs_buf.as_slice());
        let outs = self.blendshapes.run(vec![(input_id, tensor.into())], &output_ids, None).ok()?;
        let Some(Value::FloatTensor(t)) = outs.first() else { return None };
        if t.len() < 52 {
            return None;
        }
        let mut out = [0.0f32; 52];
        for (dst, src) in out.iter_mut().zip(t.iter().copied()) {
            *dst = src;
        }
        Some(out)
    }
}

fn build_face_mesh_frame(lm: &LandmarksOut, obs: &FrameObservation, frame_w: usize, frame_h: usize) -> FaceMeshFrame {
    let mut landmarks = Vec::with_capacity(NUM_LANDMARKS);
    for (f2, c3) in lm.frame_lm.iter().zip(lm.crop_lm.iter()) {
        landmarks.push([f2[0], f2[1], c3[2] * lm.scale]);
    }
    FaceMeshFrame {
        landmarks,
        frame_w,
        frame_h,
        head_yaw_deg: obs.head_yaw_deg,
        head_pitch_deg: obs.head_pitch_deg,
        head_roll_deg: obs.head_roll_deg,
    }
}

fn roi_from_landmarks(frame_lm: &[[f32; 2]]) -> Option<FaceRoi> {
    if frame_lm.len() < NUM_LANDMARKS {
        return None;
    }
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for p in frame_lm.iter().take(468) {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }
    let size = (max_x - min_x).max(max_y - min_y) * 1.5;
    if !size.is_finite() || size < 16.0 {
        return None;
    }
    let dx = frame_lm[263][0] - frame_lm[33][0];
    let dy = frame_lm[263][1] - frame_lm[33][1];
    Some(FaceRoi { cx: 0.5 * (min_x + max_x), cy: 0.5 * (min_y + max_y), size, rotation: dy.atan2(dx) })
}

/// 3D head pose `(yaw_deg, pitch_deg, roll_deg)` from MediaPipe crop-space 3D landmarks.
/// Uses rigid upper-face/mid-face landmarks (`33, 263, 234, 454, 10, 152`), unaffected by blinks or glasses.
/// Sign convention is user-centric (unmirrored camera): `+yaw` = user turned to their right (`-x` in image),
/// `-yaw` = user turned to their left (`+x` in image), `+pitch` = looking up, `-pitch` = looking down.
pub fn head_pose_from_crop_landmarks(lm: &[[f32; 3]]) -> (f32, f32, f32) {
    if lm.len() < 468 {
        return (0.0, 0.0, 0.0);
    }
    // Average outer eye corners + cheek edges for a stable viewer-left-to-right horizontal axis (+x).
    let left_pt = avg3(lm[33], lm[234]);
    let right_pt = avg3(lm[263], lm[454]);
    let right_axis = norm3(sub3(right_pt, left_pt));
    // Forehead top (10) to chin (152) for the vertical down axis (+y).
    let down_raw = norm3(sub3(lm[152], lm[10]));
    // Outward face normal pointing toward the camera (-z when straight ahead): down x right.
    let fwd = norm3(cross3(down_raw, right_axis));
    // Guard against degenerate cross product.
    if dot3(fwd, fwd) < 0.5 {
        return (0.0, 0.0, 0.0);
    }
    // User turning to their own right rotates the face normal toward -x in an unmirrored camera image.
    let yaw = (-fwd[0]).atan2(-fwd[2]).to_degrees();
    let pitch = (-fwd[1]).atan2(fwd[0].hypot(fwd[2])).to_degrees();
    let roll = right_axis[1].atan2(right_axis[0]).to_degrees();
    (yaw, pitch, roll)
}

/// Average geometric Eye Aspect Ratio across both eyes. Open eyes ~0.24-0.34, closed < 0.15.
fn eye_aspect_ratio(lm: &[[f32; 3]]) -> f32 {
    if lm.len() < 468 {
        return 0.3;
    }
    let ear = |outer: usize, inner: usize, top: usize, bot: usize| {
        let w = dist2(lm[outer], lm[inner]).max(1e-4);
        let h = dist2(lm[top], lm[bot]);
        h / w
    };
    0.5 * (ear(33, 133, 159, 145) + ear(362, 263, 386, 374))
}

/// Iris-within-eye-box gaze estimate `(eye_yaw_deg, eye_pitch_deg, confidence)`.
fn iris_gaze_estimate(lm: &[[f32; 3]]) -> (f32, f32, f32) {
    if lm.len() < NUM_LANDMARKS {
        return (0.0, 0.0, 0.0);
    }
    let ratio = |outer: usize, inner: usize, top: usize, bot: usize, iris: usize| -> Option<(f32, f32)> {
        let w = (lm[inner][0] - lm[outer][0]).abs();
        let h = (lm[bot][1] - lm[top][1]).abs();
        if w < 3.0 || h < 1.2 {
            return None;
        }
        let xmin = lm[outer][0].min(lm[inner][0]);
        let ymin = lm[top][1].min(lm[bot][1]);
        let rx = (lm[iris][0] - xmin) / w;
        let ry = (lm[iris][1] - ymin) / h;
        Some((rx, ry))
    };
    let l = ratio(33, 133, 159, 145, 468);
    let r = ratio(362, 263, 386, 374, 473);
    match (l, r) {
        (Some((lx, ly)), Some((rx, ry))) => {
            let valid = (0.05..=0.95).contains(&lx) && (0.05..=0.95).contains(&rx);
            let agree = 1.0 - ((lx - rx).abs() * 2.5).clamp(0.0, 1.0);
            let conf = if valid { agree } else { 0.15 };
            // User looking to their own right shifts irises toward -x in an unmirrored camera image.
            let hx = 0.5 - 0.5 * (lx + rx);
            let vy = 0.5 - 0.5 * (ly + ry);
            (hx * 55.0, vy * 35.0, conf)
        }
        _ => (0.0, 0.0, 0.0),
    }
}

fn weighted_nms(mut dets: Vec<Detection>, iou_thresh: f32) -> Vec<Detection> {
    dets.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept = Vec::new();
    while let Some(first) = dets.first().copied() {
        let mut cluster = Vec::new();
        let mut rest = Vec::new();
        for d in dets {
            if first.iou(&d) > iou_thresh {
                cluster.push(d);
            } else {
                rest.push(d);
            }
        }
        dets = rest;
        let mut wsum = 0.0f32;
        let (mut xmin, mut ymin, mut xmax, mut ymax) = (0.0, 0.0, 0.0, 0.0);
        let mut kp = [[0.0f32; 2]; 6];
        for c in &cluster {
            wsum += c.score;
            xmin += c.xmin * c.score;
            ymin += c.ymin * c.score;
            xmax += c.xmax * c.score;
            ymax += c.ymax * c.score;
            for (dst, src) in kp.iter_mut().zip(&c.kp) {
                dst[0] += src[0] * c.score;
                dst[1] += src[1] * c.score;
            }
        }
        if wsum > 0.0 {
            for p in &mut kp {
                p[0] /= wsum;
                p[1] /= wsum;
            }
            kept.push(Detection { score: first.score, xmin: xmin / wsum, ymin: ymin / wsum, xmax: xmax / wsum, ymax: ymax / wsum, kp });
        }
    }
    kept
}

fn letterbox_rgb_to_nhwc_neg1_1(rgb: &[u8], w: usize, h: usize, dst: usize, out: &mut [f32]) -> (f32, f32) {
    out.fill(-1.0);
    let scale = (dst as f32 / w as f32).min(dst as f32 / h as f32);
    let new_w = (w as f32 * scale).round().max(1.0) as usize;
    let new_h = (h as f32 * scale).round().max(1.0) as usize;
    let ox = (dst - new_w) / 2;
    let oy = (dst - new_h) / 2;
    for y in 0..new_h {
        let sy = ((y as f32 + 0.5) / scale - 0.5).clamp(0.0, (h - 1) as f32);
        for x in 0..new_w {
            let sx = ((x as f32 + 0.5) / scale - 0.5).clamp(0.0, (w - 1) as f32);
            let [r, g, b] = sample_bilinear_rgb(rgb, w, h, sx, sy);
            let base = ((y + oy) * dst + (x + ox)) * 3;
            out[base] = r / 127.5 - 1.0;
            out[base + 1] = g / 127.5 - 1.0;
            out[base + 2] = b / 127.5 - 1.0;
        }
    }
    (ox as f32 / dst as f32, oy as f32 / dst as f32)
}

fn crop_rotated_rgb_to_nhwc_0_1(rgb: &[u8], w: usize, h: usize, roi: FaceRoi, dst: usize, out: &mut [f32]) {
    let cos = roi.rotation.cos();
    let sin = roi.rotation.sin();
    let scale = roi.size / dst as f32;
    let half = dst as f32 * 0.5;
    for y in 0..dst {
        let ly = (y as f32 + 0.5 - half) * scale;
        for x in 0..dst {
            let lx = (x as f32 + 0.5 - half) * scale;
            let sx = roi.cx + lx * cos - ly * sin;
            let sy = roi.cy + lx * sin + ly * cos;
            let base = (y * dst + x) * 3;
            if sx < 0.0 || sy < 0.0 || sx >= (w - 1) as f32 || sy >= (h - 1) as f32 {
                out[base] = 0.0;
                out[base + 1] = 0.0;
                out[base + 2] = 0.0;
            } else {
                let [r, g, b] = sample_bilinear_rgb(rgb, w, h, sx, sy);
                out[base] = r / 255.0;
                out[base + 1] = g / 255.0;
                out[base + 2] = b / 255.0;
            }
        }
    }
}

#[inline]
fn sample_bilinear_rgb(rgb: &[u8], w: usize, h: usize, sx: f32, sy: f32) -> [f32; 3] {
    let x0 = sx.floor() as usize;
    let y0 = sy.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = sx - x0 as f32;
    let fy = sy - y0 as f32;
    let p = |x: usize, y: usize| -> [f32; 3] {
        let i = (y * w + x) * 3;
        [rgb[i] as f32, rgb[i + 1] as f32, rgb[i + 2] as f32]
    };
    let c00 = p(x0, y0);
    let c10 = p(x1, y0);
    let c01 = p(x0, y1);
    let c11 = p(x1, y1);
    let mut out = [0.0f32; 3];
    for ch in 0..3 {
        let top = c00[ch] + (c10[ch] - c00[ch]) * fx;
        let bot = c01[ch] + (c11[ch] - c01[ch]) * fx;
        out[ch] = top + (bot - top) * fy;
    }
    out
}

/// Fast subsampled brightness mean & std-dev to separate covered/dark cameras from live empty frames.
pub fn frame_luma_stats(rgb: &[u8], w: usize, h: usize) -> (f32, f32) {
    let step_x = (w / 32).max(1);
    let step_y = (h / 24).max(1);
    let (mut sum, mut sum2, mut n) = (0.0f64, 0.0f64, 0u64);
    let mut y = 0;
    while y < h {
        let mut x = 0;
        while x < w {
            let i = (y * w + x) * 3;
            if i + 2 < rgb.len() {
                let luma = 0.299 * rgb[i] as f64 + 0.587 * rgb[i + 1] as f64 + 0.114 * rgb[i + 2] as f64;
                sum += luma;
                sum2 += luma * luma;
                n += 1;
            }
            x += step_x;
        }
        y += step_y;
    }
    if n == 0 {
        return (0.0, 0.0);
    }
    let mean = sum / n as f64;
    let var = (sum2 / n as f64 - mean * mean).max(0.0);
    (mean as f32, var.sqrt() as f32)
}

#[inline]
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

#[inline]
fn avg3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2])]
}

#[inline]
fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

#[inline]
fn norm3(a: [f32; 3]) -> [f32; 3] {
    let l = dot3(a, a).sqrt();
    if l > 1e-6 { [a[0] / l, a[1] / l, a[2] / l] } else { [0.0, 0.0, 0.0] }
}

#[inline]
fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// What a `--test` copy shows in place of the webcam: the state `LIVAE_TEST_GAZE` names.
pub fn test_state(name: Option<&str>) -> GazeState {
    match name {
        Some("away") => GazeState::LookingAway,
        Some("down") => GazeState::GlancingDown,
        Some("dark") => GazeState::Degraded(GazeReason::TooDark),
        Some("denied") => GazeState::Degraded(GazeReason::Denied),
        Some("starting") => GazeState::Starting,
        _ => GazeState::LookingAtScreen,
    }
}

// ---- Temporal Schmitt-trigger classifier (`LookAwayFilter`) ----------------------------------------------------

/// Multi-monitor layout hint relative to the primary/camera display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MonitorLayout {
    pub extra_left: bool,
    pub extra_right: bool,
}

#[derive(Clone, Debug)]
pub struct LookAwayFilter {
    layout: MonitorLayout,
    started_at: f64,
    ready_at: Option<f64>,
    last_frame_at: Option<f64>,
    state: GazeState,
    /// Candidate next state and when it first became continuously active.
    pending: Option<(GazeState, f64)>,
    /// When continuous eyelid closure began (filters normal 150-300 ms blinks).
    eyes_closed_since: Option<f64>,
    /// When an apparent open-eye glitch began during closed-eye rest (absorbs 1-frame noise).
    eyes_open_since: Option<f64>,
    /// When dark/uniform no-face frames began (separates dark/covered lens from walking away).
    dark_since: Option<f64>,
}

impl LookAwayFilter {
    /// Warmup grace for webcam auto-exposure after opening.
    pub const WARMUP_SECS: f64 = 0.7;
    /// Grace while model loads and camera initializes before declaring `Stalled`.
    pub const STARTUP_GRACE_SECS: f64 = 4.0;
    /// Debounce before resuming countdown (AtScreen -> LookingAway).
    pub const ENTER_AWAY_SECS: f64 = 0.40;
    /// Debounce before pausing countdown (LookingAway -> AtScreen/GlancingDown).
    pub const EXIT_AWAY_SECS: f64 = 0.35;
    /// Continuous eye closure needed to count as resting (ignores blinks).
    pub const CLOSED_EYES_SECS: f64 = 0.70;
    /// Continuous open-eye duration required to break an active eyes-closed stretch (absorbs 1-frame misreads).
    pub const OPEN_EYES_GRACE_SECS: f64 = 0.25;
    /// Sustained dark/flat frames before declaring `Degraded(TooDark)`.
    pub const DARK_DEGRADE_SECS: f64 = 1.50;
    /// Frame silence once streaming before declaring `Degraded(Stalled)`.
    pub const STALL_DEGRADE_SECS: f64 = 2.00;

    pub fn new(started_at: f64, layout: MonitorLayout) -> Self {
        Self {
            layout,
            started_at,
            ready_at: None,
            last_frame_at: None,
            state: GazeState::Starting,
            pending: None,
            eyes_closed_since: None,
            eyes_open_since: None,
            dark_since: None,
        }
    }

    /// Feed a hard camera error (denied, unavailable, disconnected).
    pub fn on_error(&mut self, reason: GazeReason) -> GazeState {
        self.state = GazeState::Degraded(reason);
        self.pending = None;
        self.state
    }

    /// Periodic liveness check (called even when frames stop arriving).
    /// Allows `STARTUP_GRACE_SECS` while the camera/model starts up, then `STALL_DEGRADE_SECS` after ready/frames.
    pub fn check_stall_with_ready(&mut self, now: f64, ready: bool) -> GazeState {
        if matches!(self.state, GazeState::Degraded(_)) {
            return self.state;
        }
        if !ready && self.last_frame_at.is_none() {
            if now - self.started_at >= Self::STARTUP_GRACE_SECS {
                self.state = GazeState::Degraded(GazeReason::Stalled);
                self.pending = None;
            }
            return self.state;
        }
        let ready_since = *self.ready_at.get_or_insert(now);
        let ref_t = self.last_frame_at.unwrap_or(ready_since);
        if now - ref_t >= Self::STALL_DEGRADE_SECS {
            self.state = GazeState::Degraded(GazeReason::Stalled);
            self.pending = None;
        }
        self.state
    }

    /// The app's look once a second, from outside the camera's thread: `seen` says a frame came since the last look,
    /// `ready` that the camera is open. Returns the state when frames have stopped.
    pub fn watch(&mut self, now: f64, seen: bool, ready: bool) -> Option<GazeState> {
        if seen {
            // Frames are coming: the wait starts again.
            *self = Self::new(now - Self::WARMUP_SECS, MonitorLayout::default());
            return None;
        }
        let state = self.check_stall_with_ready(now, ready);
        (state == GazeState::Degraded(GazeReason::Stalled)).then_some(state)
    }

    /// Classify one camera observation at `now` (monotonic or wall-clock seconds).
    pub fn update(&mut self, now: f64, obs: FrameObservation) -> GazeState {
        self.last_frame_at = Some(now);
        if matches!(
            self.state,
            GazeState::Degraded(GazeReason::Denied | GazeReason::Unavailable | GazeReason::ModelMissing | GazeReason::ManualTimed)
        ) {
            return self.state;
        }
        if now - self.started_at < Self::WARMUP_SECS {
            return GazeState::Starting;
        }

        let dark_or_covered = obs.luma_mean < 15.0 || obs.luma_std < 3.0;
        if !obs.face_present && dark_or_covered {
            self.eyes_closed_since = None;
            self.eyes_open_since = None;
            let since = *self.dark_since.get_or_insert(now);
            if now - since >= Self::DARK_DEGRADE_SECS {
                self.state = GazeState::Degraded(GazeReason::TooDark);
                self.pending = None;
            }
            return self.state;
        }
        self.dark_since = None;

        // Recover cleanly from TooDark/Stalled if a valid live frame returns.
        if matches!(self.state, GazeState::Degraded(GazeReason::TooDark | GazeReason::Stalled)) {
            self.state = GazeState::LookingAtScreen;
            self.pending = None;
        }

        let raw = self.classify_raw(now, obs);
        if raw == self.state {
            self.pending = None;
            return self.state;
        }

        let needed = match (self.state, raw) {
            (GazeState::Starting, _) => 0.0,
            (_, GazeState::LookingAway) => Self::ENTER_AWAY_SECS,
            (GazeState::LookingAway, _) => Self::EXIT_AWAY_SECS,
            _ => 0.20,
        };

        match self.pending {
            Some((cand, since)) if cand == raw => {
                if now - since >= needed {
                    self.state = raw;
                    self.pending = None;
                }
            }
            _ => {
                if needed <= 0.0 {
                    self.state = raw;
                    self.pending = None;
                } else {
                    self.pending = Some((raw, now));
                }
            }
        }
        self.state
    }

    fn classify_raw(&mut self, now: f64, obs: FrameObservation) -> GazeState {
        if !obs.face_present {
            self.eyes_closed_since = None;
            self.eyes_open_since = None;
            // Healthy live frame with no face: user turned > 80 deg away or stepped away from desk.
            return GazeState::LookingAway;
        }

        // Weight eye-in-head signal by reliability (automatically leans on head pose under glasses glare / dim light).
        let eye_w = if obs.luma_mean < 35.0 { obs.eye_confidence * 0.4 } else { obs.eye_confidence };
        let total_yaw = obs.head_yaw_deg + eye_w * obs.eye_yaw_deg;
        // Top-bezel webcam prior: viewing screen center sits around -8 deg pitch.
        let head_rel_pitch = obs.head_pitch_deg - (-8.0);
        let rel_pitch = (obs.head_pitch_deg + eye_w * obs.eye_pitch_deg) - (-8.0);

        // Check steep downward head pitch BEFORE closed-eye rest: looking down at a phone/keyboard lowers
        // the upper eyelids and drops EAR, so lowered lids while pitched down must stay paused (`GlancingDown`).
        if head_rel_pitch < -22.0 {
            self.eyes_closed_since = None;
            self.eyes_open_since = None;
            return GazeState::GlancingDown;
        }

        // Sustained eye closure (>= 700 ms) counts as genuine accommodative rest.
        // A brief open-eye glitch (< 300 ms, e.g. 1 misread frame) does not reset the closed-eye stretch.
        if obs.eyes_closed {
            self.eyes_open_since = None;
            let since = *self.eyes_closed_since.get_or_insert(now);
            if now - since >= Self::CLOSED_EYES_SECS {
                return GazeState::LookingAway;
            }
        } else if let Some(closed_since) = self.eyes_closed_since {
            let open_since = *self.eyes_open_since.get_or_insert(now);
            if now - open_since >= Self::OPEN_EYES_GRACE_SECS {
                self.eyes_closed_since = None;
                self.eyes_open_since = None;
            } else if now - closed_since >= Self::CLOSED_EYES_SECS {
                return GazeState::LookingAway;
            }
        }

        let was_away = self.state == GazeState::LookingAway;
        let hyst = if was_away { -5.0 } else { 0.0 };

        // Widen horizontal yaw exit on any side with a secondary display.
        let right_thresh = (if self.layout.extra_right { 42.0 } else { 28.0 }) + hyst;
        let left_thresh = (if self.layout.extra_left { 42.0 } else { 28.0 }) + hyst;
        let up_thresh = 18.0 + hyst;

        if total_yaw > right_thresh || total_yaw < -left_thresh || rel_pitch > up_thresh {
            return GazeState::LookingAway;
        }

        // Open-eye downward gaze (eyes pitched down toward keyboard/phone): keep paused.
        if rel_pitch < -22.0 && !obs.eyes_closed {
            return GazeState::GlancingDown;
        }

        GazeState::LookingAtScreen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs_at(yaw: f32, pitch: f32) -> FrameObservation {
        FrameObservation {
            face_present: true,
            presence_score: 0.98,
            head_yaw_deg: yaw,
            head_pitch_deg: pitch,
            eye_confidence: 1.0,
            luma_mean: 110.0,
            luma_std: 42.0,
            ..FrameObservation::default()
        }
    }

    #[test]
    fn blazeface_anchors_count_matches_model_output() {
        let a = blazeface_anchors();
        assert_eq!(a.len(), 896);
        assert!((a[0][0] - 0.5 / 16.0).abs() < 1e-6);
        assert!((a[895][0] - 7.5 / 8.0).abs() < 1e-6);
    }

    #[test]
    fn head_pose_signs_match_frontal_left_right_up_down() {
        let mut lm = vec![[128.0f32, 128.0, 0.0]; 478];
        // Neutral frontal face in crop coordinates (+x right, +y down, -z toward camera).
        let set_pose = |lm: &mut [[f32; 3]], yaw_deg: f32, pitch_deg: f32| {
            // User-centric yaw: +yaw turns user to their own right (normal moves toward -x in unmirrored camera).
            let y = (-yaw_deg).to_radians();
            let p = pitch_deg.to_radians();
            // Right vector rotated around Y axis.
            let rx = y.cos();
            let rz = y.sin();
            // Down vector rotated by pitch around X axis (positive pitch tilts normal up, chin forward -z).
            let dy = p.cos();
            let dz = -p.sin();
            lm[33] = [128.0 - 30.0 * rx, 110.0, -30.0 * rz];
            lm[234] = [128.0 - 50.0 * rx, 128.0, -50.0 * rz];
            lm[263] = [128.0 + 30.0 * rx, 110.0, 30.0 * rz];
            lm[454] = [128.0 + 50.0 * rx, 128.0, 50.0 * rz];
            lm[10] = [128.0, 128.0 - 50.0 * dy, -50.0 * dz];
            lm[152] = [128.0, 128.0 + 50.0 * dy, 50.0 * dz];
        };
        set_pose(&mut lm, 0.0, 0.0);
        let (yaw, pitch, _) = head_pose_from_crop_landmarks(&lm);
        assert!(yaw.abs() < 1.0 && pitch.abs() < 1.0, "neutral: yaw={yaw} pitch={pitch}");

        set_pose(&mut lm, 35.0, 0.0);
        let (yaw, _, _) = head_pose_from_crop_landmarks(&lm);
        assert!(yaw > 25.0, "expected positive right yaw, got {yaw}");

        set_pose(&mut lm, -35.0, 0.0);
        let (yaw, _, _) = head_pose_from_crop_landmarks(&lm);
        assert!(yaw < -25.0, "expected negative left yaw, got {yaw}");

        set_pose(&mut lm, 0.0, 25.0);
        let (_, pitch, _) = head_pose_from_crop_landmarks(&lm);
        assert!(pitch > 15.0, "expected positive upward pitch, got {pitch}");

        set_pose(&mut lm, 0.0, -25.0);
        let (_, pitch, _) = head_pose_from_crop_landmarks(&lm);
        assert!(pitch < -15.0, "expected negative downward pitch, got {pitch}");
    }

    #[test]
    fn iris_gaze_signs_match_user_centric_head_pose_and_blendshapes() {
        let make_eyes = |iris_rx: f32, iris_ry: f32| {
            let mut lm = vec![[128.0f32, 128.0, 0.0]; NUM_LANDMARKS];
            // Image-left eye (user's right eye): x in [80, 110], y in [100, 110]
            lm[33] = [80.0, 105.0, 0.0];
            lm[133] = [110.0, 105.0, 0.0];
            lm[159] = [95.0, 100.0, 0.0];
            lm[145] = [95.0, 110.0, 0.0];
            lm[468] = [80.0 + 30.0 * iris_rx, 100.0 + 10.0 * iris_ry, 0.0];
            // Image-right eye (user's left eye): x in [146, 176], y in [100, 110]
            lm[362] = [146.0, 105.0, 0.0];
            lm[263] = [176.0, 105.0, 0.0];
            lm[386] = [161.0, 100.0, 0.0];
            lm[374] = [161.0, 110.0, 0.0];
            lm[473] = [146.0 + 30.0 * iris_rx, 100.0 + 10.0 * iris_ry, 0.0];
            lm
        };
        // User looks to their own right -> irises shift toward -x (rx < 0.5) -> +yaw.
        let (yaw_r, _, conf_r) = iris_gaze_estimate(&make_eyes(0.2, 0.5));
        assert!(yaw_r > 10.0 && conf_r > 0.9, "expected +yaw for user looking right, got {yaw_r} conf={conf_r}");
        // User looks to their own left -> irises shift toward +x (rx > 0.5) -> -yaw.
        let (yaw_l, _, conf_l) = iris_gaze_estimate(&make_eyes(0.8, 0.5));
        assert!(yaw_l < -10.0 && conf_l > 0.9, "expected -yaw for user looking left, got {yaw_l} conf={conf_l}");
        // User looks up -> irises shift toward -y (ry < 0.5) -> +pitch; down -> -pitch.
        let (_, pitch_u, _) = iris_gaze_estimate(&make_eyes(0.5, 0.2));
        let (_, pitch_d, _) = iris_gaze_estimate(&make_eyes(0.5, 0.8));
        assert!(pitch_u > 5.0 && pitch_d < -5.0, "expected +up / -down, got {pitch_u} / {pitch_d}");
    }

    #[test]
    fn filter_handles_warmup_debounce_glancing_down_blinks_and_closed_eyes() {
        let mut f = LookAwayFilter::new(100.0, MonitorLayout::default());
        // Warmup window stays Starting.
        assert_eq!(f.update(100.2, obs_at(0.0, -8.0)), GazeState::Starting);
        assert_eq!(f.update(100.8, obs_at(0.0, -8.0)), GazeState::LookingAtScreen);

        // Brief blink (300 ms) must NOT trigger LookingAway.
        let mut blink = obs_at(0.0, -8.0);
        blink.eyes_closed = true;
        assert_eq!(f.update(101.0, blink), GazeState::LookingAtScreen);
        assert_eq!(f.update(101.3, blink), GazeState::LookingAtScreen);
        assert_eq!(f.update(101.5, obs_at(0.0, -8.0)), GazeState::LookingAtScreen);

        // Glancing down at phone (-35 deg) pauses as GlancingDown even if lowered upper lids look closed.
        let mut down_lids = obs_at(0.0, -35.0);
        down_lids.eyes_closed = true;
        assert_eq!(f.update(102.0, down_lids), GazeState::LookingAtScreen);
        assert_eq!(f.update(102.3, down_lids), GazeState::GlancingDown);
        assert_eq!(f.update(103.5, down_lids), GazeState::GlancingDown);

        // Sustained eyes closed at neutral head pose (>= 0.70 s closure + 0.40 s debounce) -> LookingAway.
        assert_eq!(f.update(104.0, blink), GazeState::GlancingDown);
        assert_eq!(f.update(104.8, blink), GazeState::GlancingDown); // closure met, starts away debounce
        assert_eq!(f.update(105.3, blink), GazeState::LookingAway);

        // A single misread open frame (166 ms) during closed-eye rest must NOT pause or reset closure.
        assert_eq!(f.update(105.5, obs_at(0.0, -8.0)), GazeState::LookingAway);
        assert_eq!(f.update(105.66, blink), GazeState::LookingAway);
        assert_eq!(f.update(105.83, blink), GazeState::LookingAway);

        // Opening eyes continuously returns to screen after open-grace (0.25 s) + exit debounce (0.35 s).
        assert_eq!(f.update(106.0, obs_at(0.0, -8.0)), GazeState::LookingAway);
        assert_eq!(f.update(106.3, obs_at(0.0, -8.0)), GazeState::LookingAway); // open-grace cleared, starts exit debounce
        assert_eq!(f.update(106.7, obs_at(0.0, -8.0)), GazeState::LookingAtScreen);
    }

    #[test]
    fn filter_startup_grace_prevents_false_stall_during_camera_open() {
        let mut f = LookAwayFilter::new(10.0, MonitorLayout::default());
        assert_eq!(f.check_stall_with_ready(12.5, false), GazeState::Starting);
        assert_eq!(f.check_stall_with_ready(14.1, false), GazeState::Degraded(GazeReason::Stalled));

        // Camera becoming ready at +2.6 s must latch ready_at and allow 2.0 s for the first frame.
        let mut f_late = LookAwayFilter::new(10.0, MonitorLayout::default());
        assert_eq!(f_late.check_stall_with_ready(12.5, false), GazeState::Starting);
        assert_eq!(f_late.check_stall_with_ready(12.6, true), GazeState::Starting);
        assert_eq!(f_late.check_stall_with_ready(14.5, true), GazeState::Starting);
        assert_eq!(f_late.check_stall_with_ready(14.7, true), GazeState::Degraded(GazeReason::Stalled));

        let mut f2 = LookAwayFilter::new(10.0, MonitorLayout::default());
        assert_eq!(f2.update(11.0, obs_at(0.0, -8.0)), GazeState::LookingAtScreen);
        assert_eq!(f2.check_stall_with_ready(12.5, true), GazeState::LookingAtScreen);
        assert_eq!(f2.check_stall_with_ready(13.1, true), GazeState::Degraded(GazeReason::Stalled));
    }

    #[test]
    fn the_apps_look_reports_a_stall_and_a_frame_ends_it() {
        let stalled = Some(GazeState::Degraded(GazeReason::Stalled));
        let mut f = LookAwayFilter::new(10.0, MonitorLayout::default());
        assert_eq!(f.watch(11.0, true, true), None);
        assert_eq!(f.watch(12.0, false, true), None);
        assert_eq!(f.watch(13.0, false, true), None);
        assert_eq!(f.watch(14.0, false, true), stalled, "two seconds without a frame");
        assert_eq!(f.watch(15.0, true, true), None);
        // Never open, with no frame at all: only the longer start is allowed.
        let mut late = LookAwayFilter::new(10.0, MonitorLayout::default());
        assert_eq!(late.watch(13.9, false, false), None);
        assert_eq!(late.watch(14.0, false, false), stalled);
        // An error of its own is not a stall.
        late.on_error(GazeReason::Denied);
        assert_eq!(late.watch(20.0, false, false), None);
        assert_eq!((test_state(Some("away")), test_state(None)), (GazeState::LookingAway, GazeState::LookingAtScreen));
    }

    /// A model of the right size with wrong bytes counted as ready, so every look-away break ran without the camera.
    #[test]
    fn a_damaged_model_is_deleted_to_be_downloaded_again() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(model_dir(dir.path())).unwrap();
        for m in MODELS {
            std::fs::File::create(model_dir(dir.path()).join(m.file)).unwrap().set_len(m.size).unwrap();
        }
        assert!(models_ready(dir.path()), "by their sizes alone");
        assert_eq!(GazeEngine::load(dir.path()).err(), Some(GazeReason::ModelMissing));
        assert!(!models_ready(dir.path()));
        assert_eq!(std::fs::read_dir(model_dir(dir.path())).unwrap().count(), 0);
    }

    #[test]
    fn filter_separates_multi_monitor_and_walking_away_vs_covered_camera() {
        // Extra monitor on the right widens right yaw exit to 42 deg while left stays 28 deg.
        let mut f = LookAwayFilter::new(0.0, MonitorLayout { extra_left: false, extra_right: true });
        assert_eq!(f.update(1.0, obs_at(0.0, -8.0)), GazeState::LookingAtScreen);
        // 34 deg right = looking at side monitor -> stays paused!
        assert_eq!(f.update(1.2, obs_at(34.0, -8.0)), GazeState::LookingAtScreen);
        assert_eq!(f.update(2.0, obs_at(34.0, -8.0)), GazeState::LookingAtScreen);
        // 34 deg left = away from screens -> enters LookingAway!
        assert_eq!(f.update(2.2, obs_at(-34.0, -8.0)), GazeState::LookingAtScreen);
        assert_eq!(f.update(2.7, obs_at(-34.0, -8.0)), GazeState::LookingAway);

        // Covered camera / dark room degrades to TooDark (NOT LookingAway).
        let mut f2 = LookAwayFilter::new(0.0, MonitorLayout::default());
        assert_eq!(f2.update(1.0, obs_at(0.0, -8.0)), GazeState::LookingAtScreen);
        let dark = FrameObservation { face_present: false, luma_mean: 4.0, luma_std: 0.5, ..FrameObservation::default() };
        assert_eq!(f2.update(2.0, dark), GazeState::LookingAtScreen);
        assert_eq!(f2.update(3.6, dark), GazeState::Degraded(GazeReason::TooDark));

        // Healthy lit room with no face (user walked away) -> LookingAway.
        let mut f3 = LookAwayFilter::new(0.0, MonitorLayout::default());
        assert_eq!(f3.update(1.0, obs_at(0.0, -8.0)), GazeState::LookingAtScreen);
        let away = FrameObservation { face_present: false, luma_mean: 115.0, luma_std: 45.0, ..FrameObservation::default() };
        assert_eq!(f3.update(1.2, away), GazeState::LookingAtScreen);
        assert_eq!(f3.update(1.7, away), GazeState::LookingAway);

        // Stalled camera degrades after 1.8 s without frames.
        assert_eq!(f3.check_stall_with_ready(4.0, true), GazeState::Degraded(GazeReason::Stalled));
    }

    #[test]
    fn frame_luma_stats_distinguish_black_from_patterned_frame() {
        let black = vec![0u8; 64 * 48 * 3];
        let (m, s) = frame_luma_stats(&black, 64, 48);
        assert!(m < 1.0 && s < 1.0);
        let mut pattern = vec![40u8; 64 * 48 * 3];
        for y in 0..48 {
            for x in 0..64 {
                if ((x / 8) + (y / 8)) % 2 == 0 {
                    let i = (y * 64 + x) * 3;
                    pattern[i..i + 3].fill(200);
                }
            }
        }
        let (m2, s2) = frame_luma_stats(&pattern, 64, 48);
        assert!(m2 > 100.0 && s2 > 50.0, "m2={m2} s2={s2}");
    }

    #[test]
    #[ignore]
    fn real_face_pipeline_smoke() {
        let models = PathBuf::from(std::env::var("LIVAE_GAZE_MODELS").expect("LIVAE_GAZE_MODELS"));
        let frame_path = PathBuf::from(std::env::var("LIVAE_GAZE_FRAME").expect("LIVAE_GAZE_FRAME"));
        let w: usize = std::env::var("LIVAE_GAZE_W").unwrap().parse().unwrap();
        let h: usize = std::env::var("LIVAE_GAZE_H").unwrap().parse().unwrap();
        let rgb = std::fs::read(&frame_path).expect("read raw rgb");

        // Verify the exact pinned sizes, SHA-256 digests, and `GazeEngine::load` end-to-end.
        let tmp = tempfile::tempdir().expect("tempdir");
        let dest_dir = model_dir(tmp.path());
        std::fs::create_dir_all(&dest_dir).expect("mkdir");
        for spec in MODELS {
            std::fs::copy(models.join(spec.file), dest_dir.join(spec.file)).expect("copy model");
        }
        assert!(models_ready(tmp.path()), "models_ready must pass on real models");
        assert!(verify_models(tmp.path()), "verify_models must pass on real models");

        let mut engine = GazeEngine::load(tmp.path()).expect("load verified models");
        // First call acquires via BlazeFace; second call tracks via previous landmarks ROI.
        let (o1, _) = engine.analyze_rgb_visual(&rgb, w, h);
        let (o2, _) = engine.analyze_rgb_visual(&rgb, w, h);
        eprintln!("frame1: {o1:?}\nframe2: {o2:?}");
        assert!(o1.face_present && o1.presence_score > 0.7, "expected real face on acquisition: {o1:?}");
        assert!(o2.face_present && o2.presence_score > 0.7, "expected real face on tracking: {o2:?}");
    }

    #[test]
    #[ignore]
    fn real_model_download_smoke() {
        let tmp = tempfile::tempdir().expect("tempdir");
        download_models_sync(tmp.path()).expect("download pinned ONNX models");
        assert!(models_ready(tmp.path()));
        assert!(verify_models(tmp.path()));
        let _engine = GazeEngine::load(tmp.path()).expect("load downloaded models");
    }
}
