use easylogo::geometry::{Arrangement, Boundary, Curve, Pt, Rect};

fn board() -> Rect {
    Rect::from_xywh(0.0, 0.0, 1000.0, 1000.0)
}

fn ngon(center: Pt, r: f64, n: usize, rot: f64) -> Boundary {
    let pts: Vec<Pt> = (0..n)
        .map(|i| {
            let th = rot + std::f64::consts::TAU * i as f64 / n as f64;
            Pt::new(center.x + r * th.cos(), center.y + r * th.sin())
        })
        .collect();
    Boundary::polygon(&pts)
}

/// 简单 LCG，保证可复现。
struct Lcg(u64);
impl Lcg {
    fn next_f64(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
    }
}

fn check_partition(name: &str, bs: &[Boundary]) {
    let a = Arrangement::build(board(), bs);
    // 面积守恒
    let total: f64 = a.faces.iter().map(|f| f.area).sum();
    assert!((total - 1e6).abs() < 1e-3, "{name}: total area {total}");
    // 每个面的代表点落在自己内部
    for (i, f) in a.faces.iter().enumerate() {
        assert!(f.contains(&a.pieces, f.sample), "{name}: face {i} does not contain its sample");
        assert_eq!(a.face_at(f.sample), Some(i), "{name}: sample of face {i} locates to another face");
    }
    // 随机采样：画板内每个点恰好属于一个面
    let mut rng = Lcg(42);
    let mut multi = 0;
    let mut none = 0;
    for _ in 0..20000 {
        let p = Pt::new(rng.next_f64() * 1000.0, rng.next_f64() * 1000.0);
        let owners: Vec<usize> = (0..a.faces.len())
            .filter(|&i| a.faces[i].contains(&a.pieces, p))
            .collect();
        if owners.len() > 1 {
            multi += 1;
            if multi <= 5 {
                eprintln!("{name}: point ({:.3},{:.3}) in faces {:?}", p.x, p.y, owners);
            }
        } else if owners.is_empty() {
            none += 1;
            if none <= 5 {
                eprintln!("{name}: point ({:.3},{:.3}) in no face", p.x, p.y);
            }
        }
    }
    assert_eq!(multi, 0, "{name}: {multi} points belong to several faces");
    assert_eq!(none, 0, "{name}: {none} points belong to no face");
    eprintln!("{name}: {} faces OK", a.faces.len());
}

#[test]
fn squares_in_circle_partition() {
    let c = Pt::new(500.0, 500.0);
    check_partition(
        "squares",
        &[
            Boundary::circle(c, 400.0),
            Boundary::circle(c, 300.0),
            ngon(c, 300.0, 4, 0.0),
            ngon(c, 300.0, 4, std::f64::consts::FRAC_PI_4),
        ],
    );
}

#[test]
fn crossing_board_partition() {
    let c = Pt::new(500.0, 500.0);
    check_partition(
        "crossing",
        &[
            Boundary::circle(Pt::new(0.0, 0.0), 350.0),
            Boundary::circle(Pt::new(1000.0, 1000.0), 350.0),
            ngon(c, 250.0, 6, 0.0),
            Boundary::open(vec![Curve::line(Pt::new(500.0, 0.0), Pt::new(500.0, 1000.0))]),
        ],
    );
}
