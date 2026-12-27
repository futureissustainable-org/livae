//! `still OUT.ppm [hour] [day] [cover] [still|0|1|2] [frames] [sun day]`: one frame, for looking at and for comparing with the design.
use livae_light::{Gpu, Grade, Moment, Pane};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize, or: f64| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(or);
    let m = Moment { hour: n(1, 17.0), day: n(2, 263.0) as u32, sun: n(6, n(2, 263.0)), cover: n(3, 0.16), utc: if (87.0..298.0).contains(&n(2, 263.0)) { 3.0 } else { 2.0 }, ..Moment::default() };
    let grade = match a.get(4).map(String::as_str) {
        None | Some("still") => Grade::still(1.0),
        Some(s) => Grade::moving(1.0, s.parse().unwrap_or(0)),
    };
    let start = std::time::Instant::now();
    let mut gpu = Gpu::new(true).expect("a graphics card");
    eprintln!("{} ready in {:?}", gpu.adapter, start.elapsed());
    let mut last = None;
    for _ in 0..n(5, 1.0) as usize {
        let t = std::time::Instant::now();
        last = Some(gpu.draw(Pane::Evening, 520.0, &m, &grade).expect("a frame"));
        eprintln!("frame in {:?}", t.elapsed());
    }
    let (sizes, px) = last.unwrap();
    let mut out = format!("P6 {} {} 255\n", sizes.out.0, sizes.out.1).into_bytes();
    out.extend(px.chunks(4).flat_map(|p| [p[2], p[1], p[0]]));
    std::fs::write(&a[0], out).unwrap();
}
