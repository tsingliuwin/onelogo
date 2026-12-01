//! 工作区的各个面板：标题栏、工具条、检查器、Agent 对话区。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Selectable, Sizable, TitleBar};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::color::Rgb;
use crate::geometry::Pt;
use crate::model::shapes::ShapeKind;
use crate::model::templates::Pattern;
use crate::model::Command;
use crate::ui::actions::*;
use crate::ui::workspace::{Tool, Workspace};

fn rgba(c: Rgb) -> Rgba {
    let [r, g, b, a] = c.to_rgba();
    Rgba { r, g, b, a }
}

fn kind_icon(kind: ShapeKind) -> Lucide {
    match kind {
        ShapeKind::Circle => Lucide::Circle,
        ShapeKind::Line => Lucide::Minus,
        ShapeKind::Polygon => Lucide::Pentagon,
        ShapeKind::Rect => Lucide::Square,
    }
}

impl Workspace {
    pub fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let title = self
            .file_path
            .as_ref()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| {
                if self.draft_dir.is_some() {
                    "未命名草稿".to_string()
                } else {
                    "未命名".to_string()
                }
            });
        let dark = cx.theme().is_dark();
        TitleBar::new().child(
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("EasyLogo"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(format!("{title}{}", if self.dirty { " •" } else { "" })),
                )
                .child(div().w(px(10.0)))
                .child(
                    Button::new("tb-new")
                        .ghost()
                        .small()
                        .label("新建")
                        .tooltip("新建画板 (Ctrl+N)")
                        .on_click(cx.listener(|this, _, window, cx| this.new_document(window, cx))),
                )
                    .child(
                        Button::new("tb-open")
                            .ghost()
                            .small()
                            .label("打开")
                            .tooltip("打开项目 (Ctrl+O)")
                            .on_click(cx.listener(|this, _, window, cx| this.open_document(window, cx))),
                    ),
            )
            // 标题栏内容区是 justify_between：第二个孩子贴右侧，正好落在
            // 窗口控制按钮（最小化）的前面
            .child(
                h_flex()
                    .items_center()
                    .pr(px(4.0))
                    .child(
                        Button::new("tb-theme")
                            .ghost()
                            .small()
                            .icon(Icon::new(if dark { Lucide::Sun } else { Lucide::Moon }))
                            .tooltip("切换明暗主题 (Ctrl+Shift+M)")
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_theme(window, cx))),
                    ),
            )
    }

    /// Excalidraw 式悬浮工具栏：绝对定位在画布顶部正中。
    /// 分组（竖线分隔）：目录面板开关 | 绘制工具 | 保存/撤销/重做/辅助线。
    pub fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, popover) = (theme.border, theme.popover);
        let tools: [(Tool, Lucide, &str); 6] = [
            (Tool::Select, Lucide::MousePointer2, "选择 / 点区域填色 (V)"),
            (Tool::Circle, Lucide::Circle, "画圆：从圆心拖出半径 (C)"),
            (Tool::Line, Lucide::Minus, "画直线：拖出两端，Shift 吸附 45° (L)"),
            (Tool::Polygon, Lucide::Pentagon, "画正多边形：从中心拖出，Shift 吸附 15° (P)"),
            (Tool::Rect, Lucide::Square, "画矩形：拖出对角，Shift 为正方形 (R)"),
            (Tool::Pan, Lucide::Hand, "平移画布 (H)，也可按住空格或中键拖动"),
        ];
        div()
            .absolute()
            .top(px(12.0))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(4.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(border)
                    .bg(popover.opacity(0.94))
                    .shadow_md()
                    // 按下不传给画布（否则会落在工具栏下方开始填色/拖动）；
                    // 抬起不拦截，否则在画布上开始的拖动无法在工具栏上方结束
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                    // 悬停在工具栏上时不要高亮它下方的区域
                    .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| {
                        if !this.is_dragging() {
                            cx.stop_propagation();
                            if this.hover_face.is_some() || this.hover_shape.is_some() {
                                this.hover_face = None;
                                this.hover_shape = None;
                                this.mouse_doc = None;
                                cx.notify();
                            }
                        }
                    }))
                    // 最左：目录面板开关
                    .child(
                        Button::new("tb-files")
                            .ghost()
                            .icon(Icon::new(Lucide::PanelLeft))
                            .selected(self.show_files)
                            .tooltip("显示 / 隐藏文件面板 (Ctrl+Shift+F)")
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_files(window, cx))),
                    )
                    .child(Separator::vertical().h(px(16.0)).mx(px(2.0)))
                    // 绘制工具
                    .children(tools.into_iter().map(|(tool, icon, tip)| {
                        Button::new(tool.key())
                            .ghost()
                            .icon(Icon::new(icon))
                            .selected(self.tool == tool)
                            .tooltip(tip)
                            .on_click(cx.listener(move |this, _, window, cx| this.set_tool(tool, window, cx)))
                    }))
                    .child(Separator::vertical().h(px(16.0)).mx(px(2.0)))
                    // 文档操作：保存 / 导出 / 撤销 / 重做 / 辅助线
                    .child(
                        Button::new("tb-save")
                            .ghost()
                            .icon(Icon::new(Lucide::Save))
                            .tooltip("保存项目 (Ctrl+S)")
                            .on_click(cx.listener(|this, _, window, cx| this.save_document(window, cx))),
                    )
                    .child(
                        Button::new("tb-export")
                            .ghost()
                            .icon(Icon::new(Lucide::Download))
                            .tooltip("导出：SVG / PNG / 复制 SVG")
                            .dropdown_menu(|menu, _window, _cx| {
                                menu.menu("导出 SVG（精确圆弧）", Box::new(ExportSvg))
                                    .menu("导出 PNG（2048px）", Box::new(ExportPng))
                                    .separator()
                                    .menu("复制 SVG 到剪贴板", Box::new(CopySvg))
                            }),
                    )
                    .child(
                        Button::new("tb-undo")
                            .ghost()
                            .icon(Icon::new(Lucide::Undo2))
                            .tooltip("撤销 (Ctrl+Z)")
                            .disabled(!self.history.can_undo())
                            .on_click(cx.listener(|this, _, window, cx| this.undo(&Undo, window, cx))),
                    )
                    .child(
                        Button::new("tb-redo")
                            .ghost()
                            .icon(Icon::new(Lucide::Redo2))
                            .tooltip("重做 (Ctrl+Shift+Z)")
                            .disabled(!self.history.can_redo())
                            .on_click(cx.listener(|this, _, window, cx| this.redo(&Redo, window, cx))),
                    )
                    .child(
                        Button::new("tb-guides")
                            .ghost()
                            .icon(Icon::new(if self.show_guides { Lucide::Eye } else { Lucide::EyeOff }))
                            .tooltip("显示 / 隐藏构建辅助线 (Ctrl+Shift+G)")
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_guides(&ToggleGuides, window, cx))),
                    ),
            )
    }

    /// 画布右下角的悬浮缩放条：缩小 / 比例（点击回 100%）/ 放大 / 适配画板。
    pub fn render_zoom_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, popover) = (theme.border, theme.popover);
        let ratio = format!("{:.0}%", self.view.scale * 100.0);
        // 点击比例数字：以画布中心为锚缩放回 100%
        let reset = 1.0 / self.view.scale.max(1e-9);
        div()
            .absolute()
            .bottom(px(12.0))
            .right(px(12.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(2.0))
                    .p(px(4.0))
                    .rounded(px(12.0))
                    .border_1()
                    .border_color(border)
                    .bg(popover.opacity(0.94))
                    .shadow_md()
                    // 事件处理与顶部工具栏一致：按下不漏到画布，抬起不拦截
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                    .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, _, cx| {
                        if !this.is_dragging() {
                            cx.stop_propagation();
                            if this.hover_face.is_some() || this.hover_shape.is_some() {
                                this.hover_face = None;
                                this.hover_shape = None;
                                this.mouse_doc = None;
                                cx.notify();
                            }
                        }
                    }))
                    .child(
                        Button::new("zoom-out")
                            .ghost()
                            .icon(Icon::new(Lucide::ZoomOut))
                            .tooltip("缩小 (Ctrl+-)")
                            .on_click(cx.listener(|this, _, _, cx| this.zoom(0.8, cx))),
                    )
                    .child(
                        Button::new("zoom-ratio")
                            .ghost()
                            .small()
                            .min_w(px(48.0))
                            .label(ratio)
                            .tooltip("点击重置为 100%")
                            .on_click(cx.listener(move |this, _, _, cx| this.zoom(reset, cx))),
                    )
                    .child(
                        Button::new("zoom-in")
                            .ghost()
                            .icon(Icon::new(Lucide::ZoomIn))
                            .tooltip("放大 (Ctrl+=)")
                            .on_click(cx.listener(|this, _, _, cx| this.zoom(1.25, cx))),
                    )
                    .child(Separator::vertical().h(px(16.0)).mx(px(2.0)))
                    .child(
                        Button::new("zoom-fit")
                            .ghost()
                            .icon(Icon::new(Lucide::Maximize))
                            .tooltip("适配画板 (Ctrl+0)")
                            .on_click(cx.listener(|this, _, window, cx| this.fit_view(&FitView, window, cx))),
                    ),
            )
    }

    fn heading(&self, text: &str, cx: &App) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(muted)
            .child(text.to_string())
    }

    pub fn render_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let list_hover = cx.theme().list_hover;
        let list_active = cx.theme().list_active;
        let border_color = cx.theme().border;
        let fg = cx.theme().foreground;

        // 调色板
        let swatches = h_flex().flex_wrap().gap_2().children(
            Rgb::palette().iter().map(|&color| {
                let selected = self.color == color;
                let hex = color.to_hex();
                div()
                    .id(ElementId::NamedInteger("swatch".into(), color.0 as u64))
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .bg(rgba(color))
                    .border_1()
                    .border_color(if selected { fg } else { border_color })
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(hex.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.color = color;
                        cx.notify();
                    }))
            }),
        );

        // 模板按钮
        let center = Pt::new(self.doc.artboard.w / 2.0, self.doc.artboard.h / 2.0);
        let patterns: [(&str, Pattern); 8] = [
            ("重叠圆阵 3×3", Pattern::OverlappingCircles { c: center, r: 140.0, cols: 3, rows: 3 }),
            ("重叠圆阵 5×5", Pattern::OverlappingCircles { c: center, r: 90.0, cols: 5, rows: 5 }),
            ("同心圆", Pattern::Concentric { c: center, r: 430.0, count: 6, ratio: 0.75 }),
            ("方格线 4×4", Pattern::SquareGrid { cols: 4, rows: 4 }),
            ("方格线 8×8", Pattern::SquareGrid { cols: 8, rows: 8 }),
            ("黄金圆螺线", Pattern::GoldenCircles { c: center, r: 430.0, count: 7, start_deg: 90.0 }),
            ("六边形 ×3", Pattern::RotatedPolygons { c: center, r: 430.0, sides: 6, copies: 3, step_deg: 20.0 }),
            ("三角形六芒星", Pattern::RotatedPolygons { c: center, r: 430.0, sides: 3, copies: 2, step_deg: 60.0 }),
        ];
        let template_buttons = v_flex().gap_1().children(patterns.into_iter().enumerate().map(|(i, (label, pat))| {
            Button::new(ElementId::NamedInteger("pattern".into(), i as u64))
                .outline()
                .small()
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| this.insert_pattern(pat.clone(), window, cx)))
        }));

        // 图形列表
        let rows: Vec<AnyElement> = self
            .doc
            .shapes
            .iter()
            .rev()
            .map(|shape| {
                let id = shape.id;
                let selected = self.selection.contains(&id);
                let visible = shape.visible;
                h_flex()
                    .id(ElementId::NamedInteger("shape".into(), id.0))
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(list_active))
                    .hover(|s| s.bg(list_hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.selection.contains(&id) {
                            this.select_only(id);
                        } else {
                            this.selection.retain(|x| *x != id);
                        }
                        cx.notify();
                    }))
                    .child(Icon::new(kind_icon(shape.geom.kind())).xsmall())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_ellipsis()
                            .when(!visible, |d| d.opacity(0.45))
                            .child(shape.geom.label()),
                    )
                    .child(
                        Button::new(ElementId::NamedInteger("toggle-vis".into(), id.0))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(if visible { Lucide::Eye } else { Lucide::EyeOff }))
                            .tooltip(if visible { "隐藏" } else { "显示" })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let _ = this.run(Command::SetShapeVisible(id, !visible), window, cx);
                                // 阻止冒泡到行级 on_click（否则还会切换选中）
                                cx.stop_propagation();
                            })),
                    )
                    .child(
                        Button::new(ElementId::NamedInteger("delete".into(), id.0))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(Lucide::Delete))
                            .tooltip("删除")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let _ = this.run(Command::RemoveShape(id), window, cx);
                                cx.stop_propagation();
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        // 选中图形的操作
        let selected = self.selection.clone();
        let selected_section = if selected.is_empty() {
            None
        } else {
            Some(
                v_flex()
                    .gap_2()
                    .child(self.heading(&format!("选中图形（{}）", selected.len()), cx))
                    .children(selected.iter().filter_map(|&id| {
                        let s = self.doc.shape(id)?;
                        Some(
                            div()
                                .text_xs()
                                .child(format!("#{} {}", id.0, s.geom.label())),
                        )
                    }))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_1()
                            .child(
                                Button::new("sel-mirror-h")
                                    .outline()
                                    .xsmall()
                                    .icon(Icon::new(Lucide::FlipHorizontal2))
                                    .label("左右镜像 (Shift+H)")
                                    .on_click(cx.listener(|this, _, window, cx| this.mirror(true, window, cx))),
                            )
                            .child(
                                Button::new("sel-mirror-v")
                                    .outline()
                                    .xsmall()
                                    .icon(Icon::new(Lucide::FlipVertical2))
                                    .label("上下镜像 (Shift+V)")
                                    .on_click(cx.listener(|this, _, window, cx| this.mirror(false, window, cx))),
                            )
                            .child(
                                Button::new("sel-delete")
                                    .outline()
                                    .xsmall()
                                    .icon(Icon::new(Lucide::Delete))
                                    .label("删除 (Del)")
                                    .on_click(cx.listener(|this, _, window, cx| this.delete_selected(&DeleteSelected, window, cx))),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("拖动图形可移动；圆/多边形/矩形内部的填色会随之移动。"),
                    ),
            )
        };

        let show_guides = self.show_guides;
        let faces = self.doc.arrangement.faces.len();
        v_flex()
            .size_full()
            .min_w_0()
            .overflow_y_scrollbar()
            .p_3()
            .gap_3()
            .border_l_1()
            .border_color(border)
            .child(self.heading("当前填色", cx))
            .child(swatches)
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(self.heading("构建辅助线", cx))
                    .child(
                        Switch::new("inspector-guides")
                            .checked(show_guides)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.show_guides = *checked;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{} 个图形，画板被分成 {} 块区域，{} 块已填色", self.doc.shapes.len(), faces, self.doc.filled_face_count())),
            )
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(match (self.mouse_doc, self.hover_face) {
                (Some(p), Some(f)) => format!("光标 ({:.0}, {:.0}) · 区域 #{f}{}", p.x, p.y, if self.doc.fill_color_of_face(f).is_some() { "（已填色）" } else { "" }),
                (Some(p), None) => format!("光标 ({:.0}, {:.0}) · 画板外", p.x, p.y),
                _ => "光标不在画布上".to_string(),
            }))

            .child(self.heading("插入构图模板", cx))
            .child(template_buttons)
            .child(self.heading(&format!("构建图形（{}）", self.doc.shapes.len()), cx))
            .child(v_flex().gap_1().children(rows))
            .children(selected_section)
    }

}

