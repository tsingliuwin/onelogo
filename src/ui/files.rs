//! logo 文件目录面板（左侧）：扫描文件夹里的项目文件，带缩略图，点击即打开。
//! 同时保存少量界面状态（上次打开的文件夹、面板是否显示）。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::agent::config::LlmConfig;
use crate::export::project;
use crate::model::files::{self, FileNode, PROJECT_EXT, THUMB_SIZE};
use crate::model::{Document, History};
use crate::ui::workspace::Workspace;
use serde::{Deserialize, Serialize};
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
            } => TreeItem::File(FileItem {
                path,
                name,
                modified,
                thumb: thumb.map(|rgba| Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]))),
            }),
        })
        .collect()
}

/// 跨会话保留的界面状态。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppState {
    /// 并排展示的工作区根目录。
    #[serde(default)]
    pub workspaces: Vec<PathBuf>,
    /// 旧版本的单根目录；读入时若无 workspaces 用它兜底。
    #[serde(default)]
    pub last_dir: Option<PathBuf>,
    #[serde(default = "default_true")]
    pub show_files: bool,
}

fn default_true() -> bool {
    true
}

impl Default for AppState {
    fn default() -> Self {
        AppState {
            workspaces: Vec::new(),
            last_dir: None,
            show_files: true,
        }
    }
}

pub fn state_path() -> Option<PathBuf> {
    LlmConfig::config_dir().map(|d| d.join("state.json"))
}

impl AppState {
    pub fn load() -> AppState {
        let mut s: AppState = state_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if s.workspaces.is_empty() {
            let dir = s
                .last_dir
                .clone()
                .filter(|d| d.is_dir())
                .unwrap_or_else(files::default_dir);
            s.workspaces = vec![dir];
        }
        s.workspaces.retain(|w| w.is_dir());
        s
    }

    pub fn save(&self) {
        if let Some(p) = state_path() {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(s) = serde_json::to_string_pretty(self) {
                let _ = std::fs::write(p, s);
            }
        }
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

    /// 添加一个工作区（已存在时刷新）。新根默认展开。
    pub fn add_workspace(&mut self, dir: PathBuf) {
        if !dir.as_os_str().is_empty() && !self.app_state.workspaces.iter().any(|w| *w == dir) {
            self.app_state.workspaces.push(dir.clone());
            self.app_state.last_dir = self.app_state.workspaces.first().cloned();
            self.app_state.save();
        }
        self.expanded.insert(dir);
        self.reload_folders();
    }

    /// 从面板移除一个工作区（不删除任何文件）。
    pub fn remove_workspace(&mut self, dir: PathBuf) {
        self.app_state.workspaces.retain(|w| *w != dir);
        self.app_state.last_dir = self.app_state.workspaces.first().cloned();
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
    pub fn open_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match project::load(path) {
            Ok(doc) => {
                if self.draft_dir.is_none() {
                    self.history.record(self.doc.clone());
                }
                self.doc = doc;
                self.file_path = Some(path.to_path_buf());
                self.draft_dir = None;
                self.auto_save = false;
                self.selection.clear();
                self.hover_face = None;
                self.hover_shape = None;
                self.mouse_doc = None;
                self.dirty = false;
                self.needs_fit = true;
                match path.parent() {
                    Some(dir) if self.in_workspace(dir) => {
                        self.expand_to(path);
                        self.reload_folders();
                    }
                    Some(dir) => self.add_workspace(dir.to_path_buf()),
                    None => self.reload_folders(),
                }
                window.push_notification(
                    gpui_kit::component::notification::Notification::success(format!(
                        "已打开 {}",
                        path.display()
                    )),
                    cx,
                );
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
        self.doc = Document::new(Default::default());
        self.history = History::new(200);
        self.file_path = None;
        self.dirty = false;
        self.draft_dir = Some(dir);
        self.auto_save = false;
        self.selection.clear();
        self.hover_face = None;
        self.hover_shape = None;
        self.mouse_doc = None;
        self.needs_fit = true;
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

    pub fn render_files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, bg) = (theme.border, theme.muted_foreground, theme.background);
        let ws_count = self.trees.len();

        let header = h_flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .id("files-dir-label")
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_ellipsis()
                    .child(format!("工作区（{ws_count}）")),
            )
            .child(
                Button::new("files-refresh")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(Lucide::RotateCw))
                    .tooltip("刷新")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reload_folders();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("files-open-dir")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(Lucide::FolderOpen))
                    .tooltip("添加工作区：选择一个文件夹")
                    .on_click(cx.listener(|this, _, window, cx| this.choose_folder(window, cx))),
            );

        let body = if ws_count == 0 {
            v_flex()
                .p_3()
                .gap_2()
                .child(div().text_xs().text_color(muted).child("还没有工作区。"))
                .child(
                    Button::new("files-add-ws")
                        .outline()
                        .xsmall()
                        .icon(Icon::new(Lucide::FolderOpen))
                        .label("添加工作区")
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

        v_flex()
            .size_full()
            .min_w_0()
            .bg(bg)
            .border_r_1()
            .border_color(border)
            .child(header)
            .child(body)
    }

    /// 一个工作区的根行（可折叠、可移除）+ 展开时的树。
    fn render_ws_root(&self, idx: usize, tree: &WsTree, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        let list_hover = theme.list_hover;
        let root = tree.root.clone();
        let expanded = self.expanded.contains(&root);
        let label = files::dir_label(&root);
        let full = root.display().to_string();
        let toggle_dir = root.clone();
        let chevron_dir = root.clone();
        let remove_dir = root.clone();
        let row = h_flex()
            .id(SharedString::from(format!("ws:{idx}")))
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
            .child(
                Button::new(SharedString::from(format!("wsexp:{idx}")))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(if expanded { Lucide::ChevronDown } else { Lucide::ChevronRight }))
                    .tooltip(if expanded { "折叠" } else { "展开" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.expanded.contains(&chevron_dir) {
                            this.expanded.remove(&chevron_dir);
                        } else {
                            this.expanded.insert(chevron_dir.clone());
                        }
                        cx.notify();
                        cx.stop_propagation();
                    })),
            )
            .child(
                div()
                    .id(SharedString::from(format!("l:{idx}")))
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_ellipsis()
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(window, cx)
                    })
                    .child(label),
            )
            .child(
                Button::new(SharedString::from(format!("wsrm:{idx}")))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(Lucide::X))
                    .tooltip("从面板移除这个工作区（不删除文件）")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.remove_workspace(remove_dir.clone());
                        cx.notify();
                        cx.stop_propagation();
                    })),
            );
        if expanded {
            let mut out = vec![row.into_any_element()];
            out.extend(self.render_tree(idx, &tree.items, 1, cx));
            out
        } else {
            vec![row.into_any_element()]
        }
    }

    /// 递归渲染目录树：文件夹可折叠，行右侧是「新建 logo」；文件行显示缩略图与修改时间。
    /// `ws` 是工作区序号，用于元素 id 防撞（工作区之间可能重叠）。
    fn render_tree(&self, ws: usize, nodes: &[TreeItem], depth: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        nodes.iter().map(|n| self.render_node(ws, n, depth, cx)).collect()
    }

    fn render_node(&self, ws: usize, node: &TreeItem, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, list_hover, list_active, primary) =
            (theme.border, theme.muted_foreground, theme.list_hover, theme.list_active, theme.primary);
        let indent = px(8.0 + depth as f32 * 16.0);
        match node {
            TreeItem::Folder { path, name, children } => {
                let expanded = self.expanded.contains(path);
                let toggle_dir = path.clone();
                let chevron_dir = path.clone();
                let draft_dir = path.clone();
                let row = h_flex()
                    .id(SharedString::from(format!("d:{ws}:{}", path.display())))
                    .items_center()
                    .gap_1()
                    .p_1p5()
                    .pl(indent)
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
                    .child(
                        Button::new(SharedString::from(format!("e:{ws}:{}", path.display())))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(if expanded { Lucide::ChevronDown } else { Lucide::ChevronRight }))
                            .tooltip(if expanded { "折叠" } else { "展开" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.expanded.contains(&chevron_dir) {
                                    this.expanded.remove(&chevron_dir);
                                } else {
                                    this.expanded.insert(chevron_dir.clone());
                                }
                                cx.notify();
                                // 不再冒泡到行级的开关（否则一次点击折叠又展开）
                                cx.stop_propagation();
                            })),
                    )
                    .child(Icon::new(if expanded { Lucide::FolderOpen } else { Lucide::Folder }).xsmall().text_color(muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_ellipsis()
                            .child(name.clone()),
                    )
                    .child(
                        Button::new(SharedString::from(format!("n:{ws}:{}", path.display())))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(Lucide::FilePlus))
                            .tooltip("新建 logo：在这个文件夹里开一张空白画布")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.new_draft(draft_dir.clone(), window, cx);
                                cx.stop_propagation();
                            })),
                    );
                if expanded {
                    v_flex()
                        .gap_1()
                        .child(row)
                        .children(self.render_tree(ws, children, depth + 1, cx))
                        .into_any_element()
                } else {
                    row.into_any_element()
                }
            }
            TreeItem::File(f) => {
                let is_current = self.file_path.as_ref() == Some(&f.path);
                let modified = f.modified.map(format_time).unwrap_or_default();
                let thumb = f.thumb.clone();
                let has_thumb = thumb.is_some();
                let path = f.path.clone();
                let name = f.name.clone();
                let dirty = self.dirty;
                h_flex()
                    .id(SharedString::from(format!("f:{ws}:{}", path.display())))
                    .items_center()
                    .gap_2()
                    .p_1p5()
                    .pl(indent)
                    .mx_1()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .when(is_current, |d| d.bg(list_active))
                    .hover(|s| s.bg(list_hover))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_path(&path, window, cx)))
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
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_sm()
                                            .text_ellipsis()
                                            .when(is_current, |d| d.font_weight(FontWeight::SEMIBOLD))
                                            .child(name),
                                    )
                                    .when(is_current && dirty, |d| {
                                        d.child(div().size(px(6.0)).rounded_full().bg(primary))
                                    }),
                            )
                            .child(div().text_xs().text_color(muted).child(modified)),
                    )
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
