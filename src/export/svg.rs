//! SVG 导出：区域边界写成精确的 `A` 圆弧命令，不做任何贝塞尔近似。

use std::fmt::Write;

use crate::color::Rgb;
use crate::export::sink::{emit_face, PathSink};
use crate::geometry::{Arrangement, Curve, Pt, Rect};

/// 写 `d` 属性的 sink（文档坐标）。
pub struct SvgSink {
    pub d: String,
    cur: Pt,
}

impl SvgSink {
    pub fn new() -> Self {
        Self {
            d: String::new(),
            cur: Pt::default(),
        }
    }
}

impl Default for SvgSink {
    fn default() -> Self {
        Self::new()
    }
}

fn f(v: f64) -> String {
    let s = format!("{:.3}", v);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl PathSink for SvgSink {
    fn move_to(&mut self, p: Pt) {
        let _ = write!(self.d, "M{} {} ", f(p.x), f(p.y));
        self.cur = p;
    }

    fn line_to(&mut self, p: Pt) {
        let _ = write!(self.d, "L{} {} ", f(p.x), f(p.y));
        self.cur = p;
    }

    fn arc_to(&mut self, _c: Pt, r: f64, sweep: f64, to: Pt) {
        // SVG sweep-flag=1 表示角度增大方向，与本文档坐标（y 向下）一致
        let large = sweep.abs() > std::f64::consts::PI;
        let flag = if sweep > 0.0 { 1 } else { 0 };
        let _ = write!(
            self.d,
            "A{} {} 0 {} {} {} {} ",
            f(r),
            f(r),
            large as u8,
            flag,
            f(to.x),
            f(to.y)
        );
        self.cur = to;
    }

    fn close(&mut self) {
        self.d.push_str("Z ");
    }
}

pub struct SvgOptions {
    /// 是否包含背景矩形。
    pub background: Option<Rgb>,
    /// 是否导出构建辅助线图层（`<g id="guides">`）。
    pub guides: Option<Vec<Vec<Curve>>>,
    pub guide_color: Rgb,
}

/// 生成 SVG 文本。`fill_of` 语义与 PNG 渲染相同。
pub fn svg(arr: &Arrangement, fill_of: impl Fn(usize) -> Option<Rgb>, opts: &SvgOptions) -> String {
    let b: Rect = arr.bounds;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {} {}\" width=\"{}\" height=\"{}\">",
        f(b.x0), f(b.y0), f(b.width()), f(b.height()), f(b.width()), f(b.height())
    );
    if let Some(bg) = opts.background {
        let _ = writeln!(
            out,
            "  <rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{}\"/>",
            f(b.x0), f(b.y0), f(b.width()), f(b.height()), bg.to_hex()
        );
    }
    let mut groups: Vec<(Rgb, Vec<usize>)> = Vec::new();
    for (i, _) in arr.faces.iter().enumerate() {
        if let Some(c) = fill_of(i) {
            match groups.iter_mut().find(|(gc, _)| *gc == c) {
                Some((_, list)) => list.push(i),
                None => groups.push((c, vec![i])),
            }
        }
    }
    for (color, ids) in groups {
        let mut sink = SvgSink::new();
        for &i in &ids {
            emit_face(&arr.faces[i], &arr.pieces, &mut sink);
        }
        let _ = writeln!(
            out,
            "  <path fill=\"{}\" fill-rule=\"nonzero\" d=\"{}\"/>",
            color.to_hex(),
            sink.d.trim_end()
        );
    }
    if let Some(paths) = &opts.guides {
        let _ = writeln!(
            out,
            "  <g id=\"guides\" fill=\"none\" stroke=\"{}\" stroke-width=\"1\" stroke-dasharray=\"4 4\">",
            opts.guide_color.to_hex()
        );
        for path in paths {
            let mut sink = SvgSink::new();
            for (k, c) in path.iter().enumerate() {
                if k == 0 {
                    sink.move_to(c.start());
                }
                match *c {
                    Curve::Line { b, .. } => sink.line_to(b),
                    Curve::Arc { c: ctr, r, sweep, .. } => sink.arc_to(ctr, r, sweep, c.end()),
                }
            }
            if path.first().is_some_and(|c| c.start() == path.last().map(|l| l.end()).unwrap_or_default()) {
                sink.close();
            }
            let _ = writeln!(out, "    <path d=\"{}\"/>", sink.d.trim_end());
        }
        out.push_str("  </g>\n");
    }
    out.push_str("</svg>\n");
    out
}
