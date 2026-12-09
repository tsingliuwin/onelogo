//! 造型（motif）：用圆、直线、矩形、正多边形这些构建图形拼出的常用形状——圆、圆环、
//! 弧线、扇形、月牙、叶片、胶囊、十字、多边形、放射线、圆点、星形、条纹、定位标记、
//! 水滴、波浪。每个造型都自带"覆盖了哪些区域"的解析描述，一次落笔就完成画构建图形和
//! 填色，模型不必为了画一段弧自己去算圆心、再逐个寻找区域。同一个范围也可以用来清除
//! 填色，形成镂空。

use crate::color::Rgb;
use crate::geometry::{Pt, Vc};
use crate::model::shapes::ShapeGeom;

/// 穿过画板的直线：从中心两侧各伸出这么远（画板边长的 4 倍）。
const FAR: f64 = 4096.0;

fn dir(deg: f64) -> Vc {
    let t = deg.to_radians();
    Vc::new(t.cos(), t.sin())
}

// ---------------------------------------------------------------------------
// 区域
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Term {
    Circle { c: Pt, r: f64 },
    /// 在有向直线 a→b 的左侧（代数意义）。
    Left { a: Pt, b: Pt },
    /// 在以 c 为中心、旋转 rot 度的 w×h 矩形内。
    Rect { c: Pt, w: f64, h: f64, rot: f64 },
}

/// 区域的一个判定条件；`neg` 为 true 时取反。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cond {
    term: Term,
    neg: bool,
}

impl Cond {
    fn new(term: Term) -> Self {
        Cond { term, neg: false }
    }

    fn not(term: Term) -> Self {
        Cond { term, neg: true }
    }

    fn test(&self, p: Pt) -> bool {
        let v = match self.term {
            Term::Circle { c, r } => p.dist2(c) <= r * r,
            Term::Left { a, b } => a.to(b).cross(a.to(p)) >= 0.0,
            Term::Rect { c, w, h, rot } => {
                let d = p - c;
                // 逆旋转到矩形的局部坐标
                let (cs, sn) = (rot.to_radians().cos(), rot.to_radians().sin());
                let (x, y) = (d.x * cs + d.y * sn, -d.x * sn + d.y * cs);
                x.abs() <= w / 2.0 && y.abs() <= h / 2.0
            }
        };
        v != self.neg
    }
}

/// 造型覆盖的区域：析取范式——若干组条件，满足任意一组的全部条件即在区域内。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Region {
    parts: Vec<Vec<Cond>>,
}

impl Region {
    pub fn contains(&self, p: Pt) -> bool {
        self.parts.iter().any(|part| part.iter().all(|c| c.test(p)))
    }

    fn all(conds: impl IntoIterator<Item = Cond>) -> Region {
        Region { parts: vec![conds.into_iter().collect()] }
    }

    fn union(mut self, o: Region) -> Region {
        self.parts.extend(o.parts);
        self
    }

    /// 与一组条件相交：每个析取项都追加这些条件。
    fn and(mut self, extra: impl IntoIterator<Item = Cond>) -> Region {
        let extra: Vec<Cond> = extra.into_iter().collect();
        for part in &mut self.parts {
            part.extend(extra.iter().copied());
        }
        self
    }
}

fn circle(c: Pt, r: f64) -> Cond {
    Cond::new(Term::Circle { c, r })
}

/// 直线 a→b 上、`inside` 所在的一侧。
fn side(a: Pt, b: Pt, inside: Pt) -> Cond {
    let left = a.to(b).cross(a.to(inside)) >= 0.0;
    Cond { term: Term::Left { a, b }, neg: !left }
}

/// 凸多边形（各顶点按顺序给出）的内部条件。
fn convex_inside(v: &[Pt]) -> Vec<Cond> {
    let c = v.iter().fold(Pt::new(0.0, 0.0), |acc, p| Pt::new(acc.x + p.x, acc.y + p.y));
    let c = Pt::new(c.x / v.len() as f64, c.y / v.len() as f64);
    (0..v.len()).map(|i| side(v[i], v[(i + 1) % v.len()], c)).collect()
}

/// 分割线伸出它要切开的区域之外的长度。
const PAD: f64 = 2.0;

fn rect(c: Pt, w: f64, h: f64, rot: f64) -> Region {
    Region::all([Cond::new(Term::Rect { c, w, h, rot })])
}


/// 角度范围 [from, from + span]（度，与画板的 y 向下一致，顺时针增加）。不超过 180° 时
/// 是一个楔形；更大时是两个半平面的并；整圈恒为真。
fn angle_range(c: Pt, from: f64, span: f64) -> Region {
    let span = span.rem_euclid(360.0);
    if span <= 1e-9 {
        return Region::default();
    }
    if span >= 360.0 - 1e-9 {
        return Region::all(std::iter::empty());
    }
    let half = |deg: f64| Term::Left { a: c, b: c + dir(deg) * FAR };
    if span <= 180.0 {
        Region::all([Cond::new(half(from)), Cond::not(half(from + span))])
    } else {
        Region::all([Cond::not(half(from + span))]).union(Region::all([Cond::new(half(from))]))
    }
}

// ---------------------------------------------------------------------------
// 造型
// ---------------------------------------------------------------------------

/// 造型的参数（由 Agent 工具的参数解析而来）。
#[derive(Clone, Debug, PartialEq)]
pub struct Motif {
    pub kind: String,
    /// 中心。
    pub c: Pt,
    /// 基准尺寸：多数造型是外半径；叶片 / 胶囊 / 十字 / 条纹是半长；波浪是振幅。
    pub size: f64,
    /// 方向角（度）：弧线与扇形的起始边、月牙开口的方向、叶片 / 胶囊 / 条纹的轴向、
    /// 定位标记与水滴的尖端方向。
    pub rotation_deg: f64,
    /// 粗细：圆环与弧线的线宽，叶片的宽度，胶囊 / 十字 / 波浪的带宽，条纹的条宽，
    /// 放射线与圆点的粗细，多边形环的内外半径差。
    pub thickness: Option<f64>,
    /// 弧线 / 扇形的角度范围。
    pub span_deg: Option<f64>,
    /// 数量：弧线、扇形、叶片的旋转份数；放射线、圆点、条纹的个数；多边形的边数；
    /// 星形的角数；波浪的段数。
    pub count: Option<u32>,
    /// 放射线的起点半径；条纹的间隙宽。
    pub inner: Option<f64>,
}

/// 一次造型落笔：加入这些构建图形，并给落在 `region` 里的区域填上 `color`
/// （None 表示清除这些区域的填色，即镂空）。
#[derive(Clone, Debug, PartialEq)]
pub struct Stamp {
    pub shapes: Vec<ShapeGeom>,
    pub region: Region,
    pub color: Option<Rgb>,
}

fn circle_shape(c: Pt, r: f64) -> ShapeGeom {
    ShapeGeom::circle(c, r)
}

/// 由参数生成造型。
pub fn build(m: &Motif, color: Option<Rgb>) -> Result<Stamp, String> {
    if !(m.size.is_finite() && m.size > 0.0) {
        return Err("size 必须是正数".into());
    }
    let (c, s, rot) = (m.c, m.size, m.rotation_deg);
    let thickness = |default: f64| -> Result<f64, String> {
        let t = m.thickness.unwrap_or(default);
        if t.is_finite() && t > 0.0 && t < s {
            Ok(t)
        } else {
            Err(format!("thickness 必须在 0 到 size（{s}）之间"))
        }
    };
    let count = |default: u32| m.count.unwrap_or(default).clamp(1, 24);
    // 绕中心等分旋转：第 k 份的起始角
    let spin = |n: u32, k: u32| rot + 360.0 * k as f64 / n as f64;

    let (shapes, region): (Vec<ShapeGeom>, Region) = match m.kind.as_str() {
        "disc" => (vec![circle_shape(c, s)], Region::all([circle(c, s)])),
        "ring" => {
            let t = thickness(s / 4.0)?;
            (vec![circle_shape(c, s), circle_shape(c, s - t)], Region::all(ring_conds(c, s, c, s - t)))
        }
        "arc" => {
            let t = thickness(s / 4.0)?;
            let span = m.span_deg.unwrap_or(240.0);
            let n = count(1);
            let mut shapes = vec![circle_shape(c, s), circle_shape(c, s - t)];
            let mut ranges = Region::default();
            for k in 0..n {
                let from = spin(n, k);
                // 每端的分割线从圆心（在圆环的空洞里）伸到外圆之外，只切开圆环
                for deg in [from, from + span] {
                    shapes.push(ShapeGeom::line(c, c + dir(deg) * (s + PAD)));
                }
                ranges = ranges.union(angle_range(c, from, span));
            }
            (shapes, ranges.and(ring_conds(c, s, c, s - t)))
        }
        "sector" => {
            let span = m.span_deg.unwrap_or(90.0);
            let n = count(1);
            let mut shapes = vec![circle_shape(c, s)];
            let mut ranges = Region::default();
            for k in 0..n {
                let from = spin(n, k);
                for deg in [from, from + span] {
                    let d = dir(deg) * (s + PAD);
                    shapes.push(ShapeGeom::line(c - d, c + d));
                }
                ranges = ranges.union(angle_range(c, from, span));
            }
            (shapes, ranges.and([circle(c, s)]))
        }
        "crescent" => {
            // 外圆半径 s；内圆过两个尖角，并在背面离外圆 t（最厚处），开口朝 rot 方向
            let t = thickness(s / 3.0)?;
            let beta = 60f64.to_radians();
            let h = (2.0 * s * t - t * t) / (2.0 * (s - t + s * beta.cos()));
            let r2 = h + (s - t);
            let c2 = c + dir(rot) * h;
            (vec![circle_shape(c, s), circle_shape(c2, r2)], Region::all(ring_conds(c, s, c2, r2)))
        }
        "leaf" => {
            // 一片叶：两段圆弧围成的尖橄榄形。count 大于 1 时是绕中心排列的花瓣：
            // 每片从中心伸到半径 s，长度为 s 的一半
            let n = count(1);
            let (half, width) = match (n, m.thickness) {
                (1, _) => (s, m.thickness.unwrap_or(1.2 * s)),
                // 花瓣最宽处占 130°/n 的圆心角，相邻花瓣之间正好留出同样的空隙
                (_, Some(w)) => (s / 2.0, w),
                (_, None) => (s / 2.0, s * (130.0 / n as f64).to_radians().tan()),
            };
            if !(width.is_finite() && width > 0.0 && width < 2.0 * half) {
                return Err(format!("叶片的宽度（thickness）必须在 0 到长度的 2 倍（{}）之间", 2.0 * half));
            }
            let (r, d) = lens(half, width / 2.0);
            let mut shapes = Vec::new();
            let mut region = Region::default();
            for k in 0..n {
                let axis = dir(spin(n, k));
                let mid = if n == 1 { c } else { c + axis * (s / 2.0) };
                // 两段弧的圆心在垂直于叶轴的方向上，分居两侧
                let (c1, c2) = (mid - axis.perp() * d, mid + axis.perp() * d);
                shapes.push(circle_shape(c1, r));
                shapes.push(circle_shape(c2, r));
                region = region.union(Region::all([circle(c1, r), circle(c2, r)]));
            }
            (shapes, region)
        }
        "pill" => {
            let t = thickness(s / 2.0)?;
            let (w, d) = (2.0 * s - t, s - t / 2.0);
            let (c1, c2) = (c - dir(rot) * d, c + dir(rot) * d);
            let region = rect(c, w, t, rot)
                .union(Region::all([circle(c1, t / 2.0)]))
                .union(Region::all([circle(c2, t / 2.0)]));
            (
                vec![
                    ShapeGeom::rect(c, w, t, rot),
                    circle_shape(c1, t / 2.0),
                    circle_shape(c2, t / 2.0),
                ],
                region,
            )
        }
        "cross" => {
            let t = thickness(s / 3.0)?;
            let (a, b) = (rot, rot + 90.0);
            (
                vec![ShapeGeom::rect(c, 2.0 * s, t, a), ShapeGeom::rect(c, 2.0 * s, t, b)],
                rect(c, 2.0 * s, t, a).union(rect(c, 2.0 * s, t, b)),
            )
        }
        "poly" => {
            let sides = count(6).max(3);
            let g = ShapeGeom::polygon(c, s, sides, rot);
            let v = g.vertices();
            let mut conds = Vec::new();
            for i in 0..v.len() {
                let (a, b) = (v[i], v[(i + 1) % v.len()]);
                // 凸多边形：内部始终在各条边的同一侧，以中心判定是哪一侧
                let neg = a.to(b).cross(a.to(c)) < 0.0;
                conds.push(Cond { term: Term::Left { a, b }, neg });
            }
            let mut shapes = vec![g];
            let mut region = Region::all(conds.clone());
            if let Some(t) = m.thickness {
                // 带厚度的是多边形环：内部再减去一个同心的小多边形
                if !(t.is_finite() && t > 0.0 && t < s) {
                    return Err(format!("thickness 必须在 0 到 size（{s}）之间"));
                }
                let inner = ShapeGeom::polygon(c, s - t, sides, rot);
                // 环 = 外多边形之内、内多边形之外，也就是落在内多边形某一条边的外侧
                region = Region::default();
                for cond in convex_inside(&inner.vertices()) {
                    region = region.union(Region::all(conds.iter().copied()).and([Cond { term: cond.term, neg: !cond.neg }]));
                }
                shapes.push(inner);
            }
            (shapes, region)
        }
        "rays" => {
            let n = count(8);
            let t = thickness(0.12 * s)?;
            let r0 = m.inner.unwrap_or(0.45 * s).clamp(0.0, s * 0.9);
            let (len, mid) = (s - r0, (s + r0) / 2.0);
            let mut shapes = Vec::new();
            let mut region = Region::default();
            for k in 0..n {
                let angle = spin(n, k);
                let center = c + dir(angle) * mid;
                shapes.push(ShapeGeom::rect(center, len, t, angle));
                region = region.union(rect(center, len, t, angle));
            }
            (shapes, region)
        }
        "dots" => {
            let n = count(6);
            let r = thickness(0.14 * s)?;
            let mut shapes = Vec::new();
            let mut region = Region::default();
            for k in 0..n {
                let center = c + dir(spin(n, k)) * s;
                shapes.push(circle_shape(center, r));
                region = region.union(Region::all([circle(center, r)]));
            }
            (shapes, region)
        }
        "star" => {
            // n 角星：把正 n 边形隔一个顶点两两相连的 n 条弦。每个尖角是从顶点出发的两条弦
            // 与对面的弦围出的三角形；中心是所有弦围出的 n 边形
            let n = count(5).clamp(5, 12) as usize;
            let v = ShapeGeom::polygon(c, s, n as u32, rot).vertices();
            let chord = |k: usize| (v[k % n], v[(k + 2) % n]);
            let mut region = Region::default();
            for (k, tip) in v.iter().enumerate() {
                let (a, b) = chord(k);
                let (d, _) = chord((k + n - 2) % n);
                let (e, f) = chord((k + n - 1) % n);
                region = region.union(Region::all([side(a, b, *tip), side(d, a, *tip), side(e, f, *tip)]));
            }
            region = region.union(Region::all((0..n).map(|k| {
                let (a, b) = chord(k);
                side(a, b, c)
            })));
            ((0..n).map(|k| ShapeGeom::line(chord(k).0, chord(k).1)).collect::<Vec<_>>(), region)
        }
        "bars" => {
            // n 条平行长条，沿 rot 方向，每条半长 s。thickness 是条宽，inner 是间隙宽；
            // 默认条与间隙等宽、合起来正好铺满 2×s
            let n = count(4);
            let w = m.thickness.unwrap_or(2.0 * s / (2.0 * n as f64 - 1.0));
            let gap = m.inner.unwrap_or(w);
            if !(w.is_finite() && w > 0.0 && gap.is_finite() && gap >= 0.0) {
                return Err("条纹的 thickness 必须大于 0，inner（间隙）不能为负".into());
            }
            let perp = dir(rot).perp();
            let mut shapes = Vec::new();
            let mut region = Region::default();
            for k in 0..n {
                let center = c + perp * ((k as f64 - (n - 1) as f64 / 2.0) * (w + gap));
                shapes.push(ShapeGeom::rect(center, 2.0 * s, w, rot));
                region = region.union(rect(center, 2.0 * s, w, rot));
            }
            (shapes, region)
        }
        "pin" => {
            // 定位标记：半径 s 的圆头，两条与圆相切的直线收成尖，尖端在 rot 方向、距圆心 2.2×s
            let (tip, tangents) = tangent_wedge(c, s, rot, 2.2 * s);
            let mut shapes = vec![circle_shape(c, s)];
            for p in tangents {
                shapes.push(ShapeGeom::line(tip, p + (p - tip) * 0.02));
            }
            (
                shapes,
                Region::all([circle(c, s)]).union(Region::all([
                    side(tip, tangents[0], c),
                    side(tip, tangents[1], c),
                    side(tangents[0], tangents[1], tip),
                ])),
            )
        }
        "drop" => {
            // 水滴：半径 s 的圆，加上两条与它相切、在尖端相交的弧围成的尖顶；
            // 尖端在 rot 方向、距圆心 2×s
            let tip = c + dir(rot) * (2.0 * s);
            let phi = 80f64.to_radians();
            let q = 3.0 * s * s / (2.0 * (s - 2.0 * s * phi.cos()));
            let mut shapes = vec![circle_shape(c, s)];
            let mut top = vec![Cond::not(Term::Circle { c, r: s })];
            let mut tangents = Vec::new();
            for sign in [1.0, -1.0] {
                let e = dir(rot + sign * phi.to_degrees());
                let big = c - e * q;
                shapes.push(circle_shape(big, q + s));
                top.push(circle(big, q + s));
                tangents.push(c + e * s);
            }
            // 尖顶是两个大圆的交集在两个切点连线朝尖端一侧的部分
            (
                shapes,
                Region::all([circle(c, s)]).union(Region::all(top).and([side(tangents[0], tangents[1], tip)])),
            )
        }
        "wave" => {
            // 波浪形的带子：count 段四分之一圆环首尾相接，弯曲方向交替。
            // s 是波峰到中轴的距离，每段沿轴向前进 s；thickness 是带宽
            let n = count(4).clamp(2, 12) as i64;
            let t = thickness(s / 2.0)?;
            let (u, v) = (dir(rot), dir(rot).perp());
            // 第 k 个接点：沿轴 (k − n/2)·s，横向 s·cos(k·90°)，交替落在波峰与中轴上
            let junction = |k: i64| c + u * ((k as f64 - n as f64 / 2.0) * s) + v * (s * (k as f64 * 90f64).to_radians().cos());
            // 第 k 段的圆心：在它的两个接点围成的长方形里、弧线不经过的那个角上
            let center = |k: i64| {
                if k % 2 == 0 {
                    c + u * ((k as f64 + 1.0 - n as f64 / 2.0) * s) + v * (junction(k) - c).dot(v)
                } else {
                    c + u * ((k as f64 - n as f64 / 2.0) * s) + v * (junction(k + 1) - c).dot(v)
                }
            };
            let mut shapes = Vec::new();
            let mut region = Region::default();
            for k in 0..n {
                let (ce, bulge) = (center(k), junction(k) + (junction(k + 1) - center(k)));
                shapes.push(circle_shape(ce, s + t / 2.0));
                shapes.push(circle_shape(ce, s - t / 2.0));
                region = region.union(
                    Region::all(ring_conds(ce, s + t / 2.0, ce, s - t / 2.0)).and([
                        side(ce - v * FAR, ce + v * FAR, bulge),
                        side(ce - u * FAR, ce + u * FAR, bulge),
                    ]),
                );
            }
            // 每个接点处一条分割线，穿过相邻两段的圆环：中间的接点连接两段的圆心
            // （两端都停在圆环的空洞里），两端的接点从圆心伸到外圆之外
            for k in 0..=n {
                let (a, b) = match (k.checked_sub(1), k < n) {
                    (Some(prev), true) => (center(prev), center(k)),
                    (None, _) => (center(0), junction(0) - u * (t / 2.0 + PAD)),
                    (_, false) => (center(n - 1), junction(n) + u * (t / 2.0 + PAD)),
                };
                shapes.push(ShapeGeom::line(a, b));
            }
            (shapes, region)
        }
        other => return Err(format!("未知造型 `{other}`")),
    };
    Ok(Stamp { shapes, region, color })
}

/// 圆内减去另一个圆的条件。
fn ring_conds(c: Pt, r: f64, c_inner: Pt, r_inner: f64) -> [Cond; 2] {
    [circle(c, r), Cond::not(Term::Circle { c: c_inner, r: r_inner })]
}

/// 从 `tip` 向半径 r、圆心为 c 的圆作两条切线：返回尖端与两个切点。
fn tangent_wedge(c: Pt, r: f64, deg: f64, dist: f64) -> (Pt, [Pt; 2]) {
    let alpha = (r / dist).acos().to_degrees();
    (c + dir(deg) * dist, [c + dir(deg + alpha) * r, c + dir(deg - alpha) * r])
}

/// 尖橄榄形（两圆交集）的几何：半长 half、最大半宽 hw。两段弧过两个尖端和最宽处，
/// 圆心在垂直于叶轴的方向上、距中心 ±d，半径 r。
fn lens(half: f64, hw: f64) -> (f64, f64) {
    let d = (half * half - hw * hw) / (2.0 * hw);
    (d + hw, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Command, Document};
    use serde_json::json;

    fn stamp(doc: &mut Document, args: serde_json::Value) -> usize {
        let v = args;
        let m = Motif {
            kind: v["kind"].as_str().unwrap().to_string(),
            c: Pt::new(v["x"].as_f64().unwrap(), v["y"].as_f64().unwrap()),
            size: v["size"].as_f64().unwrap(),
            rotation_deg: v["rotation_deg"].as_f64().unwrap_or(0.0),
            thickness: v["thickness"].as_f64(),
            span_deg: v["span_deg"].as_f64(),
            count: v["count"].as_u64().map(|n| n as u32),
            inner: v["inner"].as_f64(),
        };
        let color = match &v["color"] {
            serde_json::Value::Null => None,
            c => {
                let s = c.as_str().unwrap();
                Some(Rgb::parse_hex(s).or_else(|| Rgb::named(s)).unwrap())
            }
        };
        let stamp = build(&m, color).unwrap();
        doc.execute(Command::Stamp(stamp)).unwrap();
        doc.shapes.len()
    }

    fn color_at(doc: &Document, x: f64, y: f64) -> Option<String> {
        doc.face_at(Pt::new(x, y)).and_then(|f| doc.fill_color_of_face(f)).map(|c| c.to_hex())
    }

    #[test]
    fn ring_and_arc_fill_only_their_own_regions() {
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"ring","x":512,"y":512,"size":300,"color":"#111111"}));
        assert_eq!(doc.shapes.len(), 2);
        assert_eq!(color_at(&doc, 512.0 + 270.0, 512.0).as_deref(), Some("#111111"));
        assert_eq!(color_at(&doc, 512.0, 512.0), None, "圆心不在圆环上");
        assert_eq!(color_at(&doc, 512.0 + 350.0, 512.0), None, "圆环之外");

        // 半圈弧线：从 0°（右）顺时针扫到 180°（左），经过下方——y 向下的坐标系里 90° 是正下方
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"arc","x":512,"y":512,"size":300,"span_deg":180,"color":"#111111"}));
        assert_eq!(color_at(&doc, 512.0, 512.0 + 270.0).as_deref(), Some("#111111"), "弧线经过下方");
        assert_eq!(color_at(&doc, 512.0, 512.0 - 270.0), None, "上方没有弧线");

        // 扇形：90° 的扇形只在起始角方向上
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"sector","x":512,"y":512,"size":300,"span_deg":90,"color":"#111111"}));
        assert_eq!(color_at(&doc, 512.0 + 150.0, 512.0 + 150.0).as_deref(), Some("#111111"));
        assert_eq!(color_at(&doc, 512.0 - 150.0, 512.0 - 150.0), None);
    }

    #[test]
    fn stamp_fills_every_piece_split_by_existing_shapes() {
        // 画板上已有一条竖线：落下的圆被它切成两半，两半都要填上
        let mut doc = Document::new(Default::default());
        doc.execute(Command::AddShape(ShapeGeom::line(Pt::new(512.0, 0.0), Pt::new(512.0, 1024.0))))
            .unwrap();
        stamp(&mut doc, json!({"kind":"disc","x":512,"y":512,"size":300,"color":"navy"}));
        assert_eq!(color_at(&doc, 512.0 - 150.0, 512.0).as_deref(), Some("#1E2A3A"));
        assert_eq!(color_at(&doc, 512.0 + 150.0, 512.0).as_deref(), Some("#1E2A3A"));
        assert_eq!(color_at(&doc, 512.0 - 400.0, 512.0), None);
    }

    #[test]
    fn stamp_without_color_cuts_a_hole() {
        let mut doc = Document::new(Default::default());
        doc.execute(Command::SetFillColor { p: Pt::new(100.0, 100.0), color: Rgb::WHITE }).unwrap();
        stamp(&mut doc, json!({"kind":"disc","x":512,"y":512,"size":200,"color":null}));
        assert_eq!(color_at(&doc, 512.0, 512.0), None, "圆内被镂空");
        assert_eq!(color_at(&doc, 100.0, 100.0).as_deref(), Some("#FFFFFF"), "其余部分保持原样");

        // 造型也可以盖在已有颜色上改色
        stamp(&mut doc, json!({"kind":"cross","x":512,"y":512,"size":150,"color":"#E45A2B"}));
        assert_eq!(color_at(&doc, 512.0, 512.0 - 100.0).as_deref(), Some("#E45A2B"));
        assert_eq!(color_at(&doc, 512.0 + 100.0, 512.0 + 100.0), None, "十字的斜向仍然是镂空");
    }

    #[test]
    fn curved_motifs_have_the_expected_outlines() {
        // 月牙开口朝右（0°）：厚处留在左边，开口一侧是空的
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"crescent","x":512,"y":512,"size":300,"rotation_deg":0,"color":"#111111"}));
        assert_eq!(color_at(&doc, 512.0 - 270.0, 512.0).as_deref(), Some("#111111"), "背面最厚处");
        assert_eq!(color_at(&doc, 512.0 + 200.0, 512.0), None, "开口一侧");
        assert_eq!(color_at(&doc, 512.0 - 250.0, 512.0 - 160.0).as_deref(), Some("#111111"), "靠近尖角的一侧");

        // 叶片沿竖直方向（-90°）：中心在叶片里，尖端之外没有
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"leaf","x":512,"y":512,"size":300,"rotation_deg":-90,"color":"#111111"}));
        assert_eq!(color_at(&doc, 512.0, 512.0).as_deref(), Some("#111111"));
        assert_eq!(color_at(&doc, 512.0, 512.0 + 150.0).as_deref(), Some("#111111"));
        assert_eq!(color_at(&doc, 512.0 + 150.0, 512.0).as_deref(), Some("#111111"), "最宽处半宽 180");
        assert_eq!(color_at(&doc, 512.0 + 200.0, 512.0), None, "叶片之外");
        assert_eq!(color_at(&doc, 512.0, 512.0 + 350.0), None, "尖端之外");

        // 六片花瓣：中心留空（每片从中心伸出去，但中心处宽度为零），花瓣中部有墨
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"leaf","x":512,"y":512,"size":300,"count":6,"color":"#111111"}));
        assert_eq!(doc.shapes.len(), 12);
        assert_eq!(color_at(&doc, 512.0 - 150.0, 512.0).as_deref(), Some("#111111"), "朝左那片花瓣的中部");
        assert_eq!(color_at(&doc, 512.0, 512.0 - 150.0), None, "两片花瓣之间");

        // 胶囊：沿水平方向，两端是半圆
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"pill","x":512,"y":512,"size":300,"thickness":120,"color":"#111111"}));
        assert_eq!(doc.shapes.len(), 3);
        assert_eq!(color_at(&doc, 512.0 + 250.0, 512.0).as_deref(), Some("#111111"));
        assert_eq!(color_at(&doc, 512.0, 512.0 - 50.0).as_deref(), Some("#111111"));
        assert_eq!(color_at(&doc, 512.0, 512.0 - 80.0), None);
    }

    #[test]
    fn poly_rays_and_dots() {
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"poly","x":512,"y":512,"size":300,"count":3,"rotation_deg":-90,"color":"#111111"}));
        assert_eq!(color_at(&doc, 512.0, 512.0).as_deref(), Some("#111111"));
        assert_eq!(color_at(&doc, 512.0, 512.0 - 250.0).as_deref(), Some("#111111"), "顶点方向");
        assert_eq!(color_at(&doc, 512.0 + 250.0, 512.0 + 200.0), None, "底边之外");

        // 放射线：内圈留空，条与条之间也留空
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"rays","x":512,"y":512,"size":300,"count":4,"thickness":40,"color":"#111111"}));
        assert_eq!(doc.shapes.len(), 4);
        assert_eq!(color_at(&doc, 512.0 + 250.0, 512.0).as_deref(), Some("#111111"));
        assert_eq!(color_at(&doc, 512.0 + 250.0, 512.0 + 60.0), None);
        assert_eq!(color_at(&doc, 512.0 + 100.0, 512.0), None);

        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"dots","x":512,"y":512,"size":300,"count":5,"color":"#111111"}));
        assert_eq!(doc.shapes.len(), 5);
        assert_eq!(color_at(&doc, 512.0 + 300.0, 512.0).as_deref(), Some("#111111"));
        assert_eq!(color_at(&doc, 512.0, 512.0), None);
    }

    #[test]
    fn star_bars_and_polygon_ring() {
        // 五角星：尖角和中心都要填上，尖角之间的凹口是空的
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"star","x":512,"y":512,"size":300,"count":5,"rotation_deg":-90,"color":"#111111"}));
        assert_eq!(doc.shapes.len(), 5);
        assert_eq!(color_at(&doc, 512.0, 512.0 - 250.0).as_deref(), Some("#111111"), "顶角");
        assert_eq!(color_at(&doc, 512.0, 512.0).as_deref(), Some("#111111"), "中心");
        let notch = 54f64.to_radians();
        assert_eq!(color_at(&doc, 512.0 + 250.0 * notch.cos(), 512.0 - 250.0 * notch.sin()), None, "两个尖角之间");

        // 条纹：四条等宽的横条，正好铺满 600，间隙里没有
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"bars","x":512,"y":512,"size":300,"color":"#111111"}));
        assert_eq!(doc.shapes.len(), 4);
        assert_eq!(color_at(&doc, 512.0, 512.0 - 600.0 / 7.0).as_deref(), Some("#111111"), "第二根条纹的中心");
        assert_eq!(color_at(&doc, 512.0, 512.0), None, "条纹之间的间隙");
        assert_eq!(color_at(&doc, 512.0, 512.0 - 320.0), None, "条纹之外");

        // 多边形环：环上有墨，环内是空的
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"poly","x":512,"y":512,"size":300,"count":6,"thickness":80,"color":"#111111"}));
        assert_eq!(doc.shapes.len(), 2);
        assert_eq!(color_at(&doc, 512.0 + 260.0, 512.0).as_deref(), Some("#111111"), "环上");
        assert_eq!(color_at(&doc, 512.0, 512.0), None, "环内");
    }

    #[test]
    fn pin_drop_and_wave_are_closed_shapes() {
        // 定位标记（尖端朝下）：圆头、尖端里都有墨，尖端两侧没有
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"pin","x":512,"y":512,"size":150,"rotation_deg":90,"color":"#111111"}));
        assert_eq!(color_at(&doc, 512.0, 512.0 + 280.0).as_deref(), Some("#111111"), "尖端");
        assert_eq!(color_at(&doc, 512.0 + 60.0, 512.0 + 250.0), None, "尖端侧面之外");

        // 水滴（尖朝上）：尖端到圆心 2×150
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"drop","x":512,"y":512,"size":150,"rotation_deg":-90,"color":"#111111"}));
        assert_eq!(color_at(&doc, 512.0, 512.0 - 250.0).as_deref(), Some("#111111"), "尖顶");
        assert_eq!(color_at(&doc, 512.0 + 30.0, 512.0 - 230.0).as_deref(), Some("#111111"));
        assert_eq!(color_at(&doc, 512.0 + 110.0, 512.0 - 220.0), None, "尖顶侧面之外");
        assert_eq!(color_at(&doc, 512.0, 512.0 + 100.0).as_deref(), Some("#111111"), "圆的部分");

        // 波浪：四段，带子经过每段弧的中点；接点的正上方和各段背向的一侧是空的
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"wave","x":512,"y":512,"size":150,"thickness":60,"color":"#111111"}));
        assert_eq!(doc.shapes.len(), 13);
        let mid = 150.0 / 2f64.sqrt();
        assert_eq!(color_at(&doc, 512.0 - 150.0 - mid, 512.0 + 150.0 - mid).as_deref(), Some("#111111"), "第一段的中点");
        assert_eq!(color_at(&doc, 512.0 - 150.0 + mid, 512.0 - 150.0 + mid).as_deref(), Some("#111111"), "第二段的中点");
        assert_eq!(color_at(&doc, 512.0 - 150.0, 512.0 - 50.0), None, "接点上方");
        assert_eq!(color_at(&doc, 512.0 - 150.0 + mid, 512.0 + 150.0 + mid), None, "第一段背向的一侧");
        let ink: f64 = doc.arrangement.faces.iter().enumerate().filter(|(k, _)| doc.fill_color_of_face(*k).is_some()).map(|(_, f)| f.area).sum();
        assert!((40_000.0..60_000.0).contains(&ink), "带子的面积约为弧长 × 带宽 = {ink:.0}");
    }

    #[test]
    fn stamp_never_fills_the_background_through_a_sliver() {
        // 尖端落在画板外的定位标记：切线与圆相切处有面积为零的碎面，
        // 它的代表点落在边界上。按点定位会落到外面的大面上，把整个背景填黑。
        let mut doc = Document::new(Default::default());
        stamp(&mut doc, json!({"kind":"pin","x":512,"y":512,"size":500,"rotation_deg":33,"color":"#111111"}));
        assert_eq!(color_at(&doc, 5.0, 5.0), None, "背景不能被填色");
        assert_eq!(color_at(&doc, 917.0, 961.0).as_deref(), Some("#111111"), "尖端在画板内的部分");
        assert_eq!(color_at(&doc, 512.0, 512.0).as_deref(), Some("#111111"), "圆头");
        let ink: f64 = doc.arrangement.faces.iter().enumerate().filter(|(k, _)| doc.fill_color_of_face(*k).is_some()).map(|(_, f)| f.area).sum();
        assert!((ink - 785_398.0 - 68_442.0).abs() < 2.0, "只有圆头和尖端有墨：{ink:.0}");
        // 镂空同样不能波及背景
        stamp(&mut doc, json!({"kind":"pin","x":512,"y":512,"size":500,"rotation_deg":33,"color":null}));
        assert_eq!(doc.filled_face_count(), 0);
    }

    #[test]
    fn invalid_parameters_are_rejected() {
        let base = Motif {
            kind: "ring".into(),
            c: Pt::new(512.0, 512.0),
            size: 300.0,
            rotation_deg: 0.0,
            thickness: None,
            span_deg: None,
            count: None,
            inner: None,
        };
        assert!(build(&base, None).is_ok());
        let mut bad = base.clone();
        bad.thickness = Some(500.0);
        assert!(build(&bad, None).is_err(), "线宽不能不小于半径");
        let mut bad = base.clone();
        bad.kind = "nope".into();
        assert!(build(&bad, None).is_err());
        let mut bad = base;
        bad.size = 0.0;
        assert!(build(&bad, None).is_err());
    }
}
