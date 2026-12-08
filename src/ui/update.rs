//! 自动更新的界面接入：后台检查与下载、标题栏的状态图标、确认后安装并重启。
//!
//! 检查和下载都是阻塞的网络请求，放在独立线程里跑，结果经通道回传；界面只维护
//! [`UpdateState`]。检查、下载或验签失败一律不提示（回到 [`UpdateState::Idle`]），
//! 等下一次定时检查再试。

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::dialog::DialogButtonProps;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::WindowExt;
use gpui_kit::*;

use crate::export::project;
use crate::updater::{self, UpdateCandidate, UpdateResult};
use crate::ui::workspace::Workspace;

/// 运行中每隔多久检查一次更新（启动时的第一次检查另算）。
pub(crate) const CHECK_INTERVAL: Duration = Duration::from_secs(2 * 3600);

/// 自动更新在界面上的状态。没有新版本、正在检查、检查或下载失败时都不显示图标。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    Idle,
    /// 正在后台取清单、比较版本。
    Checking,
    /// 发现新版本，正在后台下载。
    Downloading { version: String },
    /// 已下载并通过验签，等用户确认后安装。
    Ready { version: String, artifact: PathBuf },
}

impl UpdateState {
    /// 检查结束后的状态；有新版本时连同要下载的更新一起返回。
    fn checked(
        result: Result<Option<UpdateCandidate>, String>,
    ) -> (UpdateState, Option<UpdateCandidate>) {
        match result {
            Ok(Some(candidate)) => (
                UpdateState::Downloading {
                    version: candidate.version.clone(),
                },
                Some(candidate),
            ),
            // 已是最新；或者离线、清单异常——不打扰，等下一次定时检查
            Ok(None) | Err(_) => (UpdateState::Idle, None),
        }
    }

    /// 下载结束后的状态。下载中断或验签失败时回到空闲，下次检查会重新下载。
    fn downloaded(result: Result<UpdateResult, String>) -> UpdateState {
        match result {
            Ok(update) => UpdateState::Ready {
                version: update.version,
                artifact: update.artifact,
            },
            Err(_) => UpdateState::Idle,
        }
    }

    /// 下载完成、等待安装的更新包路径。
    fn ready_artifact(&self) -> Option<&Path> {
        match self {
            UpdateState::Ready { artifact, .. } => Some(artifact),
            _ => None,
        }
    }
}

impl Workspace {
    /// 启动时调用：清理上次留下的更新文件，立即检查一次，之后定时再查。
    pub(crate) fn start_update_checks(&mut self, cx: &mut Context<Self>) {
        updater::cleanup_old();
        self.start_update_check(cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK_INTERVAL).await;
                if this.update(cx, |ws, cx| ws.start_update_check(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// 后台检查更新。正在检查、下载或已待安装时不再重复检查。
    fn start_update_check(&mut self, cx: &mut Context<Self>) {
        if self.update_state != UpdateState::Idle {
            return;
        }
        self.update_state = UpdateState::Checking;
        cx.notify();
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(updater::check_for_update());
        });
        cx.spawn(async move |this, cx| {
            // 发送端随线程结束而释放，所以总能等到结果（线程异常退出时是 Err）
            let result = rx.await.unwrap_or_else(|_| Err("更新检查没有返回结果".into()));
            let _ = this.update(cx, |ws, cx| ws.on_update_checked(result, cx));
        })
        .detach();
    }

    fn on_update_checked(
        &mut self,
        result: Result<Option<UpdateCandidate>, String>,
        cx: &mut Context<Self>,
    ) {
        let (state, candidate) = UpdateState::checked(result);
        self.update_state = state;
        if let Some(candidate) = candidate {
            self.start_update_download(candidate, cx);
        }
        cx.notify();
    }

    fn start_update_download(&mut self, candidate: UpdateCandidate, cx: &mut Context<Self>) {
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(updater::download_update(&candidate));
        });
        cx.spawn(async move |this, cx| {
            let result = rx.await.unwrap_or_else(|_| Err("更新下载没有返回结果".into()));
            let _ = this.update(cx, |ws, cx| {
                ws.update_state = UpdateState::downloaded(result);
                cx.notify();
            });
        })
        .detach();
    }

    /// 是否有对话回合还在进行（包括切到后台的）。
    fn agent_running(&self) -> bool {
        self.runs.values().any(|r| r.busy)
    }

    /// 点击标题栏的更新图标：先让用户确认，再替换程序并重启。
    pub(crate) fn confirm_update(&self, window: &mut Window, cx: &mut Context<Self>) {
        let UpdateState::Ready { version, .. } = &self.update_state else {
            return;
        };
        let mut description = format!("新版本 {version} 已下载完成，安装后将重新启动应用。");
        if self.agent_running() {
            description.push_str("Agent 正在设计，需要先停止它才能安装。");
        } else if self.dirty {
            description.push_str(if self.file_path.is_some() {
                "当前文档有未保存的修改，重启前会先保存。"
            } else {
                "当前文档还没有保存到文件，点击安装后会先提示保存。"
            });
        }
        let entity = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let description = description.clone();
            alert
                .title("安装更新")
                .description(description)
                .show_cancel(true)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("安装并重启")
                        .cancel_text("取消")
                        .on_ok(move |_, window, cx| {
                        entity.update(cx, |ws, cx| ws.install_update(window, cx));
                        true
                    }),
                )
        });
    }

    /// 用户确认后安装：先保存未保存的修改，再替换程序并重启（成功后本进程退出）。
    fn install_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 与画布编辑的规则一致：Agent 设计期间不打断
        if self.agent_running() {
            window.push_notification(
                Notification::warning("Agent 正在设计，请等它完成或先停止，再安装更新"),
                cx,
            );
            return;
        }
        if self.dirty {
            let Some(path) = self.file_path.clone() else {
                // 还没有文件名的文档：先另存；放弃保存就留在应用里
                let rx = cx.prompt_for_new_path(
                    &self.default_dir(),
                    Some(&format!("logo{}", project::PROJECT_EXT)),
                );
                cx.spawn_in(window, async move |this, cx| {
                    let Ok(Ok(Some(path))) = rx.await else {
                        return;
                    };
                    let _ = this.update_in(cx, |ws, window, cx| {
                        ws.write_project(&path, window, cx);
                        if !ws.dirty {
                            ws.apply_update(window, cx);
                        }
                    });
                })
                .detach();
                return;
            };
            self.write_project(&path, window, cx);
            // 保存失败时错误已经提示过，留在应用里
            if self.dirty {
                return;
            }
        }
        self.apply_update(window, cx);
    }

    fn apply_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(artifact) = self.update_state.ready_artifact() else {
            return;
        };
        let artifact = artifact.to_path_buf();
        if !artifact.exists() {
            // 更新包被清理掉了（磁盘清理软件、另一个实例启动时）：重新下载
            self.update_state = UpdateState::Idle;
            window.push_notification(Notification::info("更新包已失效，正在重新下载"), cx);
            self.start_update_check(cx);
            return;
        }
        match updater::apply(&artifact) {
            // 成功时不返回：程序已替换，新实例已启动
            Ok(()) => {}
            Err(e) => window.push_notification(Notification::error(format!("安装更新失败：{e}")), cx),
        }
    }
}

#[cfg(test)]
mod tests {
    // 不用 `use super::*`：上层通配引入了 gpui_kit，其中的 `test` 宏会盖住内建的 `#[test]`
    use super::{UpdateCandidate, UpdateState};
    use crate::updater::UpdateResult;
    use std::path::{Path, PathBuf};

    fn candidate() -> UpdateCandidate {
        UpdateCandidate {
            version: "0.3.0".into(),
            notes: String::new(),
            url: "https://example.invalid/onelogo.zip".into(),
            signature: "sig".into(),
        }
    }

    #[test]
    fn check_finding_a_release_starts_the_download() {
        let (state, next) = UpdateState::checked(Ok(Some(candidate())));
        assert_eq!(state, UpdateState::Downloading { version: "0.3.0".into() });
        assert_eq!(next.map(|c| c.version).as_deref(), Some("0.3.0"));
    }

    #[test]
    fn failed_or_up_to_date_check_is_quiet() {
        assert_eq!(UpdateState::checked(Ok(None)), (UpdateState::Idle, None));
        let (state, next) = UpdateState::checked(Err("获取更新清单失败".into()));
        assert_eq!(state, UpdateState::Idle);
        assert!(next.is_none());
    }

    #[test]
    fn downloaded_package_waits_for_the_user() {
        let state = UpdateState::downloaded(Ok(UpdateResult {
            version: "0.3.0".into(),
            notes: String::new(),
            artifact: PathBuf::from("onelogo.exe.update-7.zip"),
        }));
        assert_eq!(
            state.ready_artifact(),
            Some(Path::new("onelogo.exe.update-7.zip"))
        );
    }

    #[test]
    fn failed_download_is_quiet() {
        let state = UpdateState::downloaded(Err("签名验证失败".into()));
        assert_eq!(state, UpdateState::Idle);
        assert!(state.ready_artifact().is_none());
    }
}
