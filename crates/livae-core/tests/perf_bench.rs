//! Reproducible `hillclimb-optimize` benchmark harness for Livae v0.3.0.
//! Run with: `cargo test --release -p livae-core --test perf_bench -- --ignored --nocapture`

use std::time::Instant;

use livae_core::{blur, gaze::FaceMeshFrame, icons, rangefinder, search};

fn median_us(runs: usize, mut f: impl FnMut()) -> f64 {
    // Warmup
    f();
    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs {
        let t = Instant::now();
        f();
        times.push(t.elapsed().as_secs_f64() * 1e6);
    }
    times.sort_by(|a, b| a.total_cmp(b));
    times[times.len() / 2]
}

fn synthetic_mesh() -> FaceMeshFrame {
    let mut lm = vec![[320.0, 240.0, 0.0]; 478];
    for (i, &idx) in rangefinder::FACE_OVAL.iter().enumerate() {
        let theta = -std::f32::consts::FRAC_PI_2 + (i as f32 / rangefinder::FACE_OVAL.len() as f32) * std::f32::consts::TAU;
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
#[ignore]
fn bench_all() {
    // 1. Blur (1920x1080 panel/veil + 2560x1440 heavy display)
    let (w1, h1) = (1920, 1080);
    let img1: Vec<u8> = (0..w1 * h1 * 4).map(|i| ((i * 73 + 17) & 0xff) as u8).collect();
    let blur_1080 = median_us(7, || {
        let s = blur::blur(&img1, w1, h1, 1.5, 0.7);
        let full = s.full_size(w1, h1, 0.3);
        std::hint::black_box(full);
    });

    let (w2, h2) = (2560, 1440);
    let img2: Vec<u8> = (0..w2 * h2 * 4).map(|i| ((i * 41 + 9) & 0xff) as u8).collect();
    let blur_1440 = median_us(5, || {
        let s = blur::blur(&img2, w2, h2, 2.0, 0.7);
        let full = s.full_size(w2, h2, 0.3);
        std::hint::black_box(full);
    });

    // 2. Rangefinder luma + mirrored BGRA (640x480 webcam frame, 15 Hz hot loop)
    let cam_rgb: Vec<u8> = (0..640 * 480 * 3).map(|i| ((i * 37 + 11) & 0xff) as u8).collect();
    let mesh = synthetic_mesh();
    let mut bgra = Vec::new();
    let rf_frame = median_us(25, || {
        let luma = rangefinder::build_rangefinder_luma(&cam_rgb, 640, 480, Some(&mesh));
        rangefinder::luma_to_mirrored_bgra(&luma, &mut bgra);
        std::hint::black_box(&bgra);
    });

    // 3. Launcher search (`rank_words_scored` over 500 items x 20 queries)
    let items: Vec<(String, String)> = (0..500)
        .map(|i| {
            (
                format!("Application Module Number {i:03} Studio Pro"),
                format!("utility tool productivity editor system window settings {i}"),
            )
        })
        .collect();
    let queries = ["app", "stu", "mod 24", "pro", "sett", "win", "ed", "xyz", "num 4", "ut"];
    let search_words = median_us(15, || {
        for q in &queries {
            let r = search::rank_words_scored(q, &items, |i| (i % 7) as u32);
            std::hint::black_box(r);
        }
    });

    // 4. Clipboard search (`Cache::rank` over 500 realistic clips x 10 queries)
    let clips: Vec<String> = (0..500)
        .map(|i| format!("https://github.com/futureissustainable/livae/pull/{i} — release note line item with details and benchmark numbers {i}"))
        .collect();
    let mut cache = search::Cache::default();
    let _ = cache.rank("livae", &clips, |_| 0); // warm cache
    let search_clip = median_us(15, || {
        for q in &["livae", "pull 4", "bench", "fut", "note", "xyz", "rel", "123", "num", "gh"] {
            let r = cache.rank(q, &clips, |i| (i % 3) as u32);
            std::hint::black_box(r);
        }
    });

    // 5. Icon rendering (20 icons repeated 5x as during menu/scene/UI rebuilds)
    let subset = &icons::Icon::ALL[..20];
    let icon_batch = median_us(7, || {
        for _ in 0..5 {
            for &ic in subset {
                let img = icons::icon(ic, 32, [0xe6, 0xe8, 0xea]);
                std::hint::black_box(img);
            }
        }
    });

    println!("BENCH blur_1080_ms={:.3}", blur_1080 / 1000.0);
    println!("BENCH blur_1440_ms={:.3}", blur_1440 / 1000.0);
    println!("BENCH rf_frame_us={:.1}", rf_frame);
    println!("BENCH search_words_10q_us={:.1}", search_words);
    println!("BENCH search_clip_10q_us={:.1}", search_clip);
    println!("BENCH icons_100x_us={:.1}", icon_batch);
}
