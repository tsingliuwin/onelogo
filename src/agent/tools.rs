//! Agent 可调用的工具：JSON Schema 定义与分发。所有工具最终都走 `Document::execute`，
//! 与手动操作共享同一套命令与撤销语义。

use crate::agent::llm::ToolCall;
use crate::color::Rgb;
use crate::geometry::Pt;
use crate::model::templates::Pattern;
use crate::model::{Command, Document, Motif, Outcome, ShapeGeom, ShapeId};
use crate::agent::direction::CreativeDirection;
use serde_json::{json, Value};
use std::f64::consts::PI;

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
        tool("add_circle", "添加一个构建圆：默认给圆心 + 半径；需要与既有图形精确贴合时改用关系参数（inscribed_in 内切于正多边形、circumscribed_around 外接于正多边形、tangent_to 与圆精确相切），圆心半径由引擎精确导出，杜绝手算误差。", obj(merge(vec![xy("圆心（tangent_to 时决定相切方向；inscribed/circumscribed 时可省略）"), json!({
            "r": { "type": "number", "description": "半径（用关系参数时省略）" },
            "inscribed_in": { "type": "integer", "description": "内切于该正多边形：与每条边精确相切" },
            "circumscribed_around": { "type": "integer", "description": "外接于该正多边形：精确过每个顶点" },
            "tangent_to": { "type": "integer", "description": "与该圆精确相切：半径由两圆心距离导出" },
            "internal": { "type": "boolean", "description": "配合 tangent_to：true 为内切（本圆在目标圆内部），默认 false 外切" }
        })]), &[])),
        tool("add_rect", "添加矩形（中心 + 宽高，可选旋转角）。", obj(
            merge(vec![xy("中心"), json!({
                "w": { "type": "number" }, "h": { "type": "number" },
                "rotation_deg": { "type": "number", "description": "绕中心的角度（y 向下坐标系中正值顺时针），默认 0" }
            })]),
            &["x", "y", "w", "h"])),
        tool("add_polygon", "添加正多边形（中心 + 外接圆半径 + 边数，可选旋转角）；需要顶点精确落在圆上时用 inscribed_in（内接），各边与圆精确相切时用 circumscribed_around（外切）——引擎精确构造，不要自己算三角函数。", obj(merge(vec![xy("中心（用关系参数时可省略）"), json!({
            "r": { "type": "number", "description": "外接圆半径（用关系参数时省略）" },
            "sides": { "type": "integer", "description": "边数 3–24" },
            "rotation_deg": { "type": "number", "description": "第一个顶点的角度，默认 -90（顶点朝上）" },
            "inscribed_in": { "type": "integer", "description": "内接于该圆（或正多边形的外接圆）：顶点精确落在圆上" },
            "circumscribed_around": { "type": "integer", "description": "外切于该圆：每条边与圆精确相切" }
        })]), &["sides"])),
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
        tool("add_motif", "一步画出常用造型并上色：引擎自动画出它的构建图形，并给造型覆盖的每一块区域填色（被已有图形切开的每一块都会填到）。kind：disc 圆、ring 圆环、arc 弧线、sector 扇形、crescent 月牙、leaf 叶片（count 大于 1 时是绕中心排列的花瓣）、pill 胶囊、cross 十字、poly 正多边形（给 thickness 则是空心的多边形环）、rays 放射线、dots 圆点环、star 星形、bars 平行条纹、pin 定位标记、drop 水滴、wave 波浪。color 为 null 时不上色，而是清除造型范围内的填色，用来镂空，或在实形上切出条纹、缺口、负空间。", obj(json!({
            "kind": { "type": "string", "enum": ["disc", "ring", "arc", "sector", "crescent", "leaf", "pill", "cross", "poly", "rays", "dots", "star", "bars", "pin", "drop", "wave"] },
            "x": { "type": "number", "description": "中心的 x 坐标，省略时为画板中心 512" },
            "y": { "type": "number", "description": "中心的 y 坐标，省略时为画板中心 512" },
            "size": { "type": "number", "description": "基准尺寸：多数造型是外半径；叶片 / 胶囊 / 十字 / 条纹是半长；波浪是振幅（波峰到中轴的距离）" },
            "rotation_deg": { "type": "number", "description": "方向角（度，正值顺时针）：弧线与扇形的起始边、月牙开口的方向、叶片 / 胶囊 / 条纹的轴向、定位标记与水滴的尖端方向，默认 0" },
            "thickness": { "type": "number", "description": "粗细：圆环与弧线的线宽、叶片的宽度、胶囊 / 十字 / 波浪的厚度、条纹的条宽、放射线与圆点的粗细、多边形环的内外半径差。省略时用各自的常规比例" },
            "span_deg": { "type": "number", "description": "弧线 / 扇形的角度范围（默认弧线 240、扇形 90）" },
            "count": { "type": "integer", "description": "数量：花瓣的片数、弧线 / 扇形的旋转份数、放射线 / 圆点 / 条纹的个数、多边形的边数（默认 6）、星形的角数（默认 5，5–12）、波浪的段数（默认 4）" },
            "inner": { "type": "number", "description": "放射线离开中心的起点半径；条纹之间的间隙宽（默认等于条宽）" },
            "color": { "type": ["string", "null"], "description": "填色，十六进制或颜色名；null 表示清除填色（镂空）" }
        }), &["kind", "size", "color"])),
        tool("propose_design_directions", "为一次新的设计确定方向。先读懂用户的需求，再从这家品牌本身出发——它是什么、想让人产生什么感受、名称或首字母里有什么可用——提出 3 个互不相同的设计方向：每个方向都要具体到这个品牌，换成别的品牌就不成立，并且说得出它的巧思（一形两读、负空间藏形、共用边、出人意料的比例）和三个层次（主体形、次级元素、细节）；只有一个主体形加一个配角的构思是草图，不要提。几个方向在寓意和构图上都要明显不同；避开靶心式同心圆、圆或六边形里放三角形或字母、三个交叠的圆、圆环开缺口、绕中心排列的花瓣或圆点这些用滥的构图；用户明确提出的构图、颜色、风格，每个方向都要遵守。系统会从中选定一个并返回，之后的设计严格按选定的方向进行。只在一次新的设计开始时调用一次，在画任何图形之前调用。", obj(json!({
            "directions": { "type": "array", "description": "3 个设计方向；各字段都写成短语，不要写成段落", "items": obj(json!({
                "concept": { "type": "string", "description": "一句话概念，不超过 35 字：用〈几何手法〉表达〈品牌含义〉，并点出它的巧思；其余理由不要写在这里" },
                "composition": { "type": "string", "description": "构图，不超过 40 字：主体形与次级元素怎样安排在画面里，留白在哪里" },
                "layers": { "type": "string", "description": "三个层次，用 / 分开、各一句，不超过 45 字：主体形 / 次级元素 / 细节。次级元素要与主体有关系（从主体延伸、共用一条边、在负空间里回应主体）" },
                "action": { "type": "string", "description": "造型手法，例如切割、错位、负空间、共用形、条纹分割、渐变节奏、断开留白、交叠换色、旋转重复、弧线延伸" },
                "weight": { "type": "string", "description": "分量：厚重、适中或轻盈" },
                "palette": { "type": "string", "description": "色彩倾向，不超过 25 字" }
            }), &["concept", "composition", "layers", "action", "weight", "palette"]) }
        }), &["directions"])),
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
            "min_area": { "type": "number", "description": "只列面积不小于此值的区域（默认 100，碎小的面不列出）" },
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
        tool("trim_fills", "沿构建图形 id 的轮廓裁剪已有的填色：这个图形的轮廓切开的已填色区域里，伸出轮廓之外的部分取消填色，轮廓之内的保持不变；没有被它切到的区域不受影响。把需要保留的部分包在轮廓里面，用它削去一组色块多余的一端（例如用一个向下的三角形把几道斜条纹削成螺钉的尖头，条纹在三角形里的部分保留，伸出去的部分去掉）。先用 add_polygon / add_circle / add_rect / add_motif 画出这个图形，再调用本工具。", obj(json!({
            "id": { "type": "integer", "description": "用作裁剪轮廓的构建图形 id" }
        }), &["id"])),
        tool("set_background", "设置画板背景色。", obj(json!({
            "color": { "type": ["string", "null"], "description": "背景色，null 表示透明" }
        }), &[])),
        tool("preview", "返回当前 logo 的 ASCII 预览（每个字母一种填色，'.' 为未填色）与统计，用于自检。", obj(json!({}), &[])),
        tool("fit_design", "把整个构图（全部构建图形与填色）等比缩放并居中，使已填色的图形主体恰好落满一条关键线：logo 四周留出标准白边，体量与其他标志一致。初稿填色后调用一次；keyline 省略时按主体形状自动选择（接近方形的用方形关键线，圆润或带尖角的用圆形关键线，细长的用横 / 竖长方形关键线）。返回适配后的检查结果（issues）与最小使用尺寸，之后不必紧接着再调用 check_design。注意：构建图形伸出画板的部分原本被裁掉，整体缩放后可能进入画板而显现出来。", obj(json!({
            "keyline": { "type": "string", "enum": ["auto", "square", "circle", "tall", "wide"], "description": "对齐哪条关键线，默认 auto" }
        }), &[])),
        tool("move_design", "整体平移全部构建图形与填色（不改变大小），用于光学重心的微调。", obj(json!({
            "dx": { "type": "number", "description": "横向位移（向右为正）" },
            "dy": { "type": "number", "description": "纵向位移（向下为正）" }
        }), &["dx", "dy"])),
        tool("check_design", "设计检查：对照商业级 logo 的标准给出数值和修改建议——主体大小与关键线的匹配、居中、面积重心、配色对比度、小尺寸（64 / 48 / 32 / 24 / 16px）下各部分是否粘连或消失、最小细节、线条角度；structure 给出画面的结构（色块、层次、镂空、重复元素，主体是否只是一整块单色），供打磨时对照；并附 16px 与 32px 的单色剪影预览。issues 的每一项都带修法。初稿完成后调用，按建议修改后再检查；通过之后结果里的 polish 会提示还需要打磨。", obj(json!({}), &[])),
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

// ---------- 关系构造（内接 / 外切 / 相切） ----------
// 模型手算三角函数必然有误差（顶点戳出圆几像素），贴合关系一律由引擎精确导出。

/// 取关系参数（inscribed_in / circumscribed_around / tangent_to）指向的目标图形。
fn refer_shape(doc: &Document, args: &Value, key: &str) -> Result<Option<ShapeGeom>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let id = v
                .as_u64()
                .map(ShapeId)
                .ok_or_else(|| format!("参数 `{key}` 应为图形 id（整数）"))?;
            let geom = doc
                .shape(id)
                .ok_or_else(|| format!("图形 #{} 不存在，用 list_shapes 查看当前 id", id.0))?
                .geom;
            Ok(Some(geom))
        }
    }
}

/// 圆心缺失时的报错（关系构造里只有 inscribed/circumscribed 可省略圆心）。
fn require_center(c: Pt) -> Result<Pt, String> {
    if c.x.is_finite() && c.y.is_finite() {
        Ok(c)
    } else {
        Err("此构造需要给出圆心 x/y".into())
    }
}

/// add_circle 的几何：默认圆心 + 半径；给出关系参数时由目标图形精确导出。
fn circle_geom(doc: &Document, args: &Value) -> Result<ShapeGeom, String> {
    let c = face_point(args);
    if let Some(t) = refer_shape(doc, args, "inscribed_in")? {
        // 内切于正多边形：与每条边精确相切，r = R·cos(π/n)
        let ShapeGeom::Polygon { c: pc, r: pr, sides, .. } = t else {
            return Err("inscribed_in 的目标应为正多边形".into());
        };
        return Ok(ShapeGeom::circle(pc, pr * (PI / sides as f64).cos()));
    }
    if let Some(t) = refer_shape(doc, args, "circumscribed_around")? {
        // 外接于正多边形：精确过每个顶点
        let ShapeGeom::Polygon { c: pc, r: pr, .. } = t else {
            return Err("circumscribed_around 的目标应为正多边形".into());
        };
        return Ok(ShapeGeom::circle(pc, pr));
    }
    if let Some(t) = refer_shape(doc, args, "tangent_to")? {
        // 与圆精确相切：半径 = 圆心距 ∓ 目标半径（外切 d-r₀；内切 r₀-d）
        let ShapeGeom::Circle { c: tc, r: r0 } = t else {
            return Err("tangent_to 的目标应为圆".into());
        };
        let c = require_center(c)?;
        let d = c.dist(tc);
        let internal = args.get("internal").and_then(Value::as_bool).unwrap_or(false);
        let r = if internal { r0 - d } else { d - r0 };
        if r < 0.5 {
            return Err(format!(
                "圆心距目标圆 {d:.1}，无法{}相切（把本圆圆心放得离目标圆{}一些）",
                if internal { "内切" } else { "外切" },
                if internal { "近" } else { "远" }
            ));
        }
        return Ok(ShapeGeom::circle(c, r));
    }
    let c = require_center(c)?;
    Ok(ShapeGeom::circle(c, f64_arg(args, "r")?))
}

/// add_polygon 的几何：默认中心 + 外接圆半径；给出关系参数时精确导出。
fn polygon_geom(doc: &Document, args: &Value, sides: u32, rot_deg: f64) -> Result<ShapeGeom, String> {
    if let Some(t) = refer_shape(doc, args, "inscribed_in")? {
        // 内接：顶点精确落在目标圆（或目标正多边形的外接圆）上
        let (c, r) = match t {
            ShapeGeom::Circle { c, r } => (c, r),
            ShapeGeom::Polygon { c, r, .. } => (c, r),
            _ => return Err("inscribed_in 的目标应为圆或正多边形".into()),
        };
        return Ok(ShapeGeom::polygon(c, r, sides, rot_deg));
    }
    if let Some(t) = refer_shape(doc, args, "circumscribed_around")? {
        // 外切：每条边与目标圆精确相切，外接圆半径 r / cos(π/n)
        let ShapeGeom::Circle { c, r } = t else {
            return Err("circumscribed_around 的目标应为圆".into());
        };
        return Ok(ShapeGeom::polygon(c, r / (PI / sides as f64).cos(), sides, rot_deg));
    }
    let c = require_center(face_point(args))?;
    Ok(ShapeGeom::polygon(c, f64_arg(args, "r")?, sides, rot_deg))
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

/// 整体缩放或平移之后，模型手里原有的区域坐标全部失效。把已填色区域现在的代表点直接
/// 给出来，免得它拿旧坐标去改色、填到背景上。
fn moved_regions_json(doc: &Document) -> Value {
    let regions: Vec<Value> = (0..doc.arrangement.faces.len())
        .filter(|&i| doc.fill_color_of_face(i).is_some())
        .map(|i| region_json(doc, i))
        .collect();
    json!({
        "note": "构图整体变了位置：之前得到的区域坐标已失效。下面是已填色区域现在的代表点；其它区域请重新 list_regions。",
        "regions": regions,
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
    // 每个工具只报告自己这条命令取消掉的填色
    doc.lost_fills.clear();
    let mut out = execute_named(doc, &call.function.name, &args)?;
    note_dropped_fills(doc, &mut out);
    Ok(out)
}

/// 改动图形之后，有的填色会因为它所在的那块区域并进了旁边原本不是这种颜色的区域而被取消。
/// 写进结果里，模型能当场知道少了一块并处理，不用等到预览时才发现。
fn note_dropped_fills(doc: &Document, out: &mut Value) {
    if doc.lost_fills.is_empty() {
        return;
    }
    let Some(obj) = out.as_object_mut() else { return };
    obj.insert(
        "dropped_fills".into(),
        json!({
            "count": doc.lost_fills.len(),
            "note": "这些填色所在的区域并进了旁边原本不是这种颜色的区域，已取消填色；需要的话请重新填色或调整图形",
            "regions": doc
                .lost_fills
                .iter()
                .map(|f| json!({ "x": (f.seed.x * 10.0).round() / 10.0, "y": (f.seed.y * 10.0).round() / 10.0, "color": f.color.to_hex() }))
                .collect::<Vec<_>>(),
        }),
    );
}

fn execute_named(doc: &mut Document, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "add_circle" => {
            let g = circle_geom(doc, args)?;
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
            let g = polygon_geom(doc, args, sides, opt_f64(args, "rotation_deg", -90.0))?;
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
            // 默认不列碎面：相切处面积为零的面，代表点落在边界上，按点填色会填到相邻的区域
            let min_area = opt_f64(args, "min_area", crate::model::MIN_FACE_AREA * 4.0);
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
        "fit_design" => {
            let keyline = args.get("keyline").and_then(Value::as_str).unwrap_or("auto");
            let plan = crate::design::fit_plan(doc, keyline)?;
            doc.execute(Command::TransformAll {
                factor: plan.factor,
                about: plan.about,
                center: plan.center,
            })?;
            let ink = crate::design::ink(doc).ok_or("适配后没有已填色的区域")?;
            let mut result = json!({
                "ok": true,
                "keyline": plan.keyline.name,
                "scale": (plan.factor * 1000.0).round() / 1000.0,
                "ink": ink_json(&ink),
            });
            // 顺带带上适配后的检查结果，省去紧跟着的一次 check_design
            if let Ok(report) = crate::design::check(doc) {
                result["issues"] = report["issues"].clone();
                result["min_ok_px"] = report["small_size"]["min_ok_px"].clone();
            }
            result["filled"] = moved_regions_json(doc);
            Ok(result)
        }
        "add_motif" => {
            let m = Motif {
                kind: args.get("kind").and_then(Value::as_str).ok_or("缺少参数 `kind`")?.to_string(),
                c: Pt::new(opt_f64(args, "x", 512.0), opt_f64(args, "y", 512.0)),
                size: f64_arg(args, "size")?,
                rotation_deg: opt_f64(args, "rotation_deg", 0.0),
                thickness: args.get("thickness").and_then(Value::as_f64),
                span_deg: args.get("span_deg").and_then(Value::as_f64),
                count: args.get("count").and_then(Value::as_u64).map(|n| n as u32),
                inner: args.get("inner").and_then(Value::as_f64),
            };
            // color 必须写明：漏掉时若按镂空处理，会把已有的填色清掉
            let color = match args.get("color") {
                Some(Value::Null) => None,
                Some(Value::String(s)) => Some(parse_color(s)?),
                Some(_) => return Err("参数 `color` 应为颜色字符串或 null".into()),
                None => return Err("缺少参数 `color`（填色，或用 null 表示镂空）".into()),
            };
            let stamp = crate::model::motifs::build(&m, color)?;
            match doc.execute(Command::Stamp(stamp))? {
                Outcome::Stamped { shapes, filled } => Ok(json!({
                    "ok": true,
                    "ids": shapes.iter().map(|i| i.0).collect::<Vec<_>>(),
                    "filled": filled,
                    "color": color.map(|c| c.to_hex()),
                })),
                _ => Ok(json!({ "ok": true, "ids": [], "filled": 0, "color": color.map(|c| c.to_hex()) })),
            }
        }
        "propose_design_directions" => {
            let list = CreativeDirection::parse_all(args)?;
            let chosen = CreativeDirection::choose(&list);
            Ok(json!({
                "ok": true,
                "count": list.len(),
                "selected": {
                    "concept": chosen.concept,
                    "composition": chosen.composition,
                    "layers": chosen.layers,
                    "action": chosen.action,
                    "weight": chosen.weight,
                    "palette": chosen.palette,
                },
            }))
        }
        "trim_fills" => {
            let id = shape_id(args)?;
            let removed = match doc.execute(Command::TrimFills(id))? {
                Outcome::FilledFaces(n) => n,
                _ => 0,
            };
            Ok(json!({ "ok": true, "id": id.0, "removed": removed }))
        }
        "move_design" => {
            let d = Pt::new(f64_arg(args, "dx")?, f64_arg(args, "dy")?);
            doc.execute(Command::TransformAll { factor: 1.0, about: Pt::default(), center: d })?;
            let mut out = json!({ "ok": true, "moved": [d.x, d.y] });
            out["filled"] = moved_regions_json(doc);
            Ok(out)
        }
        "check_design" => crate::design::check(doc),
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

/// 图形主体的外接框，坐标保留一位小数。
fn ink_json(ink: &crate::design::Ink) -> Value {
    let r = |v: f64| (v * 10.0).round() / 10.0;
    let b = ink.bbox;
    json!({
        "x": r(b.x0),
        "y": r(b.y0),
        "w": r(b.width()),
        "h": r(b.height()),
        "cx": r(b.center().x),
        "cy": r(b.center().y),
    })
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
