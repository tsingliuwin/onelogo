//! logo 文件目录面板（左侧）：扫描文件夹里的项目文件，带缩略图，点击即打开。
//! 同时保存少量界面状态（上次打开的文件夹、面板是否显示）。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::agent::session_store;
use crate::export::project;
use crate::model::files::{self, FileNode, PROJECT_EXT, THUMB_SIZE};
use crate::model::{Document, History};
use crate::ui::workspace::Workspace;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;
use time::{OffsetDateTime, UtcOffset};

/// 面板里显示的一个项目文件。
#[derive(Clone)]
pub struct FileItem {
    pub path: PathBuf,
    pub name: String,
    pub modified: Option<SystemTime>,
    pub thumb: Option<Arc<RenderImage>>,
}

/// UI 侧的目录树：缩略图已转成可渲染图像，文件夹带子树。
#[derive(Clone)]
pub enum TreeItem {
    Folder {
        path: PathBuf,
        name: String,
        children: Vec<TreeItem>,
    },
    File(FileItem),
}

/// 一个工作区：根目录 + 它的树。
#[derive(Clone)]
pub struct WsTree {
    pub root: PathBuf,
    pub items: Vec<TreeItem>,
}

/// 递归更新树里指定文件的缩略图。
fn update_tree_thumb(items: &mut [TreeItem], path: &Path, thumb: Option<Arc<RenderImage>>) {
    for item in items.iter_mut() {
        match item {
            TreeItem::File(f) if f.path == path => f.thumb = thumb.clone(),
            TreeItem::Folder { children, .. } => update_tree_thumb(children, path, thumb.clone()),
            _ => {}
        }
    }
}

/// 行内操作按钮：平时不可见，鼠标悬停所在行（该行用 `.group(group)` 标记）时才显示。
/// 隐藏时元素不绘制也不响应点击，但保留布局位置，行宽不会跳动。
fn hover_actions(group: SharedString, buttons: Vec<AnyElement>) -> impl IntoElement {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(2.0))
        .invisible()
        .group_hover(group, |this| this.visible())
        .children(buttons)
}

/// 文档 → 可渲染缩略图（BGRA 交换 + RenderImage 包装，供文件面板显示）。
pub fn doc_thumb(doc: &Document, size: u32) -> Option<Arc<RenderImage>> {
    files::thumbnail(doc, size).map(|mut rgba| {
        // RenderImage 要求数据是 BGRA（Windows 的图集纹理是 B8G8R8A8）；
        // tiny-skia 输出的是 RGBA，上传前交换 R/B，否则缩略图红蓝互换
        for px in rgba.pixels_mut() {
            px.0.swap(0, 2);
        }
        Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]))
    })
}

pub fn to_tree(nodes: Vec<FileNode>) -> Vec<TreeItem> {
    nodes
        .into_iter()
        .map(|n| match n {
            FileNode {
                is_dir: true,
                path,
                name,
                children,
                ..
            } => TreeItem::Folder {
                path,
                name,
                children: to_tree(children),
            },
            FileNode {
                is_dir: false,
                path,
                name,
                modified,
                thumb,
                ..
            } => {
                // 已在扫描时转好；这里沿用磁盘版本
                let thumb = thumb.map(|mut rgba| {
                    for px in rgba.pixels_mut() {
                        px.0.swap(0, 2);
                    }
                    Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]))
                });
                TreeItem::File(FileItem {
                    path,
                    name,
                    modified,
                    thumb,
                })
            }
        })
        .collect()
}

/// 文件行缩略图左上角的状态点：对话完成（绿，未保存/未查看）或出错（红）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChatStatus {
    /// 对话回合完成：后台完成未查看，或完成后的修改还没保存。
    Done,
    /// 对话回合以错误结束。
    Error,
}

/// 跨会话保留的界面状态（存放在 `~/.onelogo/settings.json`，与模型接口同一个文件）。
#[derive(Clone, Debug)]
pub struct AppState {
    /// 并排展示的工作区根目录。
    pub workspaces: Vec<PathBuf>,
    pub show_files: bool,
    /// 对话面板简易模式。
    pub chat_simple: bool,
    /// 上次打开的 logo：启动时恢复。
    pub last_opened: Option<PathBuf>,
}

impl AppState {
    pub fn load() -> AppState {
        let s = crate::settings::Settings::load();
        AppState {
            workspaces: s.workspaces,
            show_files: s.show_files,
            chat_simple: s.chat_simple,
            last_opened: s.last_opened,
        }
    }

    /// 保存界面状态；重新读一遍设置文件以保留模型接口部分。
    pub fn save(&self) {
        let mut s = crate::settings::Settings::load();
        s.workspaces = self.workspaces.clone();
        s.show_files = self.show_files;
        s.chat_simple = self.chat_simple;
        s.last_opened = self.last_opened.clone();
        s.save();
    }
}


/// 把时间按本地时区显示成「今天 14:20」「12-01 14:20」「2025-12-01」。
pub fn format_time(t: SystemTime) -> String {
    let offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);
    let dt = OffsetDateTime::from(t).to_offset(offset);
    let now = OffsetDateTime::now_utc().to_offset(offset);
    let same_day = |a: OffsetDateTime, b: OffsetDateTime| {
        a.year() == b.year() && a.ordinal() == b.ordinal()
    };
    let (h, m) = (dt.hour(), dt.minute());
    if same_day(dt, now) {
        format!("今天 {h:02}:{m:02}")
    } else if dt.year() == now.year() {
        format!("{:02}-{:02} {h:02}:{m:02}", dt.month() as u8, dt.day())
    } else {
        format!("{:04}-{:02}-{:02}", dt.year(), dt.month() as u8, dt.day())
    }
}

impl Workspace {
    pub fn reload_folders(&mut self) {
        self.trees = self
            .app_state
            .workspaces
            .iter()
            .map(|root| WsTree {
                root: root.clone(),
                items: to_tree(files::list_tree(root, THUMB_SIZE)),
            })
            .collect();
    }

    /// 记住当前文件（下次启动直接恢复；变化了才写盘）。
    pub fn remember_current_file(&mut self, path: &Path) {
        if self.app_state.last_opened.as_deref() != Some(path) {
            self.app_state.last_opened = Some(path.to_path_buf());
            self.app_state.save();
        }
    }

    /// 当前文档变化时实时刷新文件面板里该文件的缩略图（不等保存重扫磁盘）。
    /// 画布上看到的（填色、背景色等）与面板缩略图保持一致。
    pub fn refresh_current_thumb(&mut self) {
        let Some(path) = self.file_path.clone() else {
            return; // 草稿未落盘，面板里没有对应行
        };
        let thumb = doc_thumb(&self.doc, THUMB_SIZE);
        for tree in &mut self.trees {
            update_tree_thumb(&mut tree.items, &path, thumb.clone());
        }
    }

    /// 添加一个工作区（已存在时刷新）。新根默认展开。
    pub fn add_workspace(&mut self, dir: PathBuf) {
        if !dir.as_os_str().is_empty() && !self.app_state.workspaces.iter().any(|w| *w == dir) {
            self.app_state.workspaces.push(dir.clone());
            self.app_state.save();
        }
        self.expanded.insert(dir);
        self.reload_folders();
    }

    /// 从面板移除一个工作区（不删除任何文件）。
    pub fn remove_workspace(&mut self, dir: PathBuf) {
        self.app_state.workspaces.retain(|w| *w != dir);
        self.app_state.save();
        self.reload_folders();
    }

    /// 目录（或其祖先）是否已是某个工作区。
    pub fn in_workspace(&self, dir: &Path) -> bool {
        self.app_state.workspaces.iter().any(|w| dir.strip_prefix(w).is_ok())
    }

    /// 弹出对话框选择要添加的工作区文件夹。
    pub fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择要添加的工作区文件夹".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = rx.await else {
                return;
            };
            if let Some(dir) = paths.pop() {
                let _ = this.update_in(cx, |ws, _window, cx| {
                    ws.add_workspace(dir);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// 打开一个项目文件：文件在某个工作区里时只展开祖先并刷新，
    /// 不在任何工作区时把所在文件夹加为新工作区。草稿画布被切换走即丢弃（不进撤销栈）。
    /// 会话历史从 `~/.onelogo/sessions` 读取；旧版本写进文档的 `chat` 键自动迁移过去。
    pub fn open_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match project::load_with_chat(path) {
            Ok((doc, legacy_chat)) => {
                // 当前文件的对话还在跑：先转入后台（弹掉回合撤销记录），再压「切回」撤销记录
                self.stash_active_run();
                if self.draft_dir.is_none() {
                    self.history.record(self.doc.clone());
                }
                self.doc = doc;
                // 切换文档：背景预览回到原样（跟随文档背景色）
                self.bg_preview = crate::ui::painter::BgPreview::Original;
                // 会话：优先 sessions 目录；为空且旧文档带 chat 键 → 迁移
                let mut session = session_store::load(path);
                if session.summary.is_none() && session.messages.is_empty() && !legacy_chat.is_empty() {
                    let _ = session_store::rewrite(path, &legacy_chat);
                    session = session_store::load(path);
                }
                self.chat_messages = session.messages;
                self.chat_summary = session.summary;
                // 展示用完整历史 + 压缩分隔线，不受压缩影响
                self.chat = crate::ui::chat::items_from_display(&session.display, &session.dividers);
                self.file_path = Some(path.to_path_buf());
                self.remember_current_file(path);
                self.draft_dir = None;
                self.auto_save = false;
                self.selection.clear();
                self.hover_face = None;
                self.hover_shape = None;
                self.mouse_doc = None;
                self.dirty = false;
                self.needs_fit = true;
                // 该文件的对话还在进行：接管实时进度（文档取槽里的最新值而非磁盘）
                self.take_over_active_run(path);
                // 打开即查看：清掉状态点
                self.chat_status.remove(path);
                // 打开时滚动到对话底部（最新消息）
                self.chat_scroll.scroll_to_bottom();
                match path.parent() {
                    Some(dir) if self.in_workspace(dir) => {
                        self.expand_to(path);
                        self.reload_folders();
                    }
                    Some(dir) => self.add_workspace(dir.to_path_buf()),
                    None => self.reload_folders(),
                }
                // 打开是高频操作，成功不弹提示（失败才提示），界面上的选中行已是反馈
                cx.notify();
            }
            Err(e) => window.push_notification(
                gpui_kit::component::notification::Notification::error(e),
                cx,
            ),
        }
    }

    /// 在某个文件夹里新建草稿：空白画布，不落盘。
    /// 用户不发对话就切换走，草稿随之消失；发了对话才落成文件（[`Self::persist_draft`]）。
    pub fn new_draft(&mut self, dir: PathBuf, _window: &mut Window, cx: &mut Context<Self>) {
        // 当前文件的对话还在跑：转入后台继续
        self.stash_active_run();
        self.doc = Document::new(Default::default());
        self.bg_preview = crate::ui::painter::BgPreview::Original;
        self.history = History::new(200);
        self.chat.clear();
        self.chat_messages.clear();
        self.chat_summary = None;
        self.file_path = None;
        self.dirty = false;
        self.draft_dir = Some(dir.clone());
        self.auto_save = false;
        self.cancel_rename(cx);
        // 草稿所在的分组要展开，占位行才看得见
        self.expanded.insert(dir);
        self.selection.clear();
        self.hover_face = None;
        self.hover_shape = None;
        self.mouse_doc = None;
        self.needs_fit = true;
        cx.notify();
    }

    /// 在工作区根下新建一个分组（文件夹），自动命名「新分组」「新分组 2」…，建好即展开。
    pub fn new_group(&mut self, ws_root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let dir = files::unique_subdir_name(&ws_root, "新分组");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            window.push_notification(
                gpui_kit::component::notification::Notification::error(format!("新建分组失败：{e}")),
                cx,
            );
            return;
        }
        self.expanded.insert(dir);
        self.reload_folders();
        cx.notify();
    }

    /// 用户发出第一句话：把草稿落成文件，用消息内容起名。
    /// 落成后由应用代管保存（agent 每改完一回自动写回）。
    pub fn persist_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.draft_dir.clone() else {
            return;
        };
        let name = files::draft_file_name(text, &dir);
        let path = dir.join(format!("{name}{PROJECT_EXT}"));
        self.draft_dir = None;
        self.auto_save = true;
        self.write_project(&path, window, cx);
    }

    /// 展开从某个工作区根到 path（不含 path 本身）的所有文件夹，让它在树里可见。
    pub fn expand_to(&mut self, path: &Path) {
        let mut cur = path.parent().map(Path::to_path_buf);
        while let Some(dir) = cur {
            if self.app_state.workspaces.iter().any(|w| *w == dir) {
                break;
            }
            self.expanded.insert(dir.clone());
            cur = dir.parent().map(Path::to_path_buf);
        }
    }

    pub fn toggle_files(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.show_files = !self.show_files;
        self.app_state.show_files = self.show_files;
        self.app_state.save();
        cx.notify();
    }

    /// 切换对话面板：整栏 ↔ 简易模式（画布底部胶囊输入）。
    pub fn toggle_chat_mode(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.chat_simple = !self.chat_simple;
        self.app_state.chat_simple = self.chat_simple;
        self.app_state.save();
        cx.notify();
    }

    // ---------- 重命名（行内输入框，Enter 提交 / Esc 或失焦取消） ----------

    /// 当前名字：分组用目录名，logo 文件去掉扩展名。
    fn display_name(path: &Path) -> String {
        let raw = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if path.is_dir() {
            raw
        } else {
            raw.trim_end_matches(PROJECT_EXT).to_string()
        }
    }

    pub fn start_rename(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_rename(cx);
        let current = Self::display_name(&path);
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |s, cx| s.set_value(current, window, cx));
        let sub = cx.subscribe_in(&input, window, |this, _state, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { shift: false, .. } => this.commit_rename(window, cx),
            InputEvent::Blur => this.cancel_rename(cx),
            _ => {}
        });
        self.rename_sub = Some(sub);
        input.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        self.renaming = Some(path);
        self.rename_input = Some(input);
        cx.notify();
    }

    pub fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() || self.rename_input.take().is_some() {
            self.rename_sub = None;
            cx.notify();
        }
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.renaming.take() else {
            return;
        };
        let Some(input) = self.rename_input.take() else {
            return;
        };
        self.rename_sub = None;
        let new_name = input.read(cx).value().trim().to_string();
        if new_name.is_empty() || new_name == Self::display_name(&path) {
            cx.notify();
            return; // 没改
        }
        // 对话进行中不允许重命名：回合线程按旧路径写会话，改名会把会话写散
        if self.has_active_run(&path) {
            window.push_notification(
                gpui_kit::component::notification::Notification::error(
                    "该 logo 的对话还在进行，先完成或停止后再重命名",
                ),
                cx,
            );
            cx.notify();
            return;
        }
        if new_name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) || new_name == "." || new_name == ".." {
            window.push_notification(
                gpui_kit::component::notification::Notification::error("名字不能为空，也不能包含 / \\ : * ? \" < > |"),
                cx,
            );
            cx.notify();
            return;
        }
        let is_dir = path.is_dir();
        let target = path
            .parent()
            .map(|d| d.join(if is_dir { new_name.clone() } else { format!("{new_name}{PROJECT_EXT}") }))
            .unwrap_or_else(|| path.clone());
        if target.exists() {
            window.push_notification(
                gpui_kit::component::notification::Notification::error(format!("「{new_name}」已经存在")),
                cx,
            );
            cx.notify();
            return;
        }
        match std::fs::rename(&path, &target) {
            Ok(()) => {
                self.after_path_moved(&path, &target);
                self.reload_folders();
                window.push_notification(
                    gpui_kit::component::notification::Notification::success(format!("已重命名为 {new_name}")),
                    cx,
                );
            }
            Err(e) => window.push_notification(
                gpui_kit::component::notification::Notification::error(format!("重命名失败：{e}")),
                cx,
            ),
        }
        cx.notify();
    }

    /// 路径改名后同步内存里引用它的位置：当前文件、草稿目录、展开集合。
    /// 会话文件跟着改名，历史得以延续。
    fn after_path_moved(&mut self, old: &Path, new: &Path) {
        session_store::rename_doc(old, new);
        if let Some(st) = self.chat_status.remove(old) {
            self.chat_status.insert(new.to_path_buf(), st);
        }
        let remap = |p: &Path| match p.strip_prefix(old) {
            Ok(rest) => new.join(rest),
            Err(_) => p.to_path_buf(),
        };
        if let Some(f) = &self.file_path {
            self.file_path = Some(remap(f));
        }
        if let Some(d) = &self.draft_dir {
            self.draft_dir = Some(remap(d));
        }
        let set = std::mem::take(&mut self.expanded);
        self.expanded = set.into_iter().map(|p| remap(&p)).collect();
    }

    // ---------- 删除（带确认框） ----------

    /// 弹出确认框，确认后从磁盘删除 logo 文件。
    pub fn delete_logo(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = Self::display_name(&path);
        let entity = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let path = path.clone();
            alert
                .title("删除 logo")
                .description(format!("确定删除「{name}」？文件会从磁盘删除，无法恢复。"))
                .show_cancel(true)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("删除")
                        .ok_variant(ButtonVariant::Danger)
                        .on_ok(move |_, window, cx| {
                            entity.update(cx, |ws, cx| ws.delete_logo_confirmed(&path, window, cx));
                            true
                        }),
                )
        });
    }

    fn delete_logo_confirmed(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match std::fs::remove_file(path) {
            Ok(()) => {
                session_store::remove(path);
                // 该文件进行中的对话一并取消丢弃（事件不再写回已删除的文件）
                self.drop_runs_for(path);
                self.chat_status.remove(path);
                // 正在编辑的就是它：画布保留，变成未保存状态
                if self.file_path.as_ref() == Some(&path.to_path_buf()) {
                    self.file_path = None;
                    self.auto_save = false;
                    self.dirty = true;
                }
                self.reload_folders();
            }
            Err(e) => window.push_notification(
                gpui_kit::component::notification::Notification::error(format!("删除失败：{e}")),
                cx,
            ),
        }
        cx.notify();
    }

    /// 弹出确认框，确认后删除整个分组（连同里面的 logo 文件）。
    pub fn delete_group(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = files::dir_label(&path);
        let count = files::list_tree(&path, 16).iter().filter(|n| !n.is_dir).count();
        let entity = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let path = path.clone();
            alert
                .title("删除分组")
                .description(format!("确定删除分组「{name}」及其中的 {count} 个 logo？无法恢复。"))
                .show_cancel(true)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("删除")
                        .ok_variant(ButtonVariant::Danger)
                        .on_ok(move |_, window, cx| {
                            entity.update(cx, |ws, cx| ws.delete_group_confirmed(&path, window, cx));
                            true
                        }),
                )
        });
    }

    fn delete_group_confirmed(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match std::fs::remove_dir_all(path) {
            Ok(()) => {
                // 分组里的每个 logo 的会话文件一并删除；进行中的对话取消丢弃
                for node in files::list_tree(path, 0) {
                    if !node.is_dir {
                        session_store::remove(&node.path);
                        self.drop_runs_for(&node.path);
                        self.chat_status.remove(&node.path);
                    }
                }
                let inside = |p: &Path| p.starts_with(path);
                if self.file_path.as_ref().is_some_and(|f| inside(f)) {
                    self.file_path = None;
                    self.auto_save = false;
                    self.dirty = true;
                }
                if self.draft_dir.as_ref().is_some_and(|d| inside(d)) {
                    self.draft_dir = None;
                }
                self.expanded.retain(|p| !inside(p));
                self.reload_folders();
            }
            Err(e) => window.push_notification(
                gpui_kit::component::notification::Notification::error(format!("删除失败：{e}")),
                cx,
            ),
        }
        cx.notify();
    }

    pub fn render_files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, bg) = (theme.muted_foreground, theme.background);
        let ws_count = self.trees.len();

        // 没有顶部工具条：工作区行的右键菜单承担 新建/删除/刷新
        let body = if ws_count == 0 {
            v_flex()
                .p_3()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("还没有工作区：右击空白处或点下面按钮新建。"),
                )
                .child(
                    Button::new("files-add-ws")
                        .outline()
                        .xsmall()
                        .icon(Icon::new(Lucide::FolderPlus))
                        .label("新建工作区")
                        .on_click(cx.listener(|this, _, window, cx| this.choose_folder(window, cx))),
                )
                .into_any_element()
        } else {
            v_flex()
                .id("file-tree")
                .track_scroll(&self.files_scroll)
                .overflow_y_scroll()
                .flex_1()
                .min_h_0()
                .py_1()
                .gap_1()
                .children(
                    self.trees
                        .iter()
                        .enumerate()
                        .flat_map(|(idx, tree)| self.render_ws_root(idx, tree, cx))
                        .collect::<Vec<AnyElement>>(),
                )
                .into_any_element()
        };

        // 无分割线：靠背景色与画布区分
        v_flex()
            .size_full()
            .min_w_0()
            .bg(bg)
            .child(body)
    }

    /// 一个工作区的根行（点击折叠/展开，右键菜单 新建/删除/刷新）+ 展开时的树。
    fn render_ws_root(&self, idx: usize, tree: &WsTree, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        let list_hover = theme.list_hover;
        let root = tree.root.clone();
        let expanded = self.expanded.contains(&root);
        let label = files::dir_label(&root);
        let full = root.display().to_string();
        let toggle_dir = root.clone();
        // 右键菜单通过实体句柄回写工作区状态（构造器闭包是 Fn，各项在内部各自克隆）
        let entity = cx.entity();
        let menu_root = root.clone();
        let group_root = root.clone();
        let draft_root = root.clone();
        let row = h_flex()
            .id(SharedString::from(format!("ws:{idx}")))
            // hover 组：行内的操作按钮只在鼠标悬停本行时显示
            .group(SharedString::from(format!("wsrow:{idx}")))
            .items_center()
            .gap_1()
            .p_1p5()
            .mx_1()
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|s| s.bg(list_hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.expanded.contains(&toggle_dir) {
                    this.expanded.remove(&toggle_dir);
                } else {
                    this.expanded.insert(toggle_dir.clone());
                }
                cx.notify();
            }))
            // 文件夹图标本身就带展开/折叠两种状态（Folder / FolderOpen），不再加折叠箭头
            .child(Icon::new(if expanded { Lucide::FolderOpen } else { Lucide::Folder }).small())
            .child(
                div()
                    .id(SharedString::from(format!("l:{idx}")))
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_ellipsis()
                    // 完整路径；右键菜单打开期间不挂（原因见下面 context_menu 处）
                    .when(!self.ws_menu_open, move |label| {
                        label.tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
                        })
                    })
                    .child(label),
            )
            // 鼠标悬停行时才显示：新建 logo（新建分组收进右键菜单，避免两个图标挤在一起点错）
            .child(hover_actions(
                SharedString::from(format!("wsrow:{idx}")),
                vec![Button::new(SharedString::from(format!("nl:{idx}")))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(Lucide::FilePlus))
                    .tooltip("新建 logo")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.new_draft(draft_root.clone(), window, cx);
                        cx.stop_propagation();
                    }))
                    .into_any_element()],
            ))
            // 右键菜单：新建分组 / 新建工作区 / 刷新 / 删除工作区（删除只从面板移除，不动文件）
            .context_menu(move |menu, window, cx: &mut Context<PopupMenu>| {
                // 菜单打开期间不挂这一行的路径提示：菜单盖在行上时指针仍然算悬停，
                // 提示的延迟显示会把它弹到菜单第一项上面。菜单收起时它发 DismissEvent，届时恢复。
                let menu_entity = cx.entity();
                let dismiss_entity = entity.clone();
                entity.update(cx, |ws, cx| {
                    ws.ws_menu_open = true;
                    cx.notify();
                });
                window
                    .subscribe(&menu_entity, cx, move |_, _: &DismissEvent, _, cx| {
                        dismiss_entity.update(cx, |ws, cx| {
                            ws.ws_menu_open = false;
                            cx.notify();
                        });
                    })
                    .detach();
                let group_entity = entity.clone();
                let add_entity = entity.clone();
                let refresh_entity = entity.clone();
                let remove_entity = entity.clone();
                let remove_root = menu_root.clone();
                let group_root = group_root.clone();
                menu.item(
                    PopupMenuItem::new("新建分组")
                        .icon(Icon::new(Lucide::FolderPlus))
                        .on_click(move |_, window, cx| {
                            group_entity.update(cx, |ws, cx| {
                                ws.new_group(group_root.clone(), window, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("新建工作区")
                        .icon(Icon::new(Lucide::FolderPlus))
                        .on_click(move |_, window, cx| {
                            add_entity.update(cx, |ws, cx| ws.choose_folder(window, cx));
                        }),
                )
                .item(
                    PopupMenuItem::new("刷新")
                        .icon(Icon::new(Lucide::RotateCw))
                        .on_click(move |_, _, cx| {
                            refresh_entity.update(cx, |ws, cx| {
                                ws.reload_folders();
                                cx.notify();
                            });
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("删除工作区")
                        .icon(Icon::new(Lucide::FolderMinus))
                        .on_click(move |_, _, cx| {
                            remove_entity.update(cx, |ws, cx| {
                                ws.remove_workspace(remove_root.clone());
                                cx.notify();
                            });
                        }),
                )
            });
        if expanded {
            let mut rows = self.render_tree(idx, &tree.items, cx);
            // 草稿占位行：排在第一个 logo 文件之前（没有文件就放末尾）
            if self.draft_dir.as_ref() == Some(&root) {
                let pos = tree
                    .items
                    .iter()
                    .position(|n| matches!(n, TreeItem::File(_)))
                    .unwrap_or(rows.len());
                rows.insert(pos, self.render_draft_row(cx));
            }
            let mut out = vec![row.into_any_element()];
            out.extend(rows);
            out
        } else {
            vec![row.into_any_element()]
        }
    }

    /// 新建 logo 后、还没发对话时的占位行：让人看到这张草稿会落在哪个分组下。
    fn render_draft_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, list_active) = (theme.border, theme.muted_foreground, theme.list_active);
        let indent = px(8.0);
        h_flex()
            .id("draft-row")
            .items_center()
            .gap_2()
            .p_1p5()
            .pl(indent)
            .mx_1()
            .rounded(px(6.0))
            .bg(list_active)
            .cursor_pointer()
            // 点占位行 = 去对话框把需求说出来
            .on_click(cx.listener(|this, _, window, cx| {
                let input = this.chat_input.clone();
                input.update(cx, |s, cx| s.focus(window, cx));
            }))
            .child(
                div()
                    .size(px(44.0))
                    .flex_shrink_0()
                    .rounded(px(4.0))
                    .border_1()
                    .border_dashed()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(Lucide::FilePlus).small().text_color(muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_ellipsis()
                    .child("新Logo"),
            )
            .into_any_element()
    }

    /// 渲染分组与文件行：分组可折叠，行右侧是「新建 logo」；文件行显示缩略图与修改时间。行不缩进，靠图标区分。
    /// `ws` 是工作区序号，用于元素 id 防撞（工作区之间可能重叠）。
    fn render_tree(&self, ws: usize, nodes: &[TreeItem], cx: &mut Context<Self>) -> Vec<AnyElement> {
        nodes.iter().map(|n| self.render_node(ws, n, cx)).collect()
    }

    /// 行的名字；正在重命名这一行时换成行内输入框。
    fn name_or_rename(&self, path: &Path, name: &str, fill: bool, _cx: &mut Context<Self>) -> AnyElement {
        if self.renaming.as_ref() == Some(&path.to_path_buf()) {
            if let Some(input) = &self.rename_input {
                return div().flex_1().min_w_0().child(Input::new(input).small()).into_any_element();
            }
        }
        div()
            .min_w_0()
            .when(fill, |d| d.flex_1())
            .text_sm()
            .text_ellipsis()
            .child(name.to_string())
            .into_any_element()
    }

    fn render_node(&self, ws: usize, node: &TreeItem, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, list_hover, list_active) =
            (theme.border, theme.muted_foreground, theme.list_hover, theme.list_active);
        let indent = px(8.0);
        match node {
            TreeItem::Folder { path, name, children } => {
                let expanded = self.expanded.contains(path);
                let renaming = self.renaming.as_ref() == Some(path);
                let toggle_dir = path.clone();
                let draft_dir = path.clone();
                // 右键菜单通过实体句柄回写工作区状态（构造器闭包是 Fn，各项在内部各自克隆）
                let entity = cx.entity();
                let menu_path = path.clone();
                let row = h_flex()
                    .id(SharedString::from(format!("d:{ws}:{}", path.display())))
                    .group(SharedString::from(format!("grow:{ws}:{}", path.display())))
                    .items_center()
                    .gap_1()
                    .p_1p5()
                    .pl(indent)
                    .mx_1()
                    .rounded(px(6.0))
                    .hover(|s| s.bg(list_hover))
                    // 重命名时行不再响应点击（否则输入框一失焦就折叠）
                    .when(!renaming, |d| {
                        d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            if this.expanded.contains(&toggle_dir) {
                                this.expanded.remove(&toggle_dir);
                            } else {
                                this.expanded.insert(toggle_dir.clone());
                            }
                            cx.notify();
                        }))
                    })
                    // 分组图标本身带展开/折叠两种状态，不再加折叠箭头
                    .child(Icon::new(if expanded { Lucide::FolderOpen } else { Lucide::Folder }).xsmall().text_color(muted))
                    .child(self.name_or_rename(path, name, true, cx))
                    // 分组不再嵌套分组：悬停只显示「新建 logo」
                    .child(hover_actions(
                        SharedString::from(format!("grow:{ws}:{}", path.display())),
                        vec![Button::new(SharedString::from(format!("n:{ws}:{}", path.display())))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(Lucide::FilePlus))
                            .tooltip("新建 logo")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.new_draft(draft_dir.clone(), window, cx);
                                cx.stop_propagation();
                            }))
                            .into_any_element()],
                    ))
                    // 右键菜单：新建 logo / 重命名分组 / 删除分组
                    .context_menu(move |menu, _window, _cx| {
                        let (e1, e2, e3) = (entity.clone(), entity.clone(), entity.clone());
                        let (p1, p2, p3) = (menu_path.clone(), menu_path.clone(), menu_path.clone());
                        menu.item(
                            PopupMenuItem::new("新建 logo")
                                .icon(Icon::new(Lucide::FilePlus))
                                .on_click(move |_, window, cx| {
                                    e1.update(cx, |ws, cx| ws.new_draft(p1.clone(), window, cx));
                                }),
                        )
                        .item(
                            PopupMenuItem::new("重命名分组")
                                .icon(Icon::new(Lucide::Pencil))
                                .on_click(move |_, window, cx| {
                                    e2.update(cx, |ws, cx| ws.start_rename(p2.clone(), window, cx));
                                }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new("删除分组")
                                .icon(Icon::new(Lucide::Delete))
                                .danger()
                                .on_click(move |_, window, cx| {
                                    e3.update(cx, |ws, cx| ws.delete_group(p3.clone(), window, cx));
                                }),
                        )
                    });
                if expanded {
                    let mut rows = self.render_tree(ws, children, cx);
                    // 草稿占位行：排在分组里第一个 logo 文件之前
                    if self.draft_dir.as_ref() == Some(path) {
                        let pos = children
                            .iter()
                            .position(|n| matches!(n, TreeItem::File(_)))
                            .unwrap_or(rows.len());
                        rows.insert(pos, self.render_draft_row(cx));
                    }
                    v_flex()
                        .gap_1()
                        .child(row)
                        .children(rows)
                        .into_any_element()
                } else {
                    row.into_any_element()
                }
            }
            TreeItem::File(f) => {
                let is_current = self.file_path.as_ref() == Some(&f.path);
                let renaming = self.renaming.as_ref() == Some(&f.path);
                let modified = f.modified.map(format_time).unwrap_or_default();
                let thumb = f.thumb.clone();
                let has_thumb = thumb.is_some();
                let path = f.path.clone();
                let dirty = self.dirty;
                // 缩略图左上角的状态点：红=对话出错，绿=对话完成（结果未保存/未查看），
                // 蓝=手动编辑未保存。不占布局空间（绝对定位叠在缩略图上）
                let status_dot: Option<gpui::Hsla> = self
                    .chat_status
                    .get(&f.path)
                    .map(|st| match st {
                        ChatStatus::Done => cx.theme().success,
                        ChatStatus::Error => cx.theme().danger,
                    })
                    .or_else(|| {
                        (is_current && dirty && !renaming).then(|| cx.theme().primary)
                    });
                let entity = cx.entity();
                let menu_path = path.clone();
                h_flex()
                    .id(SharedString::from(format!("f:{ws}:{}", path.display())))
                    .items_center()
                    .gap_2()
                    .p_1p5()
                    .pl(indent)
                    .mx_1()
                    .rounded(px(6.0))
                    .relative()
                    .when(is_current, |d| d.bg(list_active))
                    .hover(|s| s.bg(list_hover))
                    .when(!renaming, |d| {
                        d.cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| this.open_path(&path, window, cx)))
                    })
                    // 状态点：行的左上角（缩略图外面的行内边距区），不盖住 logo 也不占布局空间
                    .when_some(status_dot, |d, c| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(1.0))
                                .left(px(1.0))
                                .size(px(8.0))
                                .rounded_full()
                                .bg(c)
                                .border_1()
                                .border_color(cx.theme().background),
                        )
                    })
                    .child(
                        div()
                            .size(px(44.0))
                            .flex_shrink_0()
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(border)
                            .bg(rgb(0xFFFFFF))
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(thumb, |d, thumb| {
                                d.child(img(thumb).size_full().object_fit(ObjectFit::Contain))
                            })
                            .when(!has_thumb, |d| {
                                d.child(Icon::new(Lucide::File).small().text_color(muted))
                            }),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .child(self.name_or_rename(&f.path, &f.name, false, cx)),
                            )
                            .child(div().text_xs().text_color(muted).child(modified)),
                    )
                    // 右键菜单：重命名 / 删除 logo
                    .context_menu(move |menu, _window, _cx| {
                        let (e1, e2) = (entity.clone(), entity.clone());
                        let (p1, p2) = (menu_path.clone(), menu_path.clone());
                        menu.item(
                            PopupMenuItem::new("重命名")
                                .icon(Icon::new(Lucide::Pencil))
                                .on_click(move |_, window, cx| {
                                    e1.update(cx, |ws, cx| ws.start_rename(p1.clone(), window, cx));
                                }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new("删除 logo")
                                .icon(Icon::new(Lucide::Delete))
                                .danger()
                                .on_click(move |_, window, cx| {
                                    e2.update(cx, |ws, cx| ws.delete_logo(p2.clone(), window, cx));
                                }),
                        )
                    })
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // 不要 `use super::*`：会把 gpui 的 `test` 宏一并引入，遮蔽内建的 #[test]
    use super::format_time;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn time_format_uses_local_date() {
        let now = format_time(SystemTime::now());
        assert!(now.starts_with("今天 "), "{now}");
        let old = format_time(UNIX_EPOCH);
        assert_eq!(old, "1970-01-01");
        // 2023-11-14 22:13 (UTC+8)：不是今年 → 只显示日期
        assert!(format_time(UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)).starts_with("2023-11-1"));
        // 两天前：今年但不是今天 → 「MM-DD HH:MM」
        let two_days_ago = SystemTime::now() - std::time::Duration::from_secs(48 * 3600);
        let s = format_time(two_days_ago);
        assert!(s.contains(' ') && !s.starts_with("今天"), "{s}");
    }
}
