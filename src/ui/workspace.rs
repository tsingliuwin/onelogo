//! 工作区：应用根视图。持有文档、撤销栈、视图变换与交互状态。

use std::path::{Path, PathBuf};

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    h_resizable, resizable_panel, v_flex, ActiveTheme, ResizableState, Theme, ThemeMode, WindowExt,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::sync::atomic::AtomicBool;
use std::rc::Rc;
use std::sync::Arc;

use crate::agent::config::LlmConfig;
use crate::agent::llm::Message;
use crate::color::Rgb;
use crate::export::project;
use crate::geometry::{Pt, Vc};
use crate::model::{samples, Command, Document, History, Outcome, ShapeGeom, ShapeId};
use crate::ui::actions::*;
use crate::ui::chat::ChatItem;
use crate::ui::files::AppState;
use crate::ui::painter::{paint_canvas, PaintOptions};
use crate::ui::view_transform::CanvasView;
use std::collections::HashSet;

/// 文件面板 / 对话面板的默认宽度；三栏首选宽度的登记也用这两个值（见 `Workspace::new`）。
pub(crate) const FILES_W: Pixels = px(220.0);
pub(crate) const CHAT_W: Pixels = px(320.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Circle,
    Line,
    Polygon,
    Rect,
    Pan,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "选择 / 填色",
            Tool::Circle => "圆",
            Tool::Line => "直线",
            Tool::Polygon => "正多边形",
            Tool::Rect => "矩形",
            Tool::Pan => "平移",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Tool::Select => "V",
            Tool::Circle => "C",
            Tool::Line => "L",
            Tool::Polygon => "P",
            Tool::Rect => "R",
            Tool::Pan => "H",
        }
    }
}

enum Drag {
    Pan {
        last: Point<Pixels>,
    },
    Draw {
        start: Pt,
        cur: Pt,
    },
    MoveShape {
        id: ShapeId,
        origin: ShapeGeom,
        start: Pt,
        recorded: bool,
    },
}

pub struct Workspace {
    pub doc: Document,
    pub history: History,
    pub view: CanvasView,
    pub tool: Tool,
    /// 当前填色；None = 无填充（选中后点击区域清除填充，S 键批量清相似区域）。
    pub color: Option<Rgb>,
    /// 背景预览（仅画布视图）：Original = 原样（跟随文档背景色）；切换文档时重置。
    pub bg_preview: crate::ui::painter::BgPreview,
    pub show_guides: bool,
    pub selection: Vec<ShapeId>,
    pub hover_face: Option<usize>,
    pub hover_shape: Option<ShapeId>,
    pub mouse_doc: Option<Pt>,
    drag: Option<Drag>,
    pub canvas_bounds: Option<Bounds<Pixels>>,
    pub needs_fit: bool,
    /// 「100%」基准：画板边界恰好放进视口（不含悬浮层边距）的缩放。显示比例 = view.scale / base_scale。
    pub base_scale: f64,
    /// 「适配」缩放：再为悬浮层留边距后的缩放（比例上略小于 100%）。
    pub fit_scale: f64,
    /// 上次适配是「100%」（不含边距）还是「适配」（含悬浮层边距）；布局变化时按同一种重算。
    pub fit_plain: bool,
    pub space_held: bool,
    pub polygon_sides: u32,
    pub file_path: Option<PathBuf>,
    pub dirty: bool,
    pub focus_handle: FocusHandle,
    pub canvas_focus: FocusHandle,
    // ----- 文件目录面板 -----
    pub show_files: bool,
    /// 三栏（文件 | 画布 | 对话）面板分组的首选宽度，见 `new` 里的说明。
    pub panels: Entity<ResizableState>,
    /// 并排展示的工作区（根目录 + 各自的树）；列表本体在 app_state.workspaces。
    pub trees: Vec<crate::ui::files::WsTree>,
    /// 展开的文件夹（路径集合）；没在集合里的文件夹默认折叠。
    pub expanded: HashSet<PathBuf>,
    pub files_scroll: ScrollHandle,
    pub app_state: AppState,
    /// 当前画布是草稿（尚未落盘）时，它所属的文件夹。
    /// 用户发出第一句对话时才落成文件；切换走即消失。
    pub draft_dir: Option<PathBuf>,
    /// 从草稿落成的文件由应用代管：agent 每改完一回就自动写回。
    pub auto_save: bool,
    // ----- 设置弹窗 -----
    pub settings_page: crate::ui::settings_dialog::SettingsPage,
    pub settings_form: Option<crate::ui::settings_dialog::SettingsForm>,
    // ----- 行内重命名（文件 / 分组） -----
    /// 正在重命名的路径。
    pub renaming: Option<PathBuf>,
    pub rename_input: Option<Entity<InputState>>,
    pub rename_sub: Option<Subscription>,
    // ----- 文件面板 -----
    /// 工作区行的右键菜单正打开着：期间这一行不挂路径提示（见 `render_ws_root`）。
    pub ws_menu_open: bool,
    // ----- Agent 对话 -----
    pub cfg: LlmConfig,
    pub cfg_path: Option<PathBuf>,
    /// 对话面板简易模式（画布底部胶囊输入）。
    pub chat_simple: bool,
    pub chat: Vec<ChatItem>,
    /// 发给模型的历史消息（由回合 Done 事件返回，不含系统提示词）。
    pub chat_messages: Vec<Message>,
    /// 早期对话压缩出的摘要（随会话文件保存/恢复）。
    pub chat_summary: Option<String>,
    /// 进行中的对话回合（含后台运行），按 run_id 路由事件。
    pub runs: std::collections::HashMap<u64, crate::ui::chat::ChatRun>,
    pub next_run_id: u64,
    /// 文件行的对话状态点（绿=完成待查看/保存，红=出错），打开或保存后清除。
    pub chat_status: std::collections::HashMap<PathBuf, crate::ui::files::ChatStatus>,
    /// 上下文压缩进行中（当前文件）：显示「正在压缩」，完成后由分隔线收尾。
    pub compressing: bool,
    pub chat_input: Entity<TextareaState>,
    pub chat_scroll: ScrollHandle,

    pub agent_busy: bool,
    pub agent_cancel: Option<Arc<AtomicBool>>,
    /// Agent 回合开始前的文档，用于判断是否留下撤销记录。
    pub agent_before: Option<Document>,
    pub _subs: Vec<Subscription>,
    // ----- 自动更新 -----
    /// 更新状态（检查 / 下载 / 待安装），见 `ui::update`。
    pub update_state: crate::ui::update::UpdateState,
}

impl Focusable for Workspace {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (cfg, cfg_path) = LlmConfig::load();
        let app_state = AppState::load();
        // 工作区根默认全部展开
        let expanded: HashSet<PathBuf> = app_state.workspaces.iter().cloned().collect();
        let trees = app_state
            .workspaces
            .iter()
            .map(|root| crate::ui::files::WsTree {
                root: root.clone(),
                items: crate::ui::files::to_tree(crate::model::files::list_tree(
                    root,
                    crate::model::files::THUMB_SIZE,
                )),
            })
            .collect();
        let chat_input = cx.new(|cx| {
            // 多行输入：回车发送（submit_on_enter），Shift+回车换行
            TextareaState::new(window, cx)
                .placeholder("描述你想要的 logo…")
                .submit_on_enter(true)
        });
        let sub = cx.subscribe_in(&chat_input, window, |this, _state, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = ev {
                this.chat_send(window, cx);
            }
        });
        // 三栏的首选宽度在首次测量前登记好。
        // gpui-kit 0.13 的面板分组在恢复被隐藏的面板时，会让可见面板回到各自的首选宽度，
        // 首选总和超出容器再等比压缩并写回首选值。某个面板一开始就隐藏时（上次退出时是
        // 对话简易模式、或关着文件面板），中间画布首次测量到的是顶替隐藏面板后的拉伸宽度，
        // 会被记成首选值——切回来时三栏都被压窄，恢复的面板只剩最小宽度。
        let canvas_w = (window.viewport_size().width - FILES_W - CHAT_W).max(px(1.0));
        let panels = cx.new(|cx| {
            let mut state = ResizableState::default();
            state.insert_panel(Some(FILES_W), None, cx);
            state.insert_panel(Some(canvas_w), None, cx);
            state.insert_panel(Some(CHAT_W), None, cx);
            state
        });
        let mut ws = Self {
            cfg,
            cfg_path,
            chat_simple: app_state.chat_simple,
            panels,
            chat: Vec::new(),
            chat_messages: Vec::new(),
            chat_summary: None,
            runs: std::collections::HashMap::new(),
            next_run_id: 0,
            chat_status: std::collections::HashMap::new(),
            compressing: false,
            chat_input,
            chat_scroll: ScrollHandle::new(),

            agent_busy: false,
            agent_cancel: None,
            agent_before: None,
            _subs: vec![sub],
            doc: samples::mandala(),
            history: History::new(200),
            view: CanvasView::new(),
            tool: Tool::Select,
            // 默认填色：无填充（透明）——logo 设计以留白为常态，先看再填
            color: None,
            bg_preview: crate::ui::painter::BgPreview::Original,
            show_guides: true,
            selection: Vec::new(),
            hover_face: None,
            hover_shape: None,
            mouse_doc: None,
            drag: None,
            canvas_bounds: None,
            needs_fit: true,
            base_scale: 1.0,
            fit_scale: 1.0,
            fit_plain: false,
            space_held: false,
            polygon_sides: 6,
            file_path: None,
            dirty: false,
            focus_handle: cx.focus_handle(),
            canvas_focus: cx.focus_handle(),
            show_files: app_state.show_files,
            trees,
            expanded,
            files_scroll: ScrollHandle::new(),
            app_state,
            draft_dir: None,
            auto_save: false,
            renaming: None,
            rename_input: None,
            rename_sub: None,
            ws_menu_open: false,
            settings_page: crate::ui::settings_dialog::SettingsPage::Model,
            settings_form: None,
            update_state: Default::default(),
        };
        // 启动时按设置应用外观；「跟随系统」时监听系统外观变化
        ws.apply_theme(window, cx);
        let entity = cx.entity();
        let appearance_sub = window.observe_window_appearance(move |window, cx| {
            entity.update(cx, |ws, cx| ws.apply_theme(window, cx));
        });
        ws._subs.push(appearance_sub);
        // 启动恢复：默认打开上次的 logo（文档、会话历史、选中行一并恢复）
        if let Some(path) = ws.app_state.last_opened.clone().filter(|p| p.exists()) {
            ws.open_path(&path, window, cx);
            // 打开前只是占位样例，不作为可撤销状态
            ws.history = History::new(200);
        }
        // 启动后检查更新，运行期间定时再查
        ws.start_update_checks(cx);
        // 快捷键要等窗口里有元素获得焦点才会分发：启动时先让画布获得焦点，
        // 这样一打开就能用 Ctrl+N、工具快捷键，不必先点一下画布
        ws.canvas_focus.focus(window, cx);
        ws
    }

    // ---------- 通用 ----------

    /// 执行命令并自动记录撤销；无变化的命令不进栈。
    pub fn run(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) -> Result<Outcome, String> {
        if self.agent_busy {
            window.push_notification(
                Notification::error("Agent 正在设计，请等待完成或先停止"),
                cx,
            );
            return Err("Agent 正在运行".into());
        }
        let before = self.doc.clone();
        let result = self.doc.execute(cmd);
        match &result {
            Ok(o) if o.changed() => {
                self.history.record(before);
                self.dirty = true;
                // 画布变了（填色/背景色等），文件面板缩略图实时跟上
                self.refresh_current_thumb();
            }
            Ok(_) => {}
            Err(e) => window.push_notification(Notification::error(e.clone()), cx),
        }
        self.sync_selection();
        cx.notify();
        result
    }

    pub(crate) fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub(crate) fn sync_selection(&mut self) {
        self.selection.retain(|id| self.doc.shape(*id).is_some());
        self.hover_shape = self.hover_shape.filter(|id| self.doc.shape(*id).is_some());
        self.hover_face = self
            .hover_face
            .filter(|&i| i < self.doc.arrangement.faces.len());
    }

    pub(crate) fn select_only(&mut self, id: ShapeId) {
        self.selection.clear();
        self.selection.push(id);
    }

    fn doc_pos(&self, position: Point<Pixels>) -> Option<Pt> {
        let b = self.canvas_bounds?;
        Some(self.view.to_doc(f32::from(position.x - b.origin.x), f32::from(position.y - b.origin.y)))
    }

    /// 光标附近（按屏幕像素容差）最上层的可见图形。
    fn shape_at(&self, p: Pt) -> Option<ShapeId> {
        let tol = self.view.tolerance(6.0);
        let b = self.doc.bounds();
        self.doc
            .shapes
            .iter()
            .rev()
            .filter(|s| s.visible)
            .find(|s| s.geom.dist_to(b, p) <= tol)
            .map(|s| s.id)
    }

    pub(crate) fn set_tool(&mut self, tool: Tool, _window: &mut Window, cx: &mut Context<Self>) {
        self.tool = tool;
        self.drag = None;
        self.hover_face = None;
        self.hover_shape = None;
        cx.notify();
    }

    pub(crate) fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 标题栏按钮在浅色 / 深色之间切换，并把设置改成对应的具体模式
        let setting = if cx.theme().is_dark() {
            crate::settings::ThemeSetting::Light
        } else {
            crate::settings::ThemeSetting::Dark
        };
        self.set_theme_setting(setting, window, cx);
    }

    /// 用户在设置里选择外观：保存并立即应用。
    pub fn set_theme_setting(
        &mut self,
        setting: crate::settings::ThemeSetting,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut settings = crate::settings::Settings::load();
        settings.theme = setting;
        settings.save();
        self.apply_theme(window, cx);
    }

    /// 按当前设置（含系统外观）应用主题。
    pub fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let setting = crate::settings::Settings::load().theme;
        let dark = match setting {
            crate::settings::ThemeSetting::Light => false,
            crate::settings::ThemeSetting::Dark => true,
            crate::settings::ThemeSetting::System => {
                matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)
            }
        };
        let mode = if dark { ThemeMode::Dark } else { ThemeMode::Light };
        if cx.theme().is_dark() != dark {
            Theme::change(mode, Some(window), cx);
        }
        cx.notify();
    }

    pub(crate) fn default_dir(&self) -> PathBuf {
        self.file_path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| self.draft_dir.clone())
            .or_else(dirs::document_dir)
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn svg_text(&self) -> String {
        crate::export::document_svg(&self.doc)
    }

    // ---------- 画布事件 ----------

    fn on_canvas_prepaint(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        // 布局变化（侧边栏开关、拖宽、窗口缩放）时画布尺寸变了：
        // 适配态重新适配；用户手动缩放/平移过则把画板拉回可视区
        let layout_changed = self.canvas_bounds != Some(bounds);
        self.canvas_bounds = Some(bounds);
        // 两档基准随视口尺寸与悬浮层状态刷新：
        // 100% 基准（画板恰好放进视口）与适配基准（再留悬浮层边距）
        self.base_scale = crate::ui::view_transform::fit_scale(
            self.doc.bounds(),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        )
        .unwrap_or(1.0);
        self.fit_scale = self.compute_fit_scale(bounds);
        if self.needs_fit {
            self.needs_fit = false;
            self.apply_fit(bounds, self.fit_plain);
            cx.notify();
        } else if layout_changed {
            if self.view.fitted {
                // 按上次同一种适配档位重算（100% 或 适配）
                self.apply_fit(bounds, self.fit_plain);
            } else {
                let (l, t, _, _) = self.fit_margins(bounds);
                self.view.clamp_to(
                    self.doc.bounds(),
                    f32::from(bounds.size.width),
                    f32::from(bounds.size.height),
                    l,
                    t,
                );
            }
            cx.notify();
        }
    }

    /// 适配时为各悬浮层留出的边距。左右对称，画板保持水平居中：
    /// 上避工具栏、下避对话胶囊/缩放条；属性面板在左上角，通常只占左上一角，
    /// 居中的画板（宽度由高度限制时）左侧余量足够就不会碰到它——
    /// 只有余量不足时才左右同时让位，依然居中。
    fn fit_margins(&self, bounds: Bounds<Pixels>) -> (f32, f32, f32, f32) {
        let (vw, vh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let top = 96.0;
        let bottom = if self.chat_simple { 96.0 } else { 64.0 };
        const SIDE: f32 = 40.0;
        // 属性卡常显（至少有背景色/背景预览节）
        const PROPS_RIGHT: f32 = 190.0; // 面板左边 12 + 宽 146 + 缝 32
        let doc = self.doc.bounds();
        if let Some(s) =
            crate::ui::view_transform::fit_scale(doc, vw - 2.0 * SIDE, vh - top - bottom)
        {
            let board_w = (s * doc.width()) as f32;
            if (vw - board_w) / 2.0 >= PROPS_RIGHT {
                return (SIDE, top, SIDE, bottom);
            }
        }
        (PROPS_RIGHT, top, PROPS_RIGHT, bottom)
    }

    fn compute_fit_scale(&self, bounds: Bounds<Pixels>) -> f64 {
        let (l, t, r, b) = self.fit_margins(bounds);
        crate::ui::view_transform::fit_scale(
            self.doc.bounds(),
            f32::from(bounds.size.width) - l - r,
            f32::from(bounds.size.height) - t - b,
        )
        .unwrap_or(1.0)
    }

    /// `plain = true`：100% 档——画板恰好放进视口，边界不超出窗口（可以延伸到悬浮层下面）；
    /// `plain = false`：适配档——为悬浮层留边距，画板完全不被遮挡。
    fn apply_fit(&mut self, bounds: Bounds<Pixels>, plain: bool) {
        let (l, t, r, b) = if plain {
            (0.0, 0.0, 0.0, 0.0)
        } else {
            self.fit_margins(bounds)
        };
        self.view.fit_with_margins(
            self.doc.bounds(),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
            l,
            t,
            r,
            b,
        );
        self.fit_plain = plain;
    }

    /// 比例数字点击：回到「100%」——画板边界恰好不超出视口。
    pub(crate) fn reset_view(&mut self, cx: &mut Context<Self>) {
        if let Some(b) = self.canvas_bounds {
            self.apply_fit(b, true);
        }
        cx.notify();
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.canvas_focus.focus(window, cx);
        let Some(p) = self.doc_pos(ev.position) else {
            return;
        };
        match ev.button {
            MouseButton::Middle => {
                self.drag = Some(Drag::Pan { last: ev.position });
            }
            MouseButton::Right => {
                // 画板外右键不做事（避免「不在画板内」报错提示）
                if self.doc.bounds().contains(p) {
                    let _ = self.run(Command::Unfill { p }, window, cx);
                }
            }
            // 空格 / 平移工具 / 画板外按下：拖动即平移。
            // 画板外是背景，直接拖动比弹「不在画板内」提示自然得多。
            MouseButton::Left
                if self.space_held || self.tool == Tool::Pan || !self.doc.bounds().contains(p) =>
            {
                if self.tool == Tool::Select && !self.space_held {
                    self.selection.clear();
                }
                self.drag = Some(Drag::Pan { last: ev.position });
            }
            MouseButton::Left => match self.tool {
                Tool::Select => {
                    if let Some(id) = self.shape_at(p) {
                        if !self.selection.contains(&id) {
                            if ev.modifiers.shift {
                                self.selection.push(id);
                            } else {
                                self.select_only(id);
                            }
                        }
                        let origin = self.doc.shape(id).map(|s| s.geom);
                        self.drag = Some(Drag::MoveShape {
                            id,
                            origin: origin.unwrap_or(ShapeGeom::circle(p, 1.0)),
                            start: p,
                            recorded: false,
                        });
                    } else {
                        self.selection.clear();
                        // 选色点击 = 上色/改色；无填充点击 = 清除（右键也始终是清除）
                        match self.color {
                            Some(color) => {
                                let _ = self.run(Command::SetFillColor { p, color }, window, cx);
                            }
                            None => {
                                let _ = self.run(Command::Unfill { p }, window, cx);
                            }
                        }
                    }
                }
                Tool::Circle | Tool::Line | Tool::Polygon | Tool::Rect => {
                    self.drag = Some(Drag::Draw { start: p, cur: p });
                }
                Tool::Pan => {}
            },
            _ => {}
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.apply_drag_cursor();
        let p = self.doc_pos(ev.position);
        self.mouse_doc = p;
        let Some(p) = p else { return };
        match &mut self.drag {
            Some(Drag::Pan { last }) => {
                self.view.pan(f32::from(ev.position.x - last.x), f32::from(ev.position.y - last.y));
                *last = ev.position;
            }
            Some(Drag::Draw { cur, .. }) => {
                *cur = p;
            }
            Some(Drag::MoveShape {
                id,
                origin,
                start,
                recorded,
            }) => {
                let id = *id;
                if !*recorded && p.dist(*start) * self.view.scale > 2.0 {
                    self.history.record(self.doc.clone());
                    self.dirty = true;
                    *recorded = true;
                }
                if *recorded {
                    if let Some(cur) = self.doc.shape(id).map(|s| s.geom.center()) {
                        let target = origin.center() + (p - *start);
                        let d = target - cur;
                        let _ = self.doc.execute(Command::MoveShape(id, Vc::new(d.x, d.y)));
                    }
                }
            }
            None => {
                let shape = if self.tool == Tool::Select { self.shape_at(p) } else { None };
                let face = if shape.is_none() && self.tool == Tool::Select {
                    self.doc.face_at(p)
                } else {
                    None
                };
                if shape != self.hover_shape || face != self.hover_face {
                    self.hover_shape = shape;
                    self.hover_face = face;
                }
            }
        }
        self.apply_drag_cursor();
        cx.notify();
    }

    fn on_mouse_up(&mut self, ev: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.doc_pos(ev.position);
        match self.drag.take() {
            Some(Drag::Draw { start, cur }) => {
                let cur = p.unwrap_or(cur);
                if let Some(g) = rubber_geom(self.tool, start, cur, self.polygon_sides, ev.modifiers.shift) {
                    let _ = self.run(Command::AddShape(g), window, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn on_hover(&mut self, hovered: &bool, _window: &mut Window, cx: &mut Context<Self>) {
        if !*hovered && self.drag.is_none() {
            self.hover_face = None;
            self.hover_shape = None;
            self.mouse_doc = None;
            cx.notify();
        }
    }

    fn on_scroll(&mut self, ev: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.canvas_bounds else {
            return;
        };
        let (mx, my) = (ev.position.x - b.origin.x, ev.position.y - b.origin.y);
        match ev.delta {
            // 滚轮向上（dy.y > 0）放大，向下缩小
            ScrollDelta::Lines(dy) => {
                let factor = 1.15f64.powf(dy.y as f64);
                self.view.zoom_at(factor, f32::from(mx), f32::from(my));
                self.clamp_view();
            }
            ScrollDelta::Pixels(d) => self.view.pan(f32::from(d.x), f32::from(d.y)),
        }
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "space" {
            self.space_held = true;
            cx.notify();
        }
    }

    fn on_key_up(&mut self, ev: &KeyUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "space" {
            self.space_held = false;
            cx.notify();
        }
    }

    // ---------- 动作 ----------

    pub(crate) fn undo(&mut self, _: &Undo, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prev) = self.history.undo(self.doc.clone()) {
            self.doc = prev;
            self.dirty = true;
            self.hover_face = None;
            self.sync_selection();
            self.refresh_current_thumb();
            cx.notify();
        }
    }

    pub(crate) fn redo(&mut self, _: &Redo, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(next) = self.history.redo(self.doc.clone()) {
            self.doc = next;
            self.dirty = true;
            self.hover_face = None;
            self.sync_selection();
            self.refresh_current_thumb();
            cx.notify();
        }
    }

    fn escape(&mut self, _: &Escape, _window: &mut Window, cx: &mut Context<Self>) {
        self.drag = None;
        self.selection.clear();
        cx.notify();
    }

    pub(crate) fn delete_selected(&mut self, _: &DeleteSelected, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selection.clone();
        if ids.is_empty() {
            return;
        }
        for id in ids {
            let _ = self.run(Command::RemoveShape(id), window, cx);
        }
    }

    pub(crate) fn fit_view(&mut self, _: &FitView, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(b) = self.canvas_bounds {
            // 适配档：为悬浮层留边距，完全不被遮挡
            self.apply_fit(b, false);
        }
        cx.notify();
    }

    pub(crate) fn zoom(&mut self, factor: f64, cx: &mut Context<Self>) {
        if let Some(b) = self.canvas_bounds {
            self.view.zoom_at(factor, f32::from(b.size.width) / 2.0, f32::from(b.size.height) / 2.0);
        }
        // 缩放后画板可能放不下视口（如 100%）：对齐边距保证顶部可见，溢出可平移
        self.clamp_view();
        cx.notify();
    }

    /// 把画板拉回可视区（放不下时顶/左对齐，跑出时居中）。
    /// 缩放后把画板拉回可视区（放不下时顶/左对齐，跑出时居中）。
    /// 用小边距而非 fit_margins：夹取的目的是「不丢画板」，
    /// 大边距会在缩放时把画板推离锚点，破坏以鼠标为中心的缩放体验。
    fn clamp_view(&mut self) {
        if let Some(b) = self.canvas_bounds {
            self.view.clamp_to(
                self.doc.bounds(),
                f32::from(b.size.width),
                f32::from(b.size.height),
                20.0,
                20.0,
            );
        }
    }

    pub(crate) fn toggle_guides(&mut self, _: &ToggleGuides, _window: &mut Window, cx: &mut Context<Self>) {
        self.show_guides = !self.show_guides;
        cx.notify();
    }

    pub(crate) fn mirror(&mut self, horizontal: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selection.clone();
        if ids.is_empty() {
            return;
        }
        let _ = self.run(Command::MirrorShapes { ids, horizontal }, window, cx);
    }

    fn fill_similar(&mut self, _: &FillSimilar, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.mouse_doc else {
            return;
        };
        let _ = self.run(Command::FillSimilar { p, color: self.color }, window, cx);
    }

    pub fn insert_pattern(&mut self, pat: crate::model::templates::Pattern, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.run(Command::AddPattern(pat), window, cx);
    }

    // ---------- 文件 ----------

    pub(crate) fn new_document(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        // 草稿切换走即消失：不把草稿记进撤销栈
        if self.draft_dir.is_none() {
            self.history.record(self.doc.clone());
        }
        // 当前文件的对话还在跑：转入后台继续；空白画布配一段新的对话
        self.stash_active_run();
        self.chat.clear();
        self.chat_messages.clear();
        self.chat_summary = None;
        self.doc = Document::new(Default::default());
        self.bg_preview = crate::ui::painter::BgPreview::Original;
        self.selection.clear();
        self.hover_face = None;
        self.file_path = None;
        self.dirty = false;
        self.draft_dir = None;
        self.auto_save = false;
        self.needs_fit = true;
        cx.notify();
    }

    pub(crate) fn open_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("打开 OneLogo 项目".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, move |ws, window, cx| ws.open_path(&path, window, cx));
        })
        .detach();
    }

    pub(crate) fn save_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.file_path.clone() {
            self.write_project(&path, window, cx);
            return;
        }
        let dir = self.default_dir();
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("logo{}", project::PROJECT_EXT)));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let _ = this.update_in(cx, |ws, window, cx| ws.write_project(&path, window, cx));
        })
        .detach();
    }

    pub(crate) fn write_project(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let mut path = path.to_path_buf();
        if path.extension().map(|e| e != "json").unwrap_or(true) {
            path.set_extension("onelogo.json");
        }
        match project::save(&self.doc, &path) {
            Ok(()) => {
                self.file_path = Some(path.clone());
                self.remember_current_file(&path);
                self.dirty = false;
                self.chat_status.remove(&path);
                self.draft_dir = None; // 落盘后就是真实文件，不再是草稿
                // 文件在某个工作区里：展开祖先并刷新；不在任何工作区：把所在文件夹加为新工作区
                match path.parent() {
                    Some(dir) if self.in_workspace(dir) => {
                        self.expand_to(&path);
                        self.reload_folders();
                    }
                    Some(dir) => self.add_workspace(dir.to_path_buf()),
                    None => self.reload_folders(),
                }
                // 保存（含 Agent 每回合自动保存）是高频操作，成功不弹提示，失败才提示
            }
            Err(e) => window.push_notification(Notification::error(e), cx),
        }
        cx.notify();
    }

    fn export_svg(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.default_dir();
        let rx = cx.prompt_for_new_path(&dir, Some("logo.svg"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut path))) = rx.await else {
                return;
            };
            if path.extension().is_none() {
                path.set_extension("svg");
            }
            let _ = this.update_in(cx, |ws, window, cx| {
                match std::fs::write(&path, ws.svg_text()) {
                    Ok(()) => window.push_notification(
                        Notification::success(format!("已导出 {}", path.display())),
                        cx,
                    ),
                    Err(e) => window.push_notification(Notification::error(e.to_string()), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_png(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.default_dir();
        let rx = cx.prompt_for_new_path(&dir, Some("logo.png"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut path))) = rx.await else {
                return;
            };
            if path.extension().is_none() {
                path.set_extension("png");
            }
            let _ = this.update_in(cx, |ws, window, cx| {
                match crate::export::document_png(&ws.doc, 2048)
                    .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()))
                {
                    Ok(()) => window.push_notification(
                        Notification::success(format!("已导出 {}", path.display())),
                        cx,
                    ),
                    Err(e) => window.push_notification(Notification::error(e), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_svg(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.svg_text()));
        window.push_notification(Notification::success("SVG 已复制到剪贴板"), cx);
    }
}

/// 橡皮筋拖拽出的图形；太小的拖动视为误触返回 None。
fn rubber_geom(tool: Tool, start: Pt, cur: Pt, sides: u32, shift: bool) -> Option<ShapeGeom> {
    let d = cur - start;
    let len = d.len();
    match tool {
        Tool::Circle => (len >= 1.0).then(|| ShapeGeom::circle(start, len)),
        Tool::Polygon => {
            if len < 1.0 {
                return None;
            }
            let mut deg = d.y.atan2(d.x).to_degrees();
            if shift {
                deg = (deg / 15.0).round() * 15.0;
            }
            Some(ShapeGeom::polygon(start, len, sides, deg))
        }
        Tool::Rect => {
            let (mut w, mut h) = (d.x.abs(), d.y.abs());
            if shift {
                w = w.max(h);
                h = w;
            }
            (w >= 1.0 && h >= 1.0).then(|| {
                ShapeGeom::rect(start + Vc::new(d.x.signum() * w / 2.0, d.y.signum() * h / 2.0), w, h, 0.0)
            })
        }
        Tool::Line => {
            if len < 1.0 {
                return None;
            }
            let mut end = cur;
            if shift {
                let mut deg = d.y.atan2(d.x).to_degrees();
                deg = (deg / 45.0).round() * 45.0;
                let r = deg.to_radians();
                end = start + Vc::new(r.cos() * len, r.sin() * len);
            }
            Some(ShapeGeom::line(start, end))
        }
        _ => None,
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let canvas = self.render_canvas(cx);

        v_flex()
            .size_full()
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            // 行内重命名时 Esc 取消：输入框自己会吞掉 Esc 的 action，所以在捕获阶段先处理
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _window, cx| {
                if ev.keystroke.key == "escape" && this.renaming.is_some() {
                    this.cancel_rename(cx);
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(|this, _: &NewDocument, window, cx| this.new_document(window, cx)))
            .on_action(cx.listener(|this, _: &OpenDocument, window, cx| this.open_document(window, cx)))
            .on_action(cx.listener(|this, _: &SaveDocument, window, cx| this.save_document(window, cx)))
            .on_action(cx.listener(|this, _: &ExportSvg, window, cx| this.export_svg(window, cx)))
            .on_action(cx.listener(|this, _: &ExportPng, window, cx| this.export_png(window, cx)))
            .on_action(cx.listener(|this, _: &CopySvg, window, cx| this.copy_svg(window, cx)))
            .on_action(cx.listener(Self::toggle_guides))
            .on_action(cx.listener(Self::fit_view))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom(1.25, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom(0.8, cx)))
            .on_action(cx.listener(|this, _: &ToggleTheme, window, cx| this.toggle_theme(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleFiles, window, cx| this.toggle_files(window, cx)))
            .child(self.render_title_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        // 一行三栏：文件面板 | 画布 | Agent 对话（右侧）
                        // 分隔条不画线：命中区、光标、拖动都在，只去掉 1px 发丝线
                        h_resizable("row")
                            .with_state(&self.panels)
                            .with_handle_appearance(Rc::new(
                                |_handle, _window, _cx| Some(div().into_any_element()),
                            ))
                            .child(
                                resizable_panel()
                                    .size(FILES_W)
                                    // 左侧目录面板的宽度上下限
                                    .size_range(px(160.0)..px(360.0))
                                    .flex_none()
                                    // 条件增删子面板会让分组内部的面板槽位错位，
                                    // 布局炸开；用面板自带的 visible 开关，槽位保持不变
                                    .visible(self.show_files)
                                    .child(self.render_files(cx)),
                            )
                            .child(canvas.into_any_element())
                            .child(
                                resizable_panel()
                                    .size(CHAT_W)
                                    // 右侧对话面板的宽度上下限
                                    .size_range(px(240.0)..px(440.0))
                                    .flex_none()
                                    // 简易模式：右侧整栏收起，对话改为画布底部的胶囊输入
                                    .visible(!self.chat_simple)
                                    .child(self.render_chat(window, cx)),
                            ),
                    ),
            )
    }
}

impl Workspace {
    pub fn render_canvas(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let entity = cx.entity();
        let theme = cx.theme();
        let dark = theme.is_dark();
        let opts = PaintOptions {
            hover_face: self.hover_face,
            selected: self.selection.clone(),
            show_guides: self.show_guides,
            bg_preview: self.bg_preview,
            rubber: match &self.drag {
                Some(Drag::Draw { start, cur }) => {
                    rubber_geom(self.tool, *start, *cur, self.polygon_sides, false)
                }
                _ => None,
            },
            canvas_bg: theme.sidebar,
            // 悬停预览：选色显示该色；无填充 = 擦除预览（悬停面不画填充露出底）
            hover_fill: self.color.map(|c| {
                let [r, g, b, a] = c.to_rgba();
                Rgba { r, g, b, a }
            }),
            guide: if dark {
                Rgba { r: 0.49, g: 0.70, b: 1.0, a: 0.85 }
            } else {
                Rgba { r: 0.12, g: 0.44, b: 0.92, a: 0.85 }
            },
            guide_selected: Rgba { r: 0.96, g: 0.62, b: 0.04, a: 1.0 },
            accent: Rgba { r: 0.96, g: 0.62, b: 0.04, a: 1.0 },
            border: theme.border,
        };
        // 画板外是背景：悬停手型（可拖动）；拖动平移/移动用 Win32 四向移动光标（见 apply_drag_cursor，
        // GPUI 的 Windows 后端未实现手型、拖动中系统也不重设光标）；绘制拖动保持十字线
        let off_board = self.mouse_doc.is_some_and(|p| !self.doc.bounds().contains(p));
        let cursor = match (&self.drag, self.tool, self.hover_shape, off_board) {
            (Some(Drag::Draw { .. }), _, _, _) => CursorStyle::Crosshair,
            (Some(_), _, _, _) => CursorStyle::ClosedHand,
            (None, Tool::Pan, _, _) | (None, _, _, true) => CursorStyle::PointingHand,
            (None, Tool::Select, Some(_), _) => CursorStyle::PointingHand,
            (None, Tool::Select, None, _) => CursorStyle::Arrow,
            _ => CursorStyle::Crosshair,
        };
        let prepaint_entity = entity.clone();
        let paint_entity = entity;
        let canvas_focus = self.canvas_focus.clone();

        div()
            .id("canvas")
            .key_context("Canvas")
            .track_focus(&canvas_focus)
            .occlude()
            .relative()
            .size_full()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_hover(cx.listener(Self::on_hover))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_action(cx.listener(|this, _: &SelectTool, window, cx| this.set_tool(Tool::Select, window, cx)))
            .on_action(cx.listener(|this, _: &CircleTool, window, cx| this.set_tool(Tool::Circle, window, cx)))
            .on_action(cx.listener(|this, _: &LineTool, window, cx| this.set_tool(Tool::Line, window, cx)))
            .on_action(cx.listener(|this, _: &PolygonTool, window, cx| this.set_tool(Tool::Polygon, window, cx)))
            .on_action(cx.listener(|this, _: &RectTool, window, cx| this.set_tool(Tool::Rect, window, cx)))
            .on_action(cx.listener(|this, _: &PanTool, window, cx| this.set_tool(Tool::Pan, window, cx)))
            .on_action(cx.listener(Self::delete_selected))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(|this, _: &MirrorHorizontal, window, cx| this.mirror(true, window, cx)))
            .on_action(cx.listener(|this, _: &MirrorVertical, window, cx| this.mirror(false, window, cx)))
            .on_action(cx.listener(Self::fill_similar))
            .child(canvas(
                move |bounds, _window, cx| {
                    prepaint_entity.update(cx, |ws, cx| ws.on_canvas_prepaint(bounds, cx));
                    bounds
                },
                move |_, bounds, window, cx| {
                    let ws = paint_entity.read(cx);
                    // 视图变换是相对画布左上角的，绘制时要加上画布在窗口中的位置
                    let mut to_px = ws.view.to_px();
                    to_px.ox += f32::from(bounds.origin.x);
                    to_px.oy += f32::from(bounds.origin.y);
                    paint_canvas(window, bounds, &ws.doc, &opts, to_px);
                },
            )
            .size_full())
            // Excalidraw 式悬浮工具栏：画布顶部正中
            .child(self.render_toolbar(cx))
            // 悬浮属性面板：画布左上角（工具属性 + 选中图形操作）
            .child(self.render_props_panel(cx))
            // 缩放悬浮条：画布右下角
            .child(self.render_zoom_bar(cx))
            // 简易对话模式：底部悬浮胶囊输入 + 上方一行流式输出
            .when(self.chat_simple, |d| d.child(self.render_simple_chat(cx)))
    }
}

/// 拖动平移 / 移动图形时直接设四向移动光标（IDC_SIZEALL）。
/// GPUI 的 Windows 后端未实现 OpenHand/ClosedHand（都退化为箭头），且按住鼠标拖动时
/// 系统不再发 WM_SETCURSOR、后端也只在光标「有无」切换时才调 SetCursor——
/// 所以拖动期间光标不会更新，只能自己设。绘制拖动仍走 GPUI 的十字线。
impl Workspace {
    #[cfg(windows)]
    fn apply_drag_cursor(&self) {
        if matches!(
            self.drag,
            Some(Drag::Pan { .. }) | Some(Drag::MoveShape { .. })
        ) {
            win32_cursor::set_move_cursor();
        }
    }
    #[cfg(not(windows))]
    fn apply_drag_cursor(&self) {}
}

#[cfg(windows)]
mod win32_cursor {
    const IDC_SIZEALL: usize = 32646;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetCursor(hcursor: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
        fn LoadCursorW(
            hinstance: *mut core::ffi::c_void,
            lpcursorname: *const u16,
        ) -> *mut core::ffi::c_void;
    }

    pub fn set_move_cursor() {
        // MAKEINTRESOURCEW：把资源 ID 当指针传
        let name = IDC_SIZEALL as *const u16;
        unsafe {
            let h = LoadCursorW(core::ptr::null_mut(), name);
            if !h.is_null() {
                SetCursor(h);
            }
        }
    }
}
