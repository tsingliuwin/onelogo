//! logo 文件目录面板（左侧）：扫描文件夹里的项目文件，带缩略图，点击即打开。
//! 同时保存少量界面状态（上次打开的文件夹、面板是否显示）。

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme, Icon, Sizable, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::agent::config::LlmConfig;
use crate::export::project;
use crate::model::files::{self, PROJECT_EXT, THUMB_SIZE};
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

/// 跨会话保留的界面状态。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppState {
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
        state_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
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

pub fn to_item(e: files::FileEntry) -> FileItem {
    FileItem {
        path: e.path,
        name: e.name,
        modified: e.modified,
        thumb: e.thumb.map(|rgba| Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]))),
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
    pub fn reload_folder(&mut self) {
        self.files = files::list(&self.folder, THUMB_SIZE).into_iter().map(to_item).collect();
    }

    pub fn set_folder(&mut self, dir: PathBuf) {
        if dir != self.folder {
            self.folder = dir;
            self.app_state.last_dir = Some(self.folder.clone());
            self.app_state.save();
        }
        self.reload_folder();
    }

    /// 弹出对话框选择要浏览的文件夹。
    pub fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择 logo 文件夹".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = rx.await else {
                return;
            };
            if let Some(dir) = paths.pop() {
                let _ = this.update_in(cx, |ws, _window, cx| {
                    ws.set_folder(dir);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// 打开一个项目文件；文件所在文件夹与当前浏览的不同时切换过去。
    pub fn open_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match project::load(path) {
            Ok(doc) => {
                self.history.record(self.doc.clone());
                self.doc = doc;
                self.file_path = Some(path.to_path_buf());
                self.selection.clear();
                self.hover_face = None;
                self.hover_shape = None;
                self.mouse_doc = None;
                self.dirty = false;
                self.needs_fit = true;
                if let Some(dir) = path.parent() {
                    self.set_folder(dir.to_path_buf());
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

    /// 把当前画板保存进正在浏览的文件夹。
    pub fn save_into_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .file_path
            .as_ref()
            .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().trim_end_matches(".easylogo").to_string()))
            .unwrap_or_else(|| "logo".to_string());
        let rx = cx.prompt_for_new_path(&self.folder, Some(&format!("{name}{PROJECT_EXT}")));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let _ = this.update_in(cx, |ws, window, cx| ws.write_project(&path, window, cx));
        })
        .detach();
    }

    pub fn toggle_files(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.show_files = !self.show_files;
        self.app_state.show_files = self.show_files;
        self.app_state.save();
        cx.notify();
    }

    pub fn render_files(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, list_hover, list_active, bg) =
            (theme.border, theme.muted_foreground, theme.list_hover, theme.list_active, theme.background);
        let label = files::dir_label(&self.folder);
        let dir_text = self.folder.display().to_string();
        let current = self.file_path.clone();
        let dirty = self.dirty;
        let empty = self.files.is_empty();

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
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(dir_text.clone()).build(window, cx)
                    })
                    .child(label),
            )
            .child(
                Button::new("files-new")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(Lucide::FilePlus))
                    .tooltip("把当前画板保存到这个文件夹")
                    .on_click(cx.listener(|this, _, window, cx| this.save_into_folder(window, cx))),
            )
            .child(
                Button::new("files-refresh")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(Lucide::RotateCw))
                    .tooltip("刷新")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reload_folder();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("files-open-dir")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(Lucide::FolderOpen))
                    .tooltip("选择其他文件夹")
                    .on_click(cx.listener(|this, _, window, cx| this.choose_folder(window, cx))),
            );

        let rows: Vec<AnyElement> = self
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let is_current = current.as_ref() == Some(&f.path);
                let modified = f.modified.map(format_time).unwrap_or_default();
                let thumb = f.thumb.clone();
                let has_thumb = thumb.is_some();
                let path = f.path.clone();
                let name = f.name.clone();
                h_flex()
                    .id(ElementId::NamedInteger("file".into(), i as u64))
                    .items_center()
                    .gap_2()
                    .p_1p5()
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
                                        d.child(div().size(px(6.0)).rounded_full().bg(theme.primary))
                                    }),
                            )
                            .child(div().text_xs().text_color(muted).child(modified)),
                    )
                    .into_any_element()
            })
            .collect();

        let body = if empty {
            v_flex()
                .p_3()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("这个文件夹里还没有 {PROJECT_EXT} 文件。")),
                )
                .child(
                    Button::new("files-save-here")
                        .outline()
                        .xsmall()
                        .icon(Icon::new(Lucide::Save))
                        .label("把当前画板保存到这里")
                        .on_click(cx.listener(|this, _, window, cx| this.save_into_folder(window, cx))),
                )
                .into_any_element()
        } else {
            v_flex()
                .id("file-list")
                .track_scroll(&self.files_scroll)
                .overflow_y_scroll()
                .flex_1()
                .min_h_0()
                .py_1()
                .gap_1()
                .children(rows)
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
