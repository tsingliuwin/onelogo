use onelogo::color::Rgb;
use onelogo::geometry::{Pt, Vc};

use onelogo::model::samples;
use onelogo::model::templates::Pattern;
use onelogo::model::{Command, Document, History, ShapeGeom, ShapeId, ShapeKind};

fn board() -> Document {
    Document::new(Default::default())
}

fn c(x: f64, y: f64) -> Pt {
    Pt::new(x, y)
}

#[test]
fn toggle_fill_and_undo() {
    let mut doc = board();
    let mut hist = History::new(50);
    let id = doc.next_shape_id();
    doc.execute(Command::AddShape(ShapeGeom::circle(c(500.0, 500.0), 200.0))).unwrap();
    assert_eq!(id.0, 1);

    hist.record(doc.clone());
    let out = doc
        .execute(Command::ToggleFill {
            p: c(500.0, 500.0),
            color: Rgb::new(0xFF_00_00),
        })
        .unwrap();
    assert!(matches!(out, onelogo::model::Outcome::Filled(true)));
    assert_eq!(doc.filled_face_count(), 1);
    assert_eq!(doc.fill_color_of_face(doc.face_at(c(500.0, 480.0)).unwrap()), Some(Rgb::new(0xFF_00_00)));

    // 撤销回到未填充
    doc = hist.undo(doc.clone()).unwrap();
    assert_eq!(doc.filled_face_count(), 0);
    // 重做
    doc = hist.redo(doc.clone()).unwrap();
    assert_eq!(doc.filled_face_count(), 1);

    // 再点一次取消填充
    doc.execute(Command::ToggleFill {
        p: c(500.0, 500.0),
        color: Rgb::BLACK,
    })
    .unwrap();
    assert_eq!(doc.filled_face_count(), 0);
    assert!(doc.fills.is_empty());
}

#[test]
fn fills_follow_split_and_move() {
    let mut doc = board();
    doc.execute(Command::AddShape(ShapeGeom::circle(c(500.0, 500.0), 200.0))).unwrap();
    doc.execute(Command::ToggleFill {
        p: c(500.0, 500.0),
        color: Rgb::new(0x00_80_00),
    })
    .unwrap();
    assert_eq!(doc.filled_face_count(), 1);

    // 一条贯穿线把圆切成两半：两半都应保持填充
    doc.execute(Command::AddShape(ShapeGeom::line(c(0.0, 500.0), c(1000.0, 500.0)))).unwrap();
    let filled: Vec<usize> = (0..doc.arrangement.faces.len())
        .filter(|&i| doc.fill_color_of_face(i).is_some())
        .collect();
    assert_eq!(filled.len(), 2, "both halves stay filled");
    assert_eq!(doc.fill_color_of_face(doc.face_at(c(500.0, 400.0)).unwrap()), Some(Rgb::new(0x00_80_00)));
    assert_eq!(doc.fill_color_of_face(doc.face_at(c(500.0, 600.0)).unwrap()), Some(Rgb::new(0x00_80_00)));

    // 移动圆：填充跟着圆走
    let circle_id = doc.shapes[0].id;
    doc.execute(Command::MoveShape(circle_id, Vc::new(0.0, -300.0))).unwrap();
    assert_eq!(
        doc.fill_color_of_face(doc.face_at(c(500.0, 100.0)).unwrap()),
        Some(Rgb::new(0x00_80_00)),
        "fill moved with the circle"
    );
    assert_eq!(doc.fill_color_of_face(doc.face_at(c(500.0, 600.0)).unwrap()), None, "old place is empty");
    // 两半合并成了一个面：只留一条填充记录，不重复堆积
    assert_eq!(doc.fills.len(), 1);
}

/// 小圆在大圆下缘露出一小块（大帽沿）。只给这一小块填色，后面用它检查
/// 「小块不复存在时颜色去了哪里」。
fn cap_setup() -> (Document, ShapeId, ShapeId) {
    let mut doc = board();
    doc.execute(Command::AddShape(ShapeGeom::circle(c(512.0, 512.0), 300.0))).unwrap();
    let small = match doc.execute(Command::AddShape(ShapeGeom::circle(c(512.0, 770.0), 60.0))).unwrap() {
        onelogo::model::Outcome::Shape(id) => id,
        other => panic!("unexpected outcome {other:?}"),
    };
    let big = doc.shapes[0].id;
    let cap = doc.face_at(c(512.0, 824.0)).expect("the cap is a face");
    assert!(doc.arrangement.faces[cap].area < 2000.0, "the cap is a small sliver");
    doc.execute(Command::ToggleFill {
        p: c(512.0, 824.0),
        color: Rgb::new(0x2E_86_AB),
    })
    .unwrap();
    assert_eq!(doc.filled_face_count(), 1);
    (doc, big, small)
}

#[test]
fn removing_a_shape_does_not_spread_a_fill_onto_the_region_it_leaves() {
    // 回归：填色靠种子点跟着区域走。删掉小圆后小帽不复存在，种子点落进小圆外面
    // 的整片背景，旧实现会把这一大片背景都填上色。
    let (mut doc, _big, small) = cap_setup();
    doc.execute(Command::RemoveShape(small)).unwrap();
    assert_eq!(doc.filled_face_count(), 0, "the cap is gone and so is its colour");
    assert_eq!(doc.fill_color_of_face(doc.face_at(c(512.0, 824.0)).unwrap()), None);
    assert!(doc.fills.is_empty());
}

#[test]
fn scaling_a_shape_does_not_spread_a_fill_into_the_area_it_merges_with() {
    // 回归（用户实测中漏色的那一步）：被别的图形隔出来的小块，在那个图形缩放之后
    // 并进了旁边原本没有填色的大片区域，颜色不能跟着种子点扩散过去。
    let (mut doc, big, _small) = cap_setup();
    // 大圆缩小一半，整个露在大圆外面：小帽并进了小圆其余的部分
    doc.execute(Command::ScaleShape(big, 0.5)).unwrap();
    assert_eq!(doc.filled_face_count(), 0, "the small disc swallowed the cap unfilled");
    assert_eq!(doc.fill_color_of_face(doc.face_at(c(512.0, 770.0)).unwrap()), None);
}

#[test]
fn shapes_keep_their_fills_through_scale_rotate_and_mirror() {
    let mut doc = board();
    doc.execute(Command::AddShape(ShapeGeom::rect(c(400.0, 400.0), 200.0, 200.0, 0.0))).unwrap();
    doc.execute(Command::ToggleFill {
        p: c(400.0, 400.0),
        color: Rgb::new(0xF2_B1_34),
    })
    .unwrap();
    let square = doc.shapes[0].id;
    let colour = Some(Rgb::new(0xF2_B1_34));

    // 放大：新露出来的部分原来不是这种颜色，按逆变换还原回去比较才认得出来
    doc.execute(Command::ScaleShape(square, 1.5)).unwrap();
    assert_eq!(doc.fill_color_of_face(doc.face_at(c(400.0, 520.0)).unwrap()), colour, "scaled up");
    assert_eq!(doc.filled_face_count(), 1);

    // 旋转 45°：和原来的正方形只有一半的面积重合
    doc.execute(Command::RotateShape(square, 45.0)).unwrap();
    assert_eq!(doc.fill_color_of_face(doc.face_at(c(400.0, 560.0)).unwrap()), colour, "rotated");
    assert_eq!(doc.filled_face_count(), 1);

    // 镜像
    doc.execute(Command::MirrorShapes {
        ids: vec![square],
        horizontal: true,
    })
    .unwrap();
    assert_eq!(doc.fill_color_of_face(doc.face_at(c(624.0, 400.0)).unwrap()), colour, "mirrored");
    assert_eq!(doc.filled_face_count(), 1);
}

#[test]
fn fill_similar_covers_symmetric_twins() {
    let mut doc = board();
    doc.execute(Command::AddPattern(Pattern::OverlappingCircles {
        c: c(500.0, 500.0),
        r: 100.0,
        cols: 3,
        rows: 3,
    }))
    .unwrap();
    // 中心有一个被多个圆覆盖的面：取其中心点
    let target = doc.arrangement.faces.iter().find(|f| f.depth == 2).expect("depth-2 face").sample;
    let out = doc
        .execute(Command::FillSimilar {
            p: target,
            color: Some(Rgb::new(0x1F_6F_EB)),
        })
        .unwrap();
    match out {
        onelogo::model::Outcome::FilledFaces(n) => assert!(n > 1, "filled {n} similar faces"),
        other => panic!("unexpected outcome {other:?}"),
    }
    assert!(doc.filled_face_count() > 1);
}

#[test]
fn fill_similar_recolors_filled_faces() {
    // 回归：旧实现对已填色区域静默跳过（filled:0），模型被迫逐个 set_fill_color
    let mut doc = board();
    doc.execute(Command::AddPattern(Pattern::OverlappingCircles {
        c: c(500.0, 500.0),
        r: 100.0,
        cols: 3,
        rows: 3,
    }))
    .unwrap();
    let target = doc.arrangement.faces.iter().find(|f| f.depth == 2).expect("depth-2 face").sample;
    let face = doc.face_at(target).unwrap();
    // 目标面先填 navy
    doc.execute(Command::ToggleFill { p: target, color: Rgb::new(0x1E_2A_3A) }).unwrap();
    assert_eq!(doc.fill_color_of_face(face), Some(Rgb::new(0x1E_2A_3A)));

    // fill_similar 统一改金色：目标面自身必须被改色
    let out = doc
        .execute(Command::FillSimilar {
            p: target,
            color: Some(Rgb::new(0xF5_A6_23)),
        })
        .unwrap();
    match out {
        onelogo::model::Outcome::FilledFaces(n) => assert!(n >= 1, "changed {n} faces"),
        other => panic!("unexpected outcome {other:?}"),
    }
    assert_eq!(doc.fill_color_of_face(face), Some(Rgb::new(0xF5_A6_23)), "已填色区域应被统一改色");
}

#[test]
fn fill_similar_unfill_with_null() {
    let mut doc = board();
    doc.execute(Command::AddPattern(Pattern::OverlappingCircles {
        c: c(500.0, 500.0),
        r: 100.0,
        cols: 3,
        rows: 3,
    }))
    .unwrap();
    let target = doc.arrangement.faces.iter().find(|f| f.depth == 2).expect("depth-2 face").sample;
    let face = doc.face_at(target).unwrap();
    doc.execute(Command::FillSimilar {
        p: target,
        color: Some(Rgb::new(0x1F_6F_EB)),
    })
    .unwrap();
    assert!(doc.fill_color_of_face(face).is_some());

    // color: None 取消所有相似区域的填充
    let out = doc
        .execute(Command::FillSimilar { p: target, color: None })
        .unwrap();
    match out {
        onelogo::model::Outcome::FilledFaces(n) => assert!(n >= 1, "cleared {n} faces"),
        other => panic!("unexpected outcome {other:?}"),
    }
    assert!(doc.fill_color_of_face(face).is_none(), "目标面应已取消填充");

    // 本来就未填：应为 Noop，不进撤销栈
    let out = doc.execute(Command::FillSimilar { p: target, color: None }).unwrap();
    assert_eq!(out, onelogo::model::Outcome::Noop);
}

#[test]
fn sample_document_is_valid() {
    let mut doc = samples::mandala();
    let total: f64 = doc.arrangement.faces.iter().map(|f| f.area).sum();
    assert!((total - doc.artboard.w * doc.artboard.h).abs() < 1e-3, "total {total}");
    assert!(doc.filled_face_count() > 10);
    assert!(doc.shapes.len() >= 10);
    doc.finalize();
    let json = serde_json::to_string(&doc).ok();
    assert!(json.is_some());
    let mut back: Document = serde_json::from_str(&json.unwrap()).unwrap();
    back.finalize();
    let _ = back.execute(Command::SetShapeVisible(doc.shapes[3].id, false)).unwrap();
    let _ = back.execute(Command::RemoveShape(doc.shapes[0].id)).unwrap();
    let _ = back.execute(Command::SetBackground(Some(Rgb::BLACK)));
    let _ = back.execute(Command::ClearFills).unwrap();
    back.execute(Command::Clear).unwrap();
    assert!(back.shapes.is_empty());
    assert!(back.fills.is_empty());
    roundtrip(&doc);
}

fn roundtrip(doc: &Document) {
    let json = serde_json::to_string(doc).unwrap();
    let mut back: Document = serde_json::from_str(&json).unwrap();
    back.finalize();
    assert_eq!(back.shapes, doc.shapes);
    assert_eq!(back.fills, doc.fills);
    assert_eq!(back.arrangement.faces.len(), doc.arrangement.faces.len());
    assert_eq!(back.filled_face_count(), doc.filled_face_count());
}

#[test]
fn templates_generate_expected_counts() {
    let b = onelogo::geometry::Rect::from_xywh(0.0, 0.0, 1024.0, 1024.0);
    assert_eq!(Pattern::OverlappingCircles { c: c(500.0, 500.0), r: 100.0, cols: 3, rows: 3 }.generate(b).len(), 9);
    assert_eq!(Pattern::Concentric { c: c(512.0, 512.0), r: 300.0, count: 4, ratio: 0.618 }.generate(b).len(), 4);
    assert_eq!(Pattern::SquareGrid { cols: 4, rows: 4 }.generate(b).len(), 6);
    let g = Pattern::GoldenCircles { c: c(512.0, 512.0), r: 300.0, count: 5, start_deg: 0.0 }.generate(b);
    assert_eq!(g.len(), 5);
    // 黄金圆：相邻两圆内切（圆心距 = 半径差），半径比为 1/φ
    for w in g.windows(2) {
        if let (ShapeGeom::Circle { c: c0, r: r0 }, ShapeGeom::Circle { c: c1, r: r1 }) = (&w[0], &w[1]) {
            assert!((c0.dist(*c1) - (r0 - r1)).abs() < 1e-9, "internally tangent");
            assert!((r0 / r1 - onelogo::model::templates::PHI).abs() < 1e-9);
        } else {
            panic!("expected circles");
        }
    }
    assert_eq!(Pattern::RotatedPolygons { c: c(512.0, 512.0), r: 300.0, sides: 6, copies: 3, step_deg: 30.0 }.generate(b).len(), 3);
}

#[test]
fn shape_transforms_keep_center() {
    let mut g = ShapeGeom::rect(c(400.0, 300.0), 200.0, 100.0, 0.0);
    g.rotate_deg(90.0);
    assert_eq!(g.center(), c(400.0, 300.0));
    let bb = g.bbox();
    assert!((bb.width() - 100.0).abs() < 1e-9 && (bb.height() - 200.0).abs() < 1e-9, "rotated bbox");
    g.scale(2.0);
    let bb = g.bbox();
    assert!((bb.width() - 200.0).abs() < 1e-9 && (bb.height() - 400.0).abs() < 1e-9, "scaled bbox");
    g.mirror_x(400.0);
    assert_eq!(g.center(), c(400.0, 300.0));
    assert_eq!(g.kind(), ShapeKind::Rect);
    let mut l = ShapeGeom::line(c(0.0, 0.0), c(100.0, 0.0));
    l.rotate_deg(90.0);
    let (a, b) = match l { ShapeGeom::Line { a, b } => (a, b), _ => panic!() };
    assert!(a.dist(c(50.0, -50.0)) < 1e-9 && b.dist(c(50.0, 50.0)) < 1e-9, "line rotated about its center");
    assert!(ShapeGeom::circle(c(0.0, 0.0), 10.0).contains_p(Default::default(), c(3.0, 4.0)));
    assert!(!ShapeGeom::circle(c(0.0, 0.0), 10.0).contains_p(Default::default(), c(30.0, 4.0)));
}
