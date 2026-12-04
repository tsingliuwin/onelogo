//! Agent 可调用的工具：JSON Schema 定义与分发。所有工具最终都走 `Document::execute`，
//! 与手动操作共享同一套命令与撤销语义。

use crate::agent::llm::ToolCall;
use crate::color::Rgb;
use crate::geometry::Pt;
use crate::model::templates::Pattern;
use crate::model::{Command, Document, Outcome, ShapeGeom, ShapeId};
use serde_json::{json, Value};

fn tool(name: &str, description: &str, params: Value) -> Value {
    json!({
        "type": "function",
        "function": { "name": name, "description": description, "parameters": params }
    })
}

fn obj(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

/// 合并若干 JSON 对象的键。
fn merge(parts: Vec<Value>) -> Value {
    let mut out = serde_json::Map::new();
    for p in parts {
        if let Some(o) = p.as_object() {
            for (k, v) in o {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

/// 工具清单（OpenAI function calling 格式）。
pub fn schemas() -> Value {
    let xy = |what: &str| {
        json!({
            "x": { "type": "number", "description": format!("{what}的 x 坐标（画板 0–1024，向右为正）") },
            "y": { "type": "number", "description": format!("{what}的 y 坐标（画板 0–1024，向下为正）") },
        })
    };
    let color = |desc: &str| {
        json!({ "type": "string", "description": format!("{desc}，十六进制如 \"#1F6FEB\"，或颜色名如 \"navy\"、\"gold\"") })
    };
    json!([
        tool("add_circle", "在画板上添加一个构建圆（圆心 + 半径）。", obj(
            merge(vec![xy("圆心"), json!({ "r": { "type": "number", "description": "半径" } })]),
            &["x", "y", "r"])),
        tool("add_rect", "添加矩形（中心 + 宽高，可选旋转角）。", obj(
            merge(vec![xy("中心"), json!({
                "w": { "type": "number" }, "h": { "type": "number" },
                "rotation_deg": { "type": "number", "description": "绕中心的角度（y 向下坐标系中正值顺时针），默认 0" }
            })]),
            &["x", "y", "w", "h"])),
        tool("add_polygon", "添加正多边形（中心 + 外接圆半径 + 边数，可选旋转角）。", obj(
            merge(vec![xy("中心"), json!({
                "r": { "type": "number", "description": "外接圆半径" },
                "sides": { "type": "integer", "description": "边数 3–24" },
                "rotation_deg": { "type": "number", "description": "第一个顶点的角度，默认 -90（顶点朝上）" }
            })]),
            &["x", "y", "r", "sides"])),
        tool("add_line", "添加一条经过两点的构建直线（自动延伸并裁剪到画板）。", obj(json!({
            "x1": { "type": "number" }, "y1": { "type": "number" },
            "x2": { "type": "number" }, "y2": { "type": "number" }
        }), &["x1", "y1", "x2", "y2"])),
        tool("add_pattern", "一次插入一组构图模板：重叠圆阵（生命之花）、同心圆、方格线、黄金圆螺线、旋转多边形阵列。", obj(merge(vec![xy("模板中心（默认画板中心）"), json!({
            "kind": { "type": "string", "enum": ["overlapping_circles", "concentric", "square_grid", "golden_circles", "rotated_polygons"] },
            "r": { "type": "number", "description": "基准半径" },
            "cols": { "type": "integer", "description": "overlapping_circles / square_grid 的列数" },
            "rows": { "type": "integer", "description": "overlapping_circles / square_grid 的行数" },
            "count": { "type": "integer", "description": "concentric / golden_circles 的圆数" },
            "ratio": { "type": "number", "description": "concentric 相邻半径比（0–1）" },
            "sides": { "type": "integer", "description": "rotated_polygons 的边数" },
            "copies": { "type": "integer", "description": "rotated_polygons 的份数" },
            "step_deg": { "type": "number", "description": "rotated_polygons 每份旋转的角度" },
            "start_deg": { "type": "number", "description": "golden_circles 的起始方向角" }
        })]), &["kind"])),
        tool("move_shape", "平移一个构建图形。", obj(json!({
            "id": { "type": "integer" }, "dx": { "type": "number" }, "dy": { "type": "number" }
        }), &["id", "dx", "dy"])),
        tool("rotate_shape", "绕自身中心旋转一个构建图形。", obj(json!({
            "id": { "type": "integer" }, "deg": { "type": "number" }
        }), &["id", "deg"])),
        tool("scale_shape", "绕自身中心等比缩放一个构建图形。", obj(json!({
            "id": { "type": "integer" }, "factor": { "type": "number" }
        }), &["id", "factor"])),
        tool("remove_shape", "删除一个构建图形（其切出的区域随之合并，填充会尽量保留）。", obj(json!({
            "id": { "type": "integer" }
        }), &["id"])),
        tool("mirror_shapes", "关于画板中心线镜像若干图形（ids 省略表示全部图形）。", obj(json!({
            "ids": { "type": "array", "items": { "type": "integer" }, "description": "要镜像的图形 id" },
            "horizontal": { "type": "boolean", "description": "true 为左右镜像，false 为上下镜像，默认 true" }
        }), &[])),
        tool("list_shapes", "列出当前所有构建图形及其参数。", obj(json!({}), &[])),
        tool("list_regions", "列出画板被切分出的区域：每项给出严格位于区域内部的代表点 (x, y)、面积、边数、所在深度与填充状态。用代表点调用 fill_region。", obj(json!({
            "min_area": { "type": "number", "description": "只列面积不小于此值的区域" },
            "max_results": { "type": "integer", "description": "最多返回条数，默认 120（按面积降序）" },
            "unfilled_only": { "type": "boolean", "description": "只列未填色的区域，默认 false" }
        }), &[])),
        tool("fill_region", "给包含点 (x, y) 的区域填色（用 list_regions 给出的代表点）。", obj(
            merge(vec![xy("区域内的点"), json!({ "color": color("填充色") })]),
            &["x", "y", "color"])),
        tool("unfill_region", "取消包含点 (x, y) 的区域的填充。", obj(xy("区域内的点"), &["x", "y"])),
        tool("set_fill_color", "修改包含点 (x, y) 的区域的颜色；若未填充则直接填充。", obj(
            merge(vec![xy("区域内的点"), json!({ "color": color("新颜色") })]),
            &["x", "y", "color"])),
        tool("fill_similar", "把与包含点 (x, y) 的区域几何相似的所有区域（含自身，即图案中的对称副本）统一设为同一颜色：未填充的填充，已填充的改色。color 为 null 时取消这些区域的填充。", obj(
            merge(vec![xy("区域内的点"), json!({ "color": { "type": ["string", "null"], "description": "目标颜色，null 表示取消填充" } })]),
            &["x", "y", "color"])),
        tool("set_background", "设置画板背景色。", obj(json!({
            "color": { "type": ["string", "null"], "description": "背景色，null 表示透明" }
        }), &[])),
        tool("preview", "返回当前 logo 的 ASCII 预览（每个字母一种填色，'.' 为未填色）与统计，用于自检。", obj(json!({}), &[])),
        tool("clear", "清空全部构建图形与填充，重新开始。", obj(json!({}), &[])),
    ])
}

// ---------- 参数读取 ----------

fn missing(name: &str) -> String {
    format!("缺少参数 `{name}`")
}

fn f64_arg(args: &Value, name: &str) -> Result<f64, String> {
    args.get(name)
        .and_then(Value::as_f64)
        .ok_or_else(|| missing(name))
}

fn opt_f64(args: &Value, name: &str, default: f64) -> f64 {
    args.get(name).and_then(Value::as_f64).unwrap_or(default)
}

fn opt_u32(args: &Value, name: &str, default: u32) -> u32 {
    args.get(name).and_then(Value::as_f64).map(|v| v.round().max(0.0) as u32).unwrap_or(default)
}

fn color_arg(args: &Value, name: &str) -> Result<Rgb, String> {
    let s = args
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("参数 `{name}` 应为颜色字符串"))?;
    parse_color(s)
}

/// 解析 `#RRGGBB` 或常见颜色名。
pub fn parse_color(s: &str) -> Result<Rgb, String> {
    if let Some(c) = Rgb::parse_hex(s) {
        return Ok(c);
    }
    let key = s.trim().to_ascii_lowercase();
    Rgb::named(&key).ok_or_else(|| format!("无法识别颜色 `{s}`"))
}

fn ids_of(doc: &Document) -> Vec<u64> {
    doc.shapes.iter().map(|s| s.id.0).collect()
}

fn ids_json(ids: &[ShapeId]) -> Value {
    json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() })
}

fn region_json(doc: &Document, i: usize) -> Value {
    let f = &doc.arrangement.faces[i];
    json!({
        "id": i,
        "x": (f.sample.x * 10.0).round() / 10.0,
        "y": (f.sample.y * 10.0).round() / 10.0,
        "area": f.area.round(),
        "edges": f.loops.iter().map(|l| l.len()).sum::<usize>(),
        "depth": f.depth,
        "filled": doc.fill_color_of_face(i).is_some(),
        "color": doc.fill_color_of_face(i).map(|c| c.to_hex()),
    })
}

/// ASCII 预览：`cols × rows` 网格，每个填色一种字母。
pub fn preview(doc: &Document, cols: usize) -> Value {
    let rows = ((cols as f64) * (doc.artboard.h / doc.artboard.w)).round().max(1.0) as usize;
    let mut colors: Vec<Rgb> = Vec::new();
    let mut grid = String::new();
    for j in 0..rows {
        for i in 0..cols {
            let p = Pt::new(
                (i as f64 + 0.5) * doc.artboard.w / cols as f64,
                (j as f64 + 0.5) * doc.artboard.h / rows as f64,
            );
            match doc.face_at(p).and_then(|f| doc.fill_color_of_face(f)) {
                Some(c) => {
                    let k = match colors.iter().position(|&x| x == c) {
                        Some(k) => k,
                        None => {
                            colors.push(c);
                            colors.len() - 1
                        }
                    };
                    grid.push((b'A' + k.min(25) as u8) as char);
                }
                None => grid.push('.'),
            }
        }
        grid.push('\n');
    }
    let legend: Vec<String> = colors
        .iter()
        .enumerate()
        .map(|(k, c)| format!("{}={}", (b'A' + k.min(25) as u8) as char, c.to_hex()))
        .collect();
    json!({
        "grid": grid,
        "legend": legend.join(" "),
        "filled_regions": doc.filled_face_count(),
        "regions": doc.arrangement.faces.len(),
        "shapes": doc.shapes.len(),
    })
}

fn shape_json(s: &crate::model::Shape) -> Value {
    let mut v = s.geom.to_json();
    if let Some(o) = v.as_object_mut() {
        o.insert("id".into(), json!(s.id.0));
        o.insert("visible".into(), json!(s.visible));
    }
    v
}

fn face_point(args: &Value) -> Pt {
    Pt::new(opt_f64(args, "x", f64::NAN), opt_f64(args, "y", f64::NAN))
}

// ---------- 分发 ----------

/// 执行一次工具调用，返回给模型的 JSON 结果。
pub fn execute(doc: &mut Document, call: &ToolCall) -> Result<Value, String> {
    let args = call.args()?;
    if args.get("x").and_then(Value::as_f64).is_some_and(f64::is_nan) {
        return Err("参数 `x`/`y` 缺失".into());
    }
    execute_named(doc, &call.function.name, &args)
}

fn execute_named(doc: &mut Document, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "add_circle" => {
            let g = ShapeGeom::circle(face_point(args), f64_arg(args, "r")?);
            ids(&doc.execute(Command::AddShape(g))?)
        }
        "add_rect" => {
            let g = ShapeGeom::rect(
                face_point(args),
                f64_arg(args, "w")?,
                f64_arg(args, "h")?,
                opt_f64(args, "rotation_deg", 0.0),
            );
            ids(&doc.execute(Command::AddShape(g))?)
        }
        "add_polygon" => {
            let sides = opt_u32(args, "sides", 6).clamp(3, 24);
            let g = ShapeGeom::polygon(face_point(args), f64_arg(args, "r")?, sides, opt_f64(args, "rotation_deg", -90.0));
            ids(&doc.execute(Command::AddShape(g))?)
        }
        "add_line" => {
            let g = ShapeGeom::line(
                Pt::new(f64_arg(args, "x1")?, f64_arg(args, "y1")?),
                Pt::new(f64_arg(args, "x2")?, f64_arg(args, "y2")?),
            );
            ids(&doc.execute(Command::AddShape(g))?)
        }
        "add_pattern" => {
            let c = doc.bounds();
            let center = if args.get("x").is_some() || args.get("y").is_some() {
                Pt::new(opt_f64(args, "x", c.center().x), opt_f64(args, "y", c.center().y))
            } else {
                c.center()
            };
            let kind = args.get("kind").and_then(Value::as_str).unwrap_or("");
            let pat = match kind {
                "overlapping_circles" => Pattern::OverlappingCircles {
                    c: center,
                    r: opt_f64(args, "r", 140.0),
                    cols: opt_u32(args, "cols", 3),
                    rows: opt_u32(args, "rows", 3),
                },
                "concentric" => Pattern::Concentric {
                    c: center,
                    r: opt_f64(args, "r", 420.0),
                    count: opt_u32(args, "count", 6),
                    ratio: opt_f64(args, "ratio", 0.75),
                },
                "square_grid" => Pattern::SquareGrid {
                    cols: opt_u32(args, "cols", 4),
                    rows: opt_u32(args, "rows", 4),
                },
                "golden_circles" => Pattern::GoldenCircles {
                    c: center,
                    r: opt_f64(args, "r", 420.0),
                    count: opt_u32(args, "count", 7),
                    start_deg: opt_f64(args, "start_deg", 90.0),
                },
                "rotated_polygons" => Pattern::RotatedPolygons {
                    c: center,
                    r: opt_f64(args, "r", 420.0),
                    sides: opt_u32(args, "sides", 6),
                    copies: opt_u32(args, "copies", 3),
                    step_deg: opt_f64(args, "step_deg", 30.0),
                },
                other => return Err(format!("未知模板类型 `{other}`")),
            };
            ids(&doc.execute(Command::AddPattern(pat))?)
        }
        "move_shape" => {
            let id = shape_id(args)?;
            let v = Pt::new(f64_arg(args, "dx")?, f64_arg(args, "dy")?);
            doc.execute(Command::MoveShape(id, crate::geometry::Vc::new(v.x, v.y)))?;
            Ok(json!({ "ok": true, "id": id.0 }))
        }
        "rotate_shape" => {
            let id = shape_id(args)?;
            doc.execute(Command::RotateShape(id, f64_arg(args, "deg")?))?;
            Ok(json!({ "ok": true, "id": id.0 }))
        }
        "scale_shape" => {
            let id = shape_id(args)?;
            doc.execute(Command::ScaleShape(id, f64_arg(args, "factor")?))?;
            Ok(json!({ "ok": true, "id": id.0 }))
        }
        "remove_shape" => {
            let id = shape_id(args)?;
            doc.execute(Command::RemoveShape(id))?;
            Ok(json!({ "ok": true, "id": id.0, "remaining": ids_of(doc) }))
        }
        "mirror_shapes" => {
            let ids: Vec<ShapeId> = match args.get("ids").and_then(Value::as_array) {
                Some(a) => a.iter().filter_map(|v| v.as_u64()).map(ShapeId).collect(),
                None => doc.shapes.iter().map(|s| s.id).collect(),
            };
            if ids.is_empty() {
                return Err("没有可镜像的图形".into());
            }
            let horizontal = args.get("horizontal").and_then(Value::as_bool).unwrap_or(true);
            doc.execute(Command::MirrorShapes { ids, horizontal })?;
            Ok(json!({ "ok": true, "shapes": ids_of(doc) }))
        }
        "list_shapes" => Ok(json!(doc.shapes.iter().map(shape_json).collect::<Vec<_>>())),
        "list_regions" => {
            let min_area = opt_f64(args, "min_area", 0.0);
            let max_results = opt_u32(args, "max_results", 120).clamp(1, 400) as usize;
            let unfilled_only = args.get("unfilled_only").and_then(Value::as_bool).unwrap_or(false);
            let mut idx: Vec<usize> = (0..doc.arrangement.faces.len())
                .filter(|&i| doc.arrangement.faces[i].area >= min_area)
                .filter(|&i| !unfilled_only || doc.fill_color_of_face(i).is_none())
                .collect();
            idx.sort_by(|&a, &b| doc.arrangement.faces[b].area.total_cmp(&doc.arrangement.faces[a].area));
            let total = idx.len();
            idx.truncate(max_results);
            Ok(json!({ "total": total, "returned": idx.len(), "regions": idx.iter().map(|&i| region_json(doc, i)).collect::<Vec<_>>() }))
        }
        "fill_region" => {
            let p = face_point(args);
            let color = color_arg(args, "color")?;
            let face = p_face(doc, p)?;
            match doc.fill_index_of_face(face) {
                Some(_) => {
                    doc.execute(Command::SetFillColor { p, color })?;
                }
                None => {
                    doc.execute(Command::ToggleFill { p, color })?;
                }
            }
            Ok(json!({ "ok": true, "region": face, "color": color.to_hex() }))
        }
        "unfill_region" => {
            let p = face_point(args);
            let face = p_face(doc, p)?;
            doc.execute(Command::Unfill { p })?;
            Ok(json!({ "ok": true, "region": face }))
        }
        "set_fill_color" => {
            let p = face_point(args);
            let color = color_arg(args, "color")?;
            let face = p_face(doc, p)?;
            doc.execute(Command::SetFillColor { p, color })?;
            Ok(json!({ "ok": true, "region": face, "color": color.to_hex() }))
        }
        "fill_similar" => {
            let p = face_point(args);
            // color 必须显式给出：字符串 = 统一设色，null = 取消填充（省略视为参数错误）
            let color = match args.get("color") {
                Some(Value::Null) => None,
                Some(Value::String(s)) => Some(parse_color(s)?),
                None => return Err(missing("color")),
                Some(_) => return Err("参数 `color` 应为颜色字符串或 null".into()),
            };
            match doc.execute(Command::FillSimilar { p, color })? {
                Outcome::FilledFaces(n) => Ok(json!({ "ok": true, "changed": n })),
                _ => Ok(json!({ "ok": true, "changed": 0, "note": "相似区域均已是目标状态" })),
            }
        }
        "set_background" => {
            let bg = match args.get("color") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(parse_color(s)?),
                Some(_) => return Err("参数 `color` 应为颜色字符串或 null".into()),
            };
            doc.execute(Command::SetBackground(bg))?;
            Ok(json!({ "ok": true, "background": bg.map(|c| c.to_hex()) }))
        }
        "preview" => Ok(preview(doc, 40)),
        "clear" => {
            doc.execute(Command::Clear)?;
            Ok(json!({ "ok": true }))
        }
        other => Err(format!("未知工具 `{other}`")),
    }
}

fn ids(outcome: &Outcome) -> Result<Value, String> {
    match outcome {
        Outcome::Shape(id) => Ok(json!({ "id": id.0 })),
        Outcome::Shapes(v) => Ok(ids_json(v)),
        _ => Ok(json!({ "ok": true })),
    }
}

fn shape_id(args: &Value) -> Result<ShapeId, String> {
    args.get("id")
        .and_then(Value::as_u64)
        .map(ShapeId)
        .ok_or_else(|| missing("id"))
}

fn p_face(doc: &Document, p: Pt) -> Result<usize, String> {
    if p.x.is_nan() || p.y.is_nan() {
        return Err("需要同时给出 `x` 与 `y`".into());
    }
    doc.face_at(p).ok_or_else(|| format!("({:.0}, {:.0}) 不在画板内的任何区域上", p.x, p.y))
}
