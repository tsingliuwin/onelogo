//! 设计检查：把"商业级几何 logo"的定性要求变成可核对的数值——关键线适配、居中与
//! 面积重心、配色对比、小尺寸压力测试、线条角度。供 Agent 的 `check_design` /
//! `fit_design` 工具与测试使用，不依赖 UI。

use crate::color::Rgb;
use crate::export::png::{render_in, RenderOptions};
use crate::geometry::{Arrangement, Curve, Face, Piece, Pt, Rect};
use crate::model::{Document, ShapeGeom};
use serde_json::{json, Value};
use std::f64::consts::PI;

/// 小尺寸压力测试的像素尺寸（网页图标最小 16px）。
const TEST_SIZES: [u32; 5] = [64, 48, 32, 24, 16];
/// 压力测试的参照分辨率：视为标志在"足够大"时的完整形态。
const REF_SIZE: u32 = 256;
/// 像素的墨迹覆盖率不低于这个值才算有墨。
const INK: f32 = 0.5;
/// 逐部分追踪的上限：部分更多时只追踪面积最大的这些，其余只计入整体墨迹。
const MAX_PARTS: usize = 24;

// ---------------------------------------------------------------------------
// 关键线
// ---------------------------------------------------------------------------

/// 一条关键线在画板上的尺寸。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Keyline {
    pub name: &'static str,
    pub label: &'static str,
    pub w: f64,
    pub h: f64,
}

/// 四条关键线，按画板短边换算。取自 Material Design 的产品图标网格（192 的画布上：
/// 方形 152、圆形直径 176、竖长方形 128×176、横长方形 176×128）——不同外形的标志
/// 各自对齐到一条关键线后，并排时体量一致。
pub fn keylines(doc: &Document) -> [Keyline; 4] {
    let unit = doc.artboard.w.min(doc.artboard.h) / 192.0;
    [
        Keyline { name: "square", label: "方形", w: 152.0 * unit, h: 152.0 * unit },
        Keyline { name: "circle", label: "圆形", w: 176.0 * unit, h: 176.0 * unit },
        Keyline { name: "tall", label: "竖长方形", w: 128.0 * unit, h: 176.0 * unit },
        Keyline { name: "wide", label: "横长方形", w: 176.0 * unit, h: 128.0 * unit },
    ]
}

// ---------------------------------------------------------------------------
// 图形主体
// ---------------------------------------------------------------------------

/// 图形主体（全部已填色区域）的几何指标。
#[derive(Clone, Debug, PartialEq)]
pub struct Ink {
    /// 外接框。
    pub bbox: Rect,
    /// 面积之和。
    pub area: f64,
    /// 面积重心。
    pub centroid: Pt,
    /// 已填色的面及其面积。
    pub faces: Vec<(usize, f64)>,
}

pub fn ink(doc: &Document) -> Option<Ink> {
    let pieces = &doc.arrangement.pieces;
    let mut bbox: Option<Rect> = None;
    // (面, 面积, 重心)
    let mut faces: Vec<(usize, f64, Pt)> = Vec::new();
    for (i, face) in doc.arrangement.faces.iter().enumerate() {
        if doc.fill_color_of_face(i).is_none() {
            continue;
        }
        let (a, c) = face_moments(face, pieces);
        if a > 0.0 {
            bbox.get_or_insert(face.bbox).union(face.bbox);
            faces.push((i, a, c));
        }
    }
    let bbox = bbox?;
    let area: f64 = faces.iter().map(|(_, a, _)| a).sum();
    let (mx, my) = faces
        .iter()
        .fold((0.0, 0.0), |(mx, my), &(_, a, c)| (mx + a * c.x, my + a * c.y));
    Some(Ink {
        bbox,
        area,
        centroid: Pt::new(mx / area, my / area),
        faces: faces.into_iter().map(|(i, a, _)| (i, a)).collect(),
    })
}

/// 面的有向面积与面积重心，沿边界曲线解析积分（鞋带公式的连续形式）；
/// 内洞的环绕方向与外环相反，求和即扣除。返回 (面积, 重心)，s = 2·有向面积之和。
fn face_moments(face: &Face, pieces: &[Piece]) -> (f64, Pt) {
    let (mut s, mut sx, mut sy) = (0.0, 0.0, 0.0);
    for edges in &face.loops {
        for e in edges {
            let (ds, dx, dy) = match pieces[e.piece].curve(e.reversed) {
                Curve::Line { a, b } => {
                    let cross = a.x * b.y - b.x * a.y;
                    (cross, (a.x + b.x) * cross, (a.y + b.y) * cross)
                }
                Curve::Arc { c, r, start, sweep } => {
                    // x·dy − y·dx = f(θ)·dθ，f = r² + cx·r·cosθ + cy·r·sinθ；
                    // 重心项再乘以 2x、2y 后逐项积分
                    let (t0, t1) = (start, start + sweep);
                    let d = t1 - t0;
                    let sn = t1.sin() - t0.sin();
                    let cs = t1.cos() - t0.cos();
                    let s2 = (2.0 * t1).sin() - (2.0 * t0).sin();
                    let m = (t1.sin().powi(2) - t0.sin().powi(2)) / 2.0;
                    let (qc, qs) = (d / 2.0 + s2 / 4.0, d / 2.0 - s2 / 4.0);
                    let s = r * r * d + c.x * r * sn - c.y * r * cs;
                    let sx = 2.0
                        * (c.x * r * r * d
                            + c.x * c.x * r * sn
                            - c.x * c.y * r * cs
                            + r * r * r * sn
                            + c.x * r * r * qc
                            + c.y * r * r * m);
                    let sy = 2.0
                        * (c.y * r * r * d
                            + c.x * c.y * r * sn
                            - c.y * c.y * r * cs
                            - r * r * r * cs
                            + c.x * r * r * m
                            + c.y * r * r * qs);
                    (s, sx, sy)
                }
            };
            s += ds;
            sx += dx;
            sy += dy;
        }
    }
    if s == 0.0 {
        (0.0, Pt::default())
    } else {
        (0.5 * s, Pt::new(sx / (3.0 * s), sy / (3.0 * s)))
    }
}

/// 压力测试的取景范围：把图形主体看作已经对齐关键线。适配是把整个文档放大
/// [`fit_factor`] 倍，等价于文档不动、把画板关于主体中心缩小同样的倍数——这个
/// 缩小后的画板就是取景范围。这样测出来的是形状本身在小尺寸下的表现，
/// 与主体当前在画板上画得多大无关。
fn viewport(doc: &Document, ink: &Ink, keyline: &Keyline) -> Rect {
    let f = fit_factor(ink, keyline);
    let board = doc.bounds();
    let c = ink.bbox.center();
    Rect::from_xywh(
        c.x - board.width() / 2.0 / f,
        c.y - board.height() / 2.0 / f,
        board.width() / f,
        board.height() / f,
    )
}

/// 图形主体应当对齐的关键线：宽高比明显不是 1 时用横 / 竖长方形；接近方形时，接近实心
/// 的用方形，圆形、尖角、细线条等显得小的用圆形。这是"视觉溢出"的量化：同样的外接框，
/// 越圆润、越空，越要放大，才和方形看起来一样大。
pub fn choose_keyline(ink: &Ink, lines: &[Keyline; 4]) -> Keyline {
    let (w, h) = (ink.bbox.width(), ink.bbox.height());
    let pick = |name: &str| lines.iter().find(|k| k.name == name).copied().expect("keyline");
    let aspect = w / h;
    if aspect >= 1.25 {
        pick("wide")
    } else if aspect <= 0.8 {
        pick("tall")
    } else if ink.area / (w * h) >= 0.88 {
        pick("square")
    } else {
        pick("circle")
    }
}

/// 让主体的外接框恰好放进关键线所需的等比缩放系数（1 表示刚好等大）。
pub fn fit_factor(ink: &Ink, keyline: &Keyline) -> f64 {
    (keyline.w / ink.bbox.width()).min(keyline.h / ink.bbox.height())
}

/// `fit_design` 要做的整体变换。
pub struct Fit {
    pub keyline: Keyline,
    pub factor: f64,
    /// 缩放的基准点（主体外接框的中心）。
    pub about: Pt,
    /// 基准点变换后的位置（画板中心）。
    pub center: Pt,
}

/// 计划一次整体适配：`keyline` 为 "auto" 或关键线名称（square / circle / tall / wide）。
pub fn fit_plan(doc: &Document, keyline: &str) -> Result<Fit, String> {
    let lines = keylines(doc);
    let chosen = match keyline {
        "auto" | "" => None,
        name => Some(
            lines
                .iter()
                .find(|k| k.name == name)
                .copied()
                .ok_or_else(|| format!("未知关键线 `{name}`，可选 auto / square / circle / tall / wide"))?,
        ),
    };
    let ink = ink(doc).ok_or("还没有已填色的区域：fit_design 按图形主体的外接框计算，请先填色")?;
    if ink.bbox.width() < 1.0 || ink.bbox.height() < 1.0 {
        return Err("图形主体太小，无法适配关键线".into());
    }
    let keyline = chosen.unwrap_or_else(|| choose_keyline(&ink, &lines));
    Ok(Fit {
        keyline,
        factor: fit_factor(&ink, &keyline),
        about: ink.bbox.center(),
        center: doc.bounds().center(),
    })
}

// ---------------------------------------------------------------------------
// 离屏墨迹与压力测试
// ---------------------------------------------------------------------------

/// 墨迹覆盖率图：把 `faces`（None 表示全部已填色的面）用同一种颜色离屏渲染到 `n` 像素宽，
/// 取景范围为 `vp`，每个像素的不透明度就是被盖住的比例。返回 (覆盖率, 宽, 高)。
fn coverage(doc: &Document, faces: Option<&[usize]>, n: u32, vp: Rect) -> (Vec<f32>, usize, usize) {
    let h = ((n as f64 * vp.height() / vp.width()).round() as u32).max(1);
    let opts = RenderOptions {
        width: n,
        height: h,
        background: None,
        guides: false,
        guide_color: Rgb::BLACK,
        guide_width: 0.0,
    };
    let pixmap = render_in(
        &doc.arrangement,
        |i| {
            let filled = match faces {
                Some(f) => f.contains(&i),
                None => doc.fill_color_of_face(i).is_some(),
            };
            filled.then_some(Rgb::WHITE)
        },
        &opts,
        Some(vp),
    );
    let cov = pixmap.data().as_chunks::<4>().0.iter().map(|px| px[3] as f32 / 255.0).collect();
    (cov, n as usize, h as usize)
}

/// 8 邻域连通块标注：每个像素的块编号，以及块的总数。
fn components(mask: &[bool], w: usize, h: usize) -> (Vec<Option<usize>>, usize) {
    let mut labels: Vec<Option<usize>> = vec![None; w * h];
    let mut n = 0;
    for start in 0..w * h {
        if !mask[start] || labels[start].is_some() {
            continue;
        }
        labels[start] = Some(n);
        let mut stack = vec![start];
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if mask[j] && labels[j].is_none() {
                        labels[j] = Some(n);
                        stack.push(j);
                    }
                }
            }
        }
        n += 1;
    }
    (labels, n)
}

/// 参照分辨率下的一个连通部分：由哪些面组成、墨迹面积（参照图像素）。
#[derive(Clone)]
struct Part {
    faces: Vec<usize>,
    area: f32,
}

/// 把已填色的面归入各自的连通部分。返回 (各部分（按面积降序）, 整体墨迹面积)。
fn parts(doc: &Document, ink: &Ink, vp: Rect) -> (Vec<Part>, f32) {
    let (cov, w, h) = coverage(doc, None, REF_SIZE, vp);
    let mask: Vec<bool> = cov.iter().map(|&c| c >= INK).collect();
    let (labels, n) = components(&mask, w, h);
    let mut parts: Vec<Part> = vec![Part { faces: Vec::new(), area: 0.0 }; n];
    for i in 0..w * h {
        if let Some(l) = labels[i] {
            parts[l].area += cov[i];
        }
    }
    for &(f, _) in &ink.faces {
        let s = doc.arrangement.faces[f].sample;
        let (x, y) = (
            ((s.x - vp.x0) / vp.width() * w as f64) as usize,
            ((s.y - vp.y0) / vp.height() * h as f64) as usize,
        );
        // 代表点所在的像素没有墨（面比一个参照像素还小）的面不单独追踪
        if let Some(l) = labels.get(y * w + x).and_then(|l| *l) {
            parts[l].faces.push(f);
        }
    }
    let total = parts.iter().map(|p| p.area).sum();
    parts.retain(|p| !p.faces.is_empty());
    parts.sort_by(|a, b| b.area.total_cmp(&a.area));
    parts.truncate(MAX_PARTS);
    (parts, total)
}

/// 一个测试尺寸下的结果。
#[derive(Clone, Debug, PartialEq)]
pub struct SizeResult {
    pub px: u32,
    /// 在这个尺寸下粘连在一起的部分（参照分辨率下它们是分开的）。
    pub merged: Vec<(usize, usize)>,
    /// 在这个尺寸下消失或被磨掉大半的部分。
    pub lost: Vec<usize>,
    /// 墨迹面积相对完整形态的损失百分比。
    pub ink_loss_pct: f64,
}

impl SizeResult {
    pub fn ok(&self) -> bool {
        self.merged.is_empty() && self.lost.is_empty() && self.ink_loss_pct <= 15.0
    }
}

fn test_size(doc: &Document, parts: &[Part], union_area: f32, n: u32, vp: Rect) -> SizeResult {
    let (union, w, h) = coverage(doc, None, n, vp);
    let each: Vec<Vec<f32>> =
        parts.iter().map(|p| coverage(doc, Some(&p.faces), n, vp).0).collect();
    let mut result = SizeResult { px: n, merged: Vec::new(), lost: Vec::new(), ink_loss_pct: 0.0 };
    let scale = (n as f32 / REF_SIZE as f32).powi(2);

    let binary = union.iter().filter(|&&c| c >= INK).count() as f32;
    result.ink_loss_pct = ((1.0 - binary / (union_area * scale).max(1e-6)) * 100.0).max(0.0) as f64;

    // 每个墨迹像素归属于覆盖率过半的那个部分；各部分都不过半（间隙比像素还窄）时，
    // 记为多重归属
    let mut owner: Vec<Option<usize>> = vec![None; w * h];
    let mut mixed: Vec<Vec<usize>> = vec![Vec::new(); w * h];
    for i in 0..w * h {
        if union[i] < INK {
            continue;
        }
        let (mut best, mut best_part) = (-1.0f32, usize::MAX);
        for (p, c) in each.iter().enumerate() {
            if c[i] > best {
                best = c[i];
                best_part = p;
            }
        }
        if best >= INK {
            owner[i] = Some(best_part);
        } else {
            mixed[i] = (0..each.len()).filter(|&p| each[p][i] > 0.0).collect();
        }
    }

    // 一个连通块里出现两个部分 = 它们在这个尺寸下粘在了一起
    let mask: Vec<bool> = union.iter().map(|&c| c >= INK).collect();
    let (labels, ncomp) = components(&mask, w, h);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); ncomp];
    for i in 0..w * h {
        let Some(label) = labels[i] else {
            continue;
        };
        let mut touch = |p: usize| {
            if !members[label].contains(&p) {
                members[label].push(p);
            }
        };
        match owner[i] {
            Some(p) => touch(p),
            None => mixed[i].iter().for_each(|&p| touch(p)),
        }
    }
    for m in &members {
        for a in 0..m.len() {
            for b in a + 1..m.len() {
                result.merged.push((m[a], m[b]));
            }
        }
    }
    // 消失：没有任何一个像素被它盖住一半以上，或者面积剩下不足一半
    for (p, part) in parts.iter().enumerate() {
        let c = &each[p];
        if !c.iter().any(|&v| v >= INK) || c.iter().sum::<f32>() < 0.5 * part.area * scale {
            result.lost.push(p);
        }
    }
    result
}

/// 单色剪影的 ASCII 预览：`#` 为有墨，`+` 为不足一半的半调，`.` 为空。
fn ascii(doc: &Document, n: u32, vp: Rect) -> String {
    let (cov, w, h) = coverage(doc, None, n, vp);
    let mut out = String::with_capacity(h * (w + 1));
    for y in 0..h {
        for x in 0..w {
            let c = cov[y * w + x];
            out.push(if c >= INK { '#' } else if c > 0.0 { '+' } else { '.' });
        }
        out.push('\n');
    }
    out
}

// ---------------------------------------------------------------------------
// 结构：相邻颜色、镂空、线条角度
// ---------------------------------------------------------------------------

/// 每个碎片两侧的面；画板外框的外侧没有面。
fn piece_faces(arr: &Arrangement) -> Vec<[Option<usize>; 2]> {
    let mut out = vec![[None, None]; arr.pieces.len()];
    for (fi, face) in arr.faces.iter().enumerate() {
        for e in face.half_edges() {
            out[e.piece][e.reversed as usize] = Some(fi);
        }
    }
    out
}

/// 画面的结构：由已填色的面统计，供打磨时对照。
struct Structure {
    /// 连通的同色色块数（相邻且同色的面算一块）。
    blobs: usize,
    /// 最大的色块占全部墨迹的比例。
    main_share: f64,
    /// 其它色块里面积在主体的 3%–50% 之间的：次级元素。
    secondary: usize,
    /// 其它色块里面积不足主体 3% 的：点睛的小元素。
    small: usize,
    /// 镂空的总面积与最大色块面积之比。
    hole_share: f64,
    /// 已填色的面里，几何相似的一组至少有 3 个时，最大的一组有多少个。
    repeats: usize,
}

fn structure(doc: &Document, sides: &[[Option<usize>; 2]], hole_area: f64) -> Structure {
    let arr = &doc.arrangement;
    let n = arr.faces.len();
    // 并查集：同色相邻的面合并成一块
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for s in sides {
        if let (Some(a), Some(b)) = (s[0], s[1])
            && doc.fill_color_of_face(a).is_some()
            && doc.fill_color_of_face(a) == doc.fill_color_of_face(b)
        {
            let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
            if ra != rb {
                parent[ra] = rb;
            }
        }
    }
    let mut area = vec![0.0; n];
    let mut filled: Vec<usize> = Vec::new();
    for (i, face) in arr.faces.iter().enumerate() {
        if doc.fill_color_of_face(i).is_some() {
            area[root(&mut parent, i)] += face.area;
            filled.push(i);
        }
    }
    let blobs: Vec<f64> = area.into_iter().filter(|a| *a > 0.0).collect();
    let main = blobs.iter().copied().fold(0.0, f64::max);
    let total: f64 = blobs.iter().sum();
    let mut st = Structure {
        blobs: blobs.len(),
        main_share: if total > 0.0 { main / total } else { 0.0 },
        secondary: 0,
        small: 0,
        hole_share: if main > 0.0 { hole_area / main } else { 0.0 },
        repeats: 0,
    };
    for a in &blobs {
        if *a < 0.03 * main {
            st.small += 1;
        } else if *a < main && *a <= 0.5 * main {
            st.secondary += 1;
        }
    }
    // 相似的已填色面：条纹、阵列、渐变节奏里的重复元素
    if filled.len() >= 3 {
        let profiles: Vec<crate::geometry::similar::Profile> =
            filled.iter().map(|&i| crate::geometry::similar::Profile::of(&arr.faces[i], &arr.pieces)).collect();
        let mut seen = vec![false; profiles.len()];
        for i in 0..profiles.len() {
            if seen[i] {
                continue;
            }
            let mut group = 0;
            for j in i..profiles.len() {
                if !seen[j] && profiles[i].matches(&profiles[j]) {
                    seen[j] = true;
                    group += 1;
                }
            }
            st.repeats = st.repeats.max(group);
        }
    }
    st
}

/// 构建图形用到的直线方向（0–180°，相差不到 3° 的归为一类），升序。
pub fn line_angles(doc: &Document) -> Vec<f64> {
    let mut dirs: Vec<f64> = Vec::new();
    for s in doc.shapes.iter().filter(|s| s.visible) {
        let mut add = |a: Pt, b: Pt| {
            if a != b {
                dirs.push(a.to(b).angle().to_degrees().rem_euclid(180.0));
            }
        };
        match s.geom {
            ShapeGeom::Line { a, b } => add(a, b),
            ShapeGeom::Circle { .. } => {}
            _ => {
                let v = s.geom.vertices();
                for i in 0..v.len() {
                    add(v[i], v[(i + 1) % v.len()]);
                }
            }
        }
    }
    // 0° 与 180° 是同一个方向：先整体平移，避免两端被分成两类
    for d in &mut dirs {
        if *d >= 177.0 {
            *d -= 180.0;
        }
    }
    dirs.sort_by(f64::total_cmp);
    let mut groups: Vec<(f64, usize)> = Vec::new(); // (方向之和, 个数)
    for d in dirs {
        match groups.last_mut() {
            Some((sum, n)) if d - *sum / (*n as f64) < 3.0 => {
                *sum += d;
                *n += 1;
            }
            _ => groups.push((d, 1)),
        }
    }
    groups.iter().map(|(sum, n)| (sum / *n as f64).rem_euclid(180.0)).collect()
}

// ---------------------------------------------------------------------------
// 检查
// ---------------------------------------------------------------------------

fn issue(level: &str, msg: String, fix: &str) -> Value {
    json!({ "level": level, "msg": msg, "fix": fix })
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn r2(v: f32) -> f64 {
    ((v as f64) * 100.0).round() / 100.0
}

/// 等效为圆时的直径。
fn diameter(area: f64) -> f64 {
    2.0 * (area / PI).sqrt()
}

fn describe(s: &SizeResult) -> String {
    let mut what: Vec<String> = Vec::new();
    if !s.merged.is_empty() {
        what.push(format!("{} 处粘连", s.merged.len()));
    }
    if !s.lost.is_empty() {
        what.push(format!("{} 个部分消失", s.lost.len()));
    }
    if s.ink_loss_pct > 15.0 {
        what.push(format!("墨迹损失 {:.0}%", s.ink_loss_pct));
    }
    format!("{}px 下{}", s.px, what.join("、"))
}

/// 对当前设计做一次完整检查，结果为给模型看的 JSON。
pub fn check(doc: &Document) -> Result<Value, String> {
    let lines = keylines(doc);
    let ink =
        ink(doc).ok_or("还没有已填色的区域，无法检查。先用 fill_region 填色，再调用 check_design")?;
    let board = doc.bounds();
    let (w, h) = (ink.bbox.width(), ink.bbox.height());
    let keyline = choose_keyline(&ink, &lines);
    let factor = fit_factor(&ink, &keyline);
    let mut issues: Vec<Value> = Vec::new();

    // 大小与居中
    if factor >= 1.08 {
        issues.push(issue(
            "warn",
            format!(
                "图形主体只占{}关键线的 {:.0}%，整体偏小、四周留白过多",
                keyline.label,
                100.0 / factor
            ),
            "调用 fit_design，让主体撑满关键线",
        ));
    } else if factor <= 0.92 {
        issues.push(issue(
            "warn",
            format!(
                "图形主体超出{}关键线（需要缩小到 {:.0}%），画板四周没有足够留白",
                keyline.label,
                factor * 100.0
            ),
            "调用 fit_design，让主体回到关键线内",
        ));
    }
    let (ox, oy) = (
        ink.bbox.center().x - board.center().x,
        ink.bbox.center().y - board.center().y,
    );
    if ox.abs() > 0.015 * w.max(h) || oy.abs() > 0.015 * w.max(h) {
        issues.push(issue(
            "warn",
            format!("图形主体偏离画板中心（横向 {ox:+.0}，纵向 {oy:+.0}）"),
            "调用 fit_design，让主体居中",
        ));
    }

    // 面积重心：与外接框中心相差越大，图形越显得向重的一侧下沉
    let (dxp, dyp) = (
        (ink.centroid.x - ink.bbox.center().x) / w * 100.0,
        (ink.centroid.y - ink.bbox.center().y) / h * 100.0,
    );
    if dxp.abs() >= 5.0 || dyp.abs() >= 5.0 {
        // 取偏差较大的方向，建议向较轻的一侧移动偏差的三分之一
        let (axis, off, size) = if dyp.abs() >= dxp.abs() { ('y', dyp, h) } else { ('x', dxp, w) };
        let shift = -off / 100.0 * size / 3.0;
        let (heavy, light) = match (axis, off > 0.0) {
            ('y', true) => ("下", "上"),
            ('y', false) => ("上", "下"),
            (_, true) => ("右", "左"),
            (_, false) => ("左", "右"),
        };
        issues.push(issue(
            "info",
            format!("面积重心偏{heavy} {:.0}%（相对外接框中心），图形会显得向重的一侧下沉", off.abs()),
            &format!(
                "如感觉不平衡，用 move_design 向{light}微调约 {:.0}px（{axis} = {shift:+.0}）",
                shift.abs()
            ),
        ));
    }

    // 配色
    let mut colors: Vec<(Rgb, f64)> = Vec::new();
    for &(f, a) in &ink.faces {
        let c = doc.fill_color_of_face(f).expect("filled face");
        match colors.iter_mut().find(|(x, _)| *x == c) {
            Some((_, area)) => *area += a,
            None => colors.push((c, a)),
        }
    }
    colors.sort_by(|a, b| b.1.total_cmp(&a.1));
    let bg = doc.artboard.background;
    if colors.len() >= 4 {
        issues.push(issue(
            "warn",
            format!("用了 {} 种颜色；商业 logo 通常不超过 3 色", colors.len()),
            "用 set_fill_color / fill_similar 把颜色收敛为一个主色加至多一个辅助色",
        ));
    }
    for &(c, _) in &colors {
        let on_white = c.contrast_ratio(Rgb::WHITE);
        let on_black = c.contrast_ratio(Rgb::BLACK);
        if on_white.max(on_black) < 3.0 {
            issues.push(issue(
                "warn",
                format!(
                    "{} 在白色和黑色背景上都不够清晰（对比度 {:.1}:1 / {:.1}:1）",
                    c.to_hex(),
                    on_white,
                    on_black
                ),
                "换成更深或更浅的颜色，或者只把它用在大色块上并搭配一个深色",
            ));
        } else if bg.is_none() && on_white < 1.5 {
            issues.push(issue(
                "info",
                format!("{} 很浅，放在白色背景上看不见，需要有深色衬托才有效", c.to_hex()),
                "需要透空效果时改用不填色（unfill_region），不要用白色代替",
            ));
        }
    }
    // 主色要能在白底上站得住：透明背景的 logo 最常被放在白色上
    if let Some(&(c, area)) = colors.first()
        && bg.is_none()
        && area / ink.area >= 0.4
    {
        let on_white = c.contrast_ratio(Rgb::WHITE);
        if on_white < 3.0 {
            issues.push(issue(
                "warn",
                format!("主色 {} 在白色背景上的对比度只有 {on_white:.1}:1，放在白底上会发虚", c.to_hex()),
                "主色改用更深的颜色（对白色的对比度不低于 3:1），浅色只用作辅助色",
            ));
        }
    }
    let sides = piece_faces(&doc.arrangement);
    let mut pairs: Vec<(String, String)> = Vec::new();
    for s in &sides {
        let (Some(a), Some(b)) = (s[0], s[1]) else {
            continue;
        };
        let (Some(ca), Some(cb)) = (doc.fill_color_of_face(a), doc.fill_color_of_face(b)) else {
            continue;
        };
        if ca == cb {
            continue;
        }
        let (x, y) = if ca.0 <= cb.0 { (ca.to_hex(), cb.to_hex()) } else { (cb.to_hex(), ca.to_hex()) };
        if !pairs.contains(&(x.clone(), y.clone())) {
            pairs.push((x, y));
        }
    }
    for (x, y) in &pairs {
        let (cx, cy) = (Rgb::parse_hex(x).expect("hex"), Rgb::parse_hex(y).expect("hex"));
        let ratio = cx.contrast_ratio(cy);
        if ratio < 1.25 {
            issues.push(issue(
                "warn",
                format!("相邻的 {x} 与 {y} 对比度只有 {ratio:.2}:1，两种颜色会糊成一片"),
                "拉开两色的明度差，或者合并成一种颜色",
            ));
        }
    }

    // 镂空：四周都被已填色区域围住的未填色面
    let mut smallest_hole: Option<f64> = None;
    let mut hole_area = 0.0;
    for (i, face) in doc.arrangement.faces.iter().enumerate() {
        if doc.fill_color_of_face(i).is_some() {
            continue;
        }
        let mut enclosed = false;
        for e in face.half_edges() {
            match sides[e.piece][!e.reversed as usize] {
                Some(o) if doc.fill_color_of_face(o).is_some() => enclosed = true,
                _ => {
                    enclosed = false;
                    break;
                }
            }
        }
        if enclosed {
            smallest_hole = Some(smallest_hole.map_or(face.area, |m| m.min(face.area)));
            hole_area += face.area;
        }
    }

    // 结构：色块、层次、镂空、重复
    let st = structure(doc, &sides, hole_area);
    if st.main_share >= 0.8 && st.hole_share < 0.02 {
        issues.push(issue(
            "info",
            format!("主体是一整块单色（占画面的 {:.0}%），内部没有分割或镂空，显得单薄", st.main_share * 100.0),
            "让主体自身有层次：用一条线或一段弧切过主体，切下的一块换色或留白；或在主体里镂空一个认得出来的细节",
        ));
    }

    // 小尺寸压力测试
    let vp = viewport(doc, &ink, &keyline);
    let (parts, union_area) = parts(doc, &ink, vp);
    let sizes: Vec<SizeResult> =
        TEST_SIZES.iter().map(|&n| test_size(doc, &parts, union_area, n, vp)).collect();
    let min_ok = sizes.iter().filter(|s| s.ok()).map(|s| s.px).min();
    let failing: Vec<String> = sizes.iter().filter(|s| !s.ok()).map(describe).collect();
    match min_ok {
        Some(16) => {}
        Some(32) => issues.push(issue(
            "info",
            format!("{}；最小使用尺寸为 32px", failing.join("，")),
            "加粗细小的部分、拉开过窄的间隙（至少一个模数），让标志在更小的尺寸下也完整",
        )),
        Some(px) => issues.push(issue(
            "warn",
            format!(
                "{}；标志在 {}px 以下会走样，而 32px 是常见的最小使用尺寸",
                failing.join("，"),
                px
            ),
            "简化细节：加粗笔画与间隙，或去掉小尺寸下必然消失的装饰",
        )),
        None => issues.push(issue(
            "warn",
            format!("{}；标志过于细碎，64px 下都不能完整呈现", failing.join("，")),
            "简化构图：减少分离的部分，加粗笔画与间隙",
        )),
    }

    // 最小的实色块与镂空
    let smallest = ink.faces.iter().map(|(_, a)| a).fold(f64::INFINITY, |m, a| m.min(*a));
    let at_16 = |area: f64| diameter(area) * 16.0 / board.width();
    let detail = json!({
        "smallest_filled": { "diameter": r1(diameter(smallest)), "at_16px": r2(at_16(smallest) as f32) },
        "smallest_hole": smallest_hole
            .map(|a| json!({ "diameter": r1(diameter(a)), "at_16px": r2(at_16(a) as f32) })),
    });
    if min_ok == Some(16) {
        let tiny: Vec<&str> = [
            (at_16(smallest) < 1.0).then_some("实色块"),
            smallest_hole.is_some_and(|a| at_16(a) < 1.0).then_some("镂空"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !tiny.is_empty() {
            issues.push(issue(
                "info",
                format!("最小的{}在 16px 下不足 1 像素，会看不清", tiny.join("和")),
                "把细节放大到至少一个模数（画板的 1/16，约 64），或者接受它只在大尺寸下使用",
            ));
        }
    }

    // 线条角度
    let angles = line_angles(doc);
    let diagonal = angles.iter().filter(|a| a.abs() >= 1.0 && (*a - 90.0).abs() >= 1.0).count();
    if diagonal >= 3 {
        issues.push(issue(
            "info",
            format!("斜线方向有 {diagonal} 种，构图显得杂乱"),
            "把斜线收敛到 1～2 种标准角度（30°、45°、60°），用 rotate_shape 调整",
        ));
    }

    let color_json: Vec<Value> = colors
        .iter()
        .map(|(c, a)| {
            let mut v = json!({
                "hex": c.to_hex(),
                "rgb": [c.r(), c.g(), c.b()],
                "cmyk": c.to_cmyk(),
                "area_pct": r1(a / ink.area * 100.0),
                "contrast_on_white": r2(c.contrast_ratio(Rgb::WHITE)),
                "contrast_on_black": r2(c.contrast_ratio(Rgb::BLACK)),
            });
            if let Some(bg) = bg {
                v["contrast_on_background"] = json!(r2(c.contrast_ratio(bg)));
            }
            v
        })
        .collect();

    Ok(json!({
        "ok": true,
        "ink": {
            "x": r1(ink.bbox.x0),
            "y": r1(ink.bbox.y0),
            "w": r1(w),
            "h": r1(h),
            "cx": r1(ink.bbox.center().x),
            "cy": r1(ink.bbox.center().y),
            "area_pct": r1(ink.area / (board.width() * board.height()) * 100.0),
        },
        "keyline": {
            "name": keyline.name,
            "label": keyline.label,
            "size": [r1(keyline.w), r1(keyline.h)],
            "scale_to_fit": r2(factor as f32),
        },
        "optical": { "centroid_offset_pct": [r1(dxp), r1(dyp)] },
        "colors": color_json,
        "small_size": {
            "parts": parts.len(),
            "min_ok_px": min_ok,
            "sizes": sizes
                .iter()
                .map(|s| {
                    let mut v = json!({ "px": s.px, "ok": s.ok() });
                    if !s.merged.is_empty() {
                        v["merged"] = json!(s.merged);
                    }
                    if !s.lost.is_empty() {
                        v["lost"] = json!(s.lost);
                    }
                    if s.ink_loss_pct >= 1.0 {
                        v["ink_loss_pct"] = json!(r1(s.ink_loss_pct));
                    }
                    v
                })
                .collect::<Vec<_>>(),
        },
        "detail": detail,
        "structure": {
            "blobs": st.blobs,
            "main_share_pct": r1(st.main_share * 100.0),
            "secondary": st.secondary,
            "small": st.small,
            "hole_pct": r1(st.hole_share * 100.0),
            "repeats": st.repeats,
        },
        "angles": angles.iter().map(|a| a.round() as u32).collect::<Vec<_>>(),
        "issues": issues,
        "preview_16": ascii(doc, 16, vp),
        "preview_32": ascii(doc, 32, vp),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Command;

    /// 压力测试的取景范围：主体已经对齐关键线时的画板。
    fn viewport_of(doc: &Document, body: &Ink) -> Rect {
        viewport(doc, body, &choose_keyline(body, &keylines(doc)))
    }

    fn filled(doc: &mut Document, p: Pt, color: Rgb) {
        doc.execute(Command::SetFillColor { p, color }).unwrap();
    }

    fn disc() -> Document {
        let mut doc = Document::new(Default::default());
        doc.execute(Command::AddShape(ShapeGeom::circle(Pt::new(512.0, 512.0), 200.0)))
            .unwrap();
        filled(&mut doc, Pt::new(512.0, 512.0), Rgb::new(0x11_11_11));
        doc
    }

    #[test]
    fn keyline_sizes_follow_the_icon_grid() {
        let doc = Document::new(Default::default());
        let [square, circle, tall, wide] = keylines(&doc);
        let u = 1024.0 / 192.0;
        assert_eq!((square.w, square.h), (152.0 * u, 152.0 * u));
        assert_eq!((circle.w, circle.h), (176.0 * u, 176.0 * u));
        assert_eq!((tall.w, tall.h), (128.0 * u, 176.0 * u));
        assert_eq!((wide.w, wide.h), (176.0 * u, 128.0 * u));
        // 1024 画板上的取整值：811 / 939 / 683
        assert_eq!(square.w.round(), 811.0);
        assert_eq!(circle.w.round(), 939.0);
        assert_eq!(tall.w.round(), 683.0);
    }

    #[test]
    fn ink_area_and_centroid_match_the_geometry() {
        let doc = disc();
        let body = ink(&doc).unwrap();
        assert!((body.area - PI * 200.0 * 200.0).abs() < 0.5, "area {}", body.area);
        assert!((body.centroid.x - 512.0).abs() < 0.01 && (body.centroid.y - 512.0).abs() < 0.01);
        assert_eq!(body.bbox, Rect::from_xywh(312.0, 312.0, 400.0, 400.0));
        assert_eq!(body.faces.len(), 1);

        // 带洞的面（圆环）：面积与重心都扣除了内洞
        let mut ring = Document::new(Default::default());
        for r in [300.0, 150.0] {
            ring.execute(Command::AddShape(ShapeGeom::circle(Pt::new(500.0, 530.0), r)))
                .unwrap();
        }
        filled(&mut ring, Pt::new(725.0, 530.0), Rgb::new(0x11_11_11));
        let body = ink(&ring).unwrap();
        let want = PI * (300.0 * 300.0 - 150.0 * 150.0);
        assert!((body.area - want).abs() < 0.5, "area {} vs {want}", body.area);
        assert!((body.centroid.x - 500.0).abs() < 0.01 && (body.centroid.y - 530.0).abs() < 0.01);

        // 没有填色时没有图形主体
        let empty = Document::new(Default::default());
        assert!(ink(&empty).is_none());
    }

    #[test]
    fn keyline_follows_shape_and_proportion() {
        let doc = Document::new(Default::default());
        let lines = keylines(&doc);
        let lines_by = |ink: &Ink| choose_keyline(ink, &lines).name;
        assert_eq!(lines_by(&ink(&disc()).unwrap()), "circle");

        let mut square = Document::new(Default::default());
        square
            .execute(Command::AddShape(ShapeGeom::rect(Pt::new(512.0, 512.0), 400.0, 400.0, 0.0)))
            .unwrap();
        filled(&mut square, Pt::new(512.0, 512.0), Rgb::BLACK);
        assert_eq!(lines_by(&ink(&square).unwrap()), "square");

        let mut wide = Document::new(Default::default());
        wide.execute(Command::AddShape(ShapeGeom::rect(Pt::new(512.0, 512.0), 800.0, 300.0, 0.0)))
            .unwrap();
        filled(&mut wide, Pt::new(512.0, 512.0), Rgb::BLACK);
        assert_eq!(lines_by(&ink(&wide).unwrap()), "wide");

        let mut tall = Document::new(Default::default());
        tall.execute(Command::AddShape(ShapeGeom::rect(Pt::new(512.0, 512.0), 300.0, 800.0, 0.0)))
            .unwrap();
        filled(&mut tall, Pt::new(512.0, 512.0), Rgb::BLACK);
        assert_eq!(lines_by(&ink(&tall).unwrap()), "tall");
    }

    #[test]
    fn small_sizes_report_merging_and_loss() {
        // 两个竖条，间隙 40：按对齐关键线的口径，这个间隙在 32px 下有 1.96px，分得开；
        // 在 16px 下不到 1px，两侧的像素都有一半以上被盖住——粘在一起
        let mut bars = Document::new(Default::default());
        for x in [430.0, 570.0] {
            bars.execute(Command::AddShape(ShapeGeom::rect(Pt::new(x, 512.0), 100.0, 600.0, 0.0)))
                .unwrap();
            filled(&mut bars, Pt::new(x, 512.0), Rgb::BLACK);
        }
        let body = ink(&bars).unwrap();
        let vp = viewport_of(&bars, &body);
        let (tracked, union_area) = parts(&bars, &body, vp);
        assert_eq!(tracked.len(), 2);
        assert!(test_size(&bars, &tracked, union_area, 64, vp).ok());
        assert!(test_size(&bars, &tracked, union_area, 32, vp).ok());
        let small = test_size(&bars, &tracked, union_area, 16, vp);
        assert!(!small.ok());
        assert_eq!(small.merged, vec![(0, 1)]);

        // 大圆旁边的小圆点（直径 30）：16px 下不足一个像素，消失
        let mut dot = disc();
        dot.execute(Command::AddShape(ShapeGeom::circle(Pt::new(512.0, 120.0), 15.0)))
            .unwrap();
        filled(&mut dot, Pt::new(512.0, 120.0), Rgb::BLACK);
        let body = ink(&dot).unwrap();
        let vp = viewport_of(&dot, &body);
        let (tracked, union_area) = parts(&dot, &body, vp);
        assert_eq!(tracked.len(), 2);
        assert!(test_size(&dot, &tracked, union_area, 64, vp).ok());
        let small = test_size(&dot, &tracked, union_area, 16, vp);
        assert_eq!(small.lost, vec![1], "the smaller part vanishes");
    }

    #[test]
    fn check_reports_size_color_and_structure() {
        // 偏小、偏心的主体 + 一种在深浅背景上都不清晰的中间调
        let mut doc = disc();
        doc.execute(Command::ScaleShape(crate::model::ShapeId(1), 0.5)).unwrap();
        let report = check(&doc).unwrap();
        assert_eq!(report["ink"]["w"], 200.0);
        assert_eq!(report["keyline"]["name"], "circle");
        let issues = report["issues"].as_array().unwrap();
        assert!(issues.iter().any(|i| i["msg"].as_str().unwrap().contains("整体偏小")));
        assert_eq!(report["small_size"]["min_ok_px"], 16);
        assert!(report["preview_16"].as_str().unwrap().lines().count() == 16);
        assert!(report["preview_32"].as_str().unwrap().lines().count() == 32);
        assert_eq!(report["detail"]["smallest_hole"], Value::Null);

        // 没有填色：给出提示而不是 panic
        let empty = Document::new(Default::default());
        assert!(check(&empty).is_err());
    }

    #[test]
    fn angles_are_merged_into_families() {
        let mut doc = Document::new(Default::default());
        doc.execute(Command::AddShape(ShapeGeom::line(Pt::new(0.0, 0.0), Pt::new(100.0, 100.0))))
            .unwrap();
        doc.execute(Command::AddShape(ShapeGeom::line(Pt::new(0.0, 1024.0), Pt::new(1024.0, 0.0))))
            .unwrap();
        doc.execute(Command::AddShape(ShapeGeom::line(Pt::new(512.0, 0.0), Pt::new(512.0, 1024.0))))
            .unwrap();
        // 反向的 45°（第二段的 135°）与 90° 竖线各成一类；没有水平线
        let rounded: Vec<f64> = line_angles(&doc).iter().map(|a| a.round()).collect();
        assert_eq!(rounded, vec![45.0, 90.0, 135.0]);

        // 圆没有直线方向
        assert!(line_angles(&disc()).is_empty());
    }
}
