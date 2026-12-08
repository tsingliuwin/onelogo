//! 工作区的各个面板：标题栏、工具条、检查器、Agent 对话区。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::separator::Separator;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Disableable, Icon, Selectable, Sizable, TitleBar};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::color::Rgb;
use crate::geometry::Pt;
use crate::model::templates::Pattern;
use crate::model::Command;
use crate::ui::actions::*;
use crate::ui::painter::BgPreview;
use crate::ui::update::UpdateState;
use crate::ui::workspace::{Tool, Workspace};

fn rgba(c: Rgb) -> Rgba {
    let [r, g, b, a] = c.to_rgba();
    Rgba { r, g, b, a }
}

/// 属性卡三节共用的色板：当前填色 / 背景色 / 背景预览保持一致（灰在白与黑之间）。
const SWATCHES: [Rgb; 8] = [
    Rgb::WHITE,
    Rgb::new(0xF5_F5_F5),
    Rgb::new(0x00_00_00),
    Rgb::new(0x41_9D_FA),
    Rgb::new(0xF7_55_55),
    Rgb::new(0xFF_BF_00),
    Rgb::new(0xB2_77_4C),
    Rgb::new(0x00_96_88),
];

impl Workspace {
    pub fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = cx.theme().is_dark();
        // 只留应用名：文件操作都在左侧目录面板里（打开点文件行、新建用面板按钮），
        // 快捷键 Ctrl+N / Ctrl+O 仍然有效
        TitleBar::new().child(
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("OneLogo"),
                ),
            )
            // 标题栏内容区是 justify_between：第二个孩子贴右侧，正好落在
            // 窗口控制按钮（最小化）的前面
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .pr(px(4.0))
                    // 标题栏整体是窗口拖动区，Windows 会把落在其中的点击当成拖动窗口的
                    // 按键吞掉；给按钮组加遮挡声明，这一块才按普通点击处理
                    .occlude()
                    .children(self.render_update_button(cx))
                    .child(
                        Button::new("tb-settings")
                            .ghost()
                            .small()
                            .icon(Icon::new(Lucide::Settings))
                            .tooltip("设置")
                            .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
                    )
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

    /// 自动更新的状态图标：后台下载中显示转圈，下载完成后显示可安装的图标；
    /// 没有新版本（或检查、下载失败）时不显示。
    fn render_update_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let button = Button::new("tb-update").ghost().small();
        match &self.update_state {
            UpdateState::Downloading { version } => Some(div().child(
                button
                    .loading(true)
                    .tooltip(format!("正在下载新版本 {version}…")),
            )),
            UpdateState::Ready { version, .. } => Some(
                div()
                    .relative()
                    .child(
                        button
                            .icon(Icon::new(Lucide::CircleArrowUp).text_color(cx.theme().primary))
                            .tooltip(format!("新版本 {version} 已就绪，点击安装"))
                            .on_click(cx.listener(|this, _, window, cx| this.confirm_update(window, cx))),
                    )
                    // 角上的小圆点：浅色主题的主题色接近黑色，只靠图标颜色不足以和旁边的按钮区分开
                    .child(
                        div()
                            .absolute()
                            .top(px(2.0))
                            .right(px(2.0))
                            .size(px(6.0))
                            .rounded_full()
                            .bg(cx.theme().primary),
                    ),
            ),
            UpdateState::Idle | UpdateState::Checking => None,
        }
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
                    // 最左：目录面板开关（简易模式开关在输入框发送按钮旁）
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
                    // 构图模板下拉
                    .child(self.render_templates_menu(cx))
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
        // 比例相对「100%」基准：100% = 画板边界恰好不超出视口；适配档会略低于 100%
        let ratio = format!("{:.0}%", self.view.scale / self.base_scale.max(1e-9) * 100.0);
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
                            .tooltip("点击回到 100%（画板不超出视口）")
                            .on_click(cx.listener(|this, _, _, cx| this.reset_view(cx))),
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
                            .tooltip("适配画板：避开悬浮工具栏/属性面板/对话等 (Ctrl+0)")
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

    /// 工具栏里的「模板」下拉：8 种构图模板一键插入。
    fn render_templates_menu(&self, cx: &mut Context<Self>) -> AnyElement {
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
        let entity = cx.entity();
        Button::new("tb-templates")
            .ghost()
            .icon(Icon::new(Lucide::LayoutTemplate))
            .tooltip("插入构图模板")
            .dropdown_menu(move |menu, _window, _cx| {
                let mut menu = menu;
                for (label, pat) in patterns.iter() {
                    let pat = pat.clone();
                    let entity = entity.clone();
                    menu = menu.item(
                        PopupMenuItem::new(*label).on_click(move |_, window, cx| {
                            entity.update(cx, |ws, cx| ws.insert_pattern(pat.clone(), window, cx));
                        }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    /// 画布左上角的悬浮属性面板（Excalidraw 式）：
    /// 当前工具的属性卡（填色 + 多边形边数）+ 选中图形时的操作卡。
    pub fn render_props_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, popover, fg) = (theme.border, theme.popover, theme.foreground);
        let show_fill = self.tool != Tool::Pan;
        let has_selection = !self.selection.is_empty();
        let sides = self.polygon_sides;
        let sel_count = self.selection.len();
        // 分节细线（每次调用新建一个）
        let divider = || div().h(px(1.0)).bg(border);

        // ---------- 填色 ----------
        // 无填充（斜杠图标）：选中后点击区域清除填充；S 键批量清相似区域
        let none_fill = div()
            .id("swatch-none")
            .size(px(22.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(Rgb::WHITE))
            .text_color(cx.theme().muted_foreground)
            .border_1()
            .border_color(if self.color.is_none() { fg } else { border })
            .child(Icon::new(Lucide::SquareSlash).size(px(14.0)))
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new("无填充：点击区域清除").build(window, cx)
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.color = None;
                cx.notify();
            }));
        let fill_row = h_flex()
            .flex_wrap()
            .gap_1()
            .max_w(px(146.0))
            .child(none_fill)
            .children(SWATCHES.iter().map(|&color| {
                let selected = self.color == Some(color);
                let hex = color.to_hex();
                div()
                    .id(ElementId::NamedInteger("swatch".into(), color.0 as u64))
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .bg(rgba(color))
                    .border_1()
                    .border_color(if selected { fg } else { border })
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(hex.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.color = Some(color);
                        cx.notify();
                    }))
            }));

        // ---------- 背景色（写入文档：logo 在什么底色上设计，随导出） ----------
        // 透明 + 共用色板；选中态跟随文档实际背景
        let bg_none = div()
            .id("bg-set-none")
            .size(px(22.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(Rgb::WHITE))
            .text_color(cx.theme().muted_foreground)
            .border_1()
            .border_color(if self.doc.artboard.background.is_none() { fg } else { border })
            .child(Icon::new(Lucide::SquareSlash).size(px(14.0)))
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new("透明背景（导出无底色）").build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| {
                let _ = this.run(Command::SetBackground(None), window, cx);
                this.bg_preview = BgPreview::Original;
                cx.notify();
            }));
        let bg_set_row = h_flex()
            .flex_wrap()
            .gap_1()
            .max_w(px(146.0))
            .child(bg_none)
            .children(SWATCHES.iter().map(|&c| {
                let selected = self.doc.artboard.background == Some(c);
                let hex = c.to_hex();
                div()
                    .id(ElementId::NamedInteger("bg-set".into(), c.0 as u64))
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .bg(rgba(c))
                    .border_1()
                    .border_color(if selected { fg } else { border })
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(hex.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let _ = this.run(Command::SetBackground(Some(c)), window, cx);
                        // 选背景色就是要看它：预览回到原样（跟随文档）
                        this.bg_preview = BgPreview::Original;
                        cx.notify();
                    }))
            }));

        // ---------- 背景预览（仅画布视图：hover 色卡临时看效果，离开即回原样，不写入文档） ----------
        let preview_transparent = div()
            .id("bg-prev-none")
            .size(px(22.0))
            .rounded(px(5.0))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(Rgb::WHITE))
            .text_color(cx.theme().muted_foreground)
            .border_1()
            .border_color(border)
            .child(Icon::new(Lucide::SquareSlash).size(px(14.0)))
            .tooltip(|window, cx| {
                gpui_kit::component::tooltip::Tooltip::new("悬停预览透明").build(window, cx)
            })
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.bg_preview = if *hovered { BgPreview::Transparent } else { BgPreview::Original };
                cx.notify();
            }));
        let bg_row = h_flex()
            .flex_wrap()
            .gap_1()
            .max_w(px(146.0))
            .child(preview_transparent)
            .children(SWATCHES.iter().map(|&c| {
                let hex = c.to_hex();
                div()
                    .id(ElementId::NamedInteger("bg-swatch".into(), c.0 as u64))
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .bg(rgba(c))
                    .border_1()
                    .border_color(border)
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(hex.clone()).build(window, cx)
                    })
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.bg_preview = if *hovered { BgPreview::Color(c) } else { BgPreview::Original };
                        cx.notify();
                    }))
            }));

        // 单卡片分节：填色 / 选中图形 / 背景预览
        let card = v_flex()
            .id("props")
            .items_start()
            .max_w(px(146.0))
            .gap_2()
            .p(px(8.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(border)
            .bg(popover.opacity(0.94))
            .shadow_md()
            .when(show_fill, |d| {
                d.child(self.heading("当前填色", cx))
                    .child(fill_row)
                    // 多边形工具：边数
                    .when(self.tool == Tool::Polygon, |d| {
                        d.child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .child(self.heading("边数", cx))
                                .child(
                                    Button::new("sides-minus")
                                        .ghost()
                                        .xsmall()
                                        .icon(Icon::new(Lucide::Minus))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.polygon_sides =
                                                this.polygon_sides.saturating_sub(1).max(3);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .min_w(px(12.0))
                                        .text_center()
                                        .text_sm()
                                        .child(format!("{sides}")),
                                )
                                .child(
                                    Button::new("sides-plus")
                                        .ghost()
                                        .xsmall()
                                        .icon(Icon::new(Lucide::Plus))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.polygon_sides = (this.polygon_sides + 1).min(12);
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
            })
            .when(has_selection, |d| {
                d.when(show_fill, |d| d.child(divider()))
                    .child(self.heading(&format!("选中图形（{sel_count}）"), cx))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new("sel-mirror-h")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(Lucide::FlipHorizontal2))
                                    .tooltip("左右镜像 (Shift+H)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mirror(true, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("sel-mirror-v")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(Lucide::FlipVertical2))
                                    .tooltip("上下镜像 (Shift+V)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.mirror(false, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("sel-delete")
                                    .ghost()
                                    .xsmall()
                                    .danger()
                                    .icon(Icon::new(Lucide::Delete))
                                    .tooltip("删除 (Del)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.delete_selected(&DeleteSelected, window, cx)
                                    })),
                            ),
                    )
            })
            .when(show_fill || has_selection, |d| d.child(divider()))
            .child(self.heading("背景色", cx))
            .child(bg_set_row)
            .child(self.heading("背景预览", cx))
            .child(bg_row);

        div()
            .absolute()
            .top(px(12.0))
            .left(px(12.0))
            .flex()
            .flex_col()
            // 点击/拖动不落到画布上
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            // 悬停时不高亮它下方的区域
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
            .child(card)
            .into_any_element()
    }
}

