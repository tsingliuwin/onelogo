//! 几何目检：把若干构图渲染成 PNG 到 target/geom-tests/，供直接看图核对细分是否正确。

use easylogo::color::Rgb;
use easylogo::export::png::{render, RenderOptions};
use easylogo::geometry::{Arrangement, Boundary, Curve, Pt, Rect};

fn board() -> Rect {
    Rect::from_xywh(0.0, 0.0, 1000.0, 1000.0)
}

fn c(x: f64, y: f64) -> Pt {
    Pt::new(x, y)
}

/// 按面序号取色（跳过调色板里的白色）。
fn by_index(i: usize) -> Option<Rgb> {
    let p = Rgb::palette();
    Some(p[i % (p.len() - 1)])
}

fn out_dir() -> std::path::PathBuf {
    let target = std::env::var("CARGO_TARGET_DIR")
        .unwrap_or_else(|_| format!("{}/target", env!("CARGO_MANIFEST_DIR")));
    let dir = std::path::PathBuf::from(target).join("geom-tests");
    std::fs::create_dir_all(&dir).expect("create geom-tests dir");
    dir
}

fn write(name: &str, arr: &Arrangement, fill_of: impl Fn(usize) -> Option<Rgb>) {
    let pixmap = render(arr, fill_of, &RenderOptions::square(600));
    let path = out_dir().join(name);
    std::fs::write(&path, pixmap.encode_png().expect("encode png")).expect("write png");
    println!("{}: {} faces -> {}", name, arr.faces.len(), path.display());
}

fn overlapping_circles(center: Pt, r: f64, cols: usize, rows: usize) -> Vec<Boundary> {
    let mut bs = Vec::new();
    let dx = r;
    let dy = r * 3.0f64.sqrt() / 2.0;
    let x0 = center.x - (cols as f64 - 1.0) * dx / 2.0;
    let y0 = center.y - (rows as f64 - 1.0) * dy / 2.0;
    for row in 0..rows {
        for col in 0..cols {
            let x = x0 + col as f64 * dx + if row % 2 == 1 { dx / 2.0 } else { 0.0 };
            let y = y0 + row as f64 * dy;
            bs.push(Boundary::circle(c(x, y), r));
        }
    }
    bs
}

fn ngon(center: Pt, r: f64, n: usize, rot: f64) -> Boundary {
    let pts: Vec<Pt> = (0..n)
        .map(|i| {
            let th = rot + std::f64::consts::TAU * i as f64 / n as f64;
            c(center.x + r * th.cos(), center.y + r * th.sin())
        })
        .collect();
    Boundary::polygon(&pts)
}

/// 星形多边形 {n/k}：顶点每隔 k 个相连。
fn star(center: Pt, r: f64, n: usize, k: usize, rot: f64) -> Boundary {
    let v: Vec<Pt> = (0..n)
        .map(|i| {
            let th = rot + std::f64::consts::TAU * i as f64 / n as f64;
            c(center.x + r * th.cos(), center.y + r * th.sin())
        })
        .collect();
    Boundary::polygon(&(0..n).map(|i| v[(k * i) % n]).collect::<Vec<_>>())
}

#[test]
fn render_gallery() {
    // 1. 重叠圆阵（生命之花式）
    let arr = Arrangement::build(board(), &overlapping_circles(c(500.0, 500.0), 100.0, 3, 3));
    write("01_overlapping_circles.png", &arr, by_index);

    // 2. 圆与直线相切 + 贯穿线
    let arr = Arrangement::build(
        board(),
        &[
            Boundary::open(vec![Curve::line(c(0.0, 500.0), c(1000.0, 500.0))]),
            Boundary::circle(c(500.0, 300.0), 200.0),
            Boundary::open(vec![Curve::line(c(300.0, 0.0), c(300.0, 1000.0))]),
        ],
    );
    write("02_tangent_and_cross.png", &arr, by_index);

    // 3. 五角星 + 外接五边形（11 块内部区域）
    let arr = Arrangement::build(
        board(),
        &[
            star(c(500.0, 500.0), 400.0, 5, 2, -std::f64::consts::FRAC_PI_2),
            ngon(c(500.0, 500.0), 400.0, 5, -std::f64::consts::FRAC_PI_2),
        ],
    );
    write("03_pentagram.png", &arr, by_index);

    // 4. 圆内接正方形 + 旋转 45° 的正方形 + 同心圆
    let arr = Arrangement::build(
        board(),
        &[
            Boundary::circle(c(500.0, 500.0), 400.0),
            Boundary::circle(c(500.0, 500.0), 300.0),
            ngon(c(500.0, 500.0), 300.0, 4, 0.0),
            ngon(c(500.0, 500.0), 300.0, 4, std::f64::consts::FRAC_PI_4),
        ],
    );
    write("04_squares_in_circle.png", &arr, by_index);

    // 5. 大圆越过画板边界 + 六边形网格感
    let arr = Arrangement::build(
        board(),
        &[
            Boundary::circle(c(0.0, 0.0), 350.0),
            Boundary::circle(c(1000.0, 1000.0), 350.0),
            ngon(c(500.0, 500.0), 250.0, 6, 0.0),
            Boundary::open(vec![Curve::line(c(500.0, 0.0), c(500.0, 1000.0))]),
        ],
    );
    write("05_crossing_board.png", &arr, by_index);
}

#[test]
fn render_sample() {
    let doc = easylogo::model::samples::mandala();
    let arr = doc.arrangement.clone();
    let pixmap = easylogo::export::png::render(
        &arr,
        |i| doc.fill_color_of_face(i),
        &RenderOptions::square(600),
    );
    let path = out_dir().join("06_sample_mandala.png");
    std::fs::write(&path, pixmap.encode_png().unwrap()).unwrap();
    println!("06_sample_mandala.png -> {}", path.display());
}
