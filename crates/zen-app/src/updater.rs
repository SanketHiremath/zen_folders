//! Update checks, download/verify/stage, banner and relaunch (engine in `zen-update`).

use zen_core::i18n::{tr, trf};
use crate::actions::{CheckForUpdates, ToggleAutoUpdate};
use crate::theme::Theme;
use crate::workspace::Workspace;
use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, PromptLevel, Window};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zen_update::{Config, Release, UpdateError};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const FIRST_CHECK: Duration = Duration::from_secs(10);
const INTERVAL: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Debug, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    Available(Release),
    Downloading(Release, f32),
    Verifying(Release),
    Ready(Release, PathBuf),
    Error(String),
}

/// The installed bundle this process runs from (None for `cargo run`).
fn current_app() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(PathBuf::from)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Workspace {
    pub fn update_config() -> Config {
        if cfg!(test) {
            Config { repo: None, public_key: None, api_base: String::new() }
        } else {
            Config::from_env()
        }
    }

    /// Background checks: once shortly after launch, then daily (when enabled and configured).
    pub fn start_update_timer(&mut self, cx: &mut Context<Self>) {
        if !self.update_cfg.can_check() {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                let go = this.update(cx, |ws, _| ws.state.auto_update).unwrap_or(false);
                if go {
                    let _ = this.update(cx, |ws, cx| ws.check_updates(false, None, cx));
                }
                cx.background_executor().timer(INTERVAL).await;
            }
        })
        .detach();
    }

    pub fn check_updates(&mut self, manual: bool, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if !self.update_cfg.can_check() {
            if manual {
                if let Some(w) = window {
                    drop(w.prompt(PromptLevel::Info, tr("Update checks are turned off for this build"), Some(tr("This build was made with an empty ZEN_UPDATE_REPO.")), &[tr("OK")], cx));
                }
            }
            return;
        }
        if matches!(self.update, UpdateState::Checking | UpdateState::Downloading(..) | UpdateState::Verifying(_)) {
            return;
        }
        self.update = UpdateState::Checking;
        cx.notify();
        let cfg = self.update_cfg.clone();
        let etag = if manual { None } else { self.state.update_etag.clone() };
        let task = cx.background_executor().spawn(async move { zen_update::check(&cfg, CURRENT, etag.as_deref()) });
        let window_handle = window.map(|w| w.window_handle());
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |ws, cx| {
                ws.state.last_update_check = Some(now());
                let outcome: Result<Option<Release>, UpdateError> = match res {
                    Ok(r) => {
                        if r.etag.is_some() {
                            ws.state.update_etag = r.etag;
                        }
                        Ok(r.release.filter(|rel| manual || zen_update::should_offer(rel, CURRENT, ws.state.skipped_version.as_deref())))
                    }
                    Err(e) => Err(e),
                };
                ws.persist(cx);
                match outcome {
                    Ok(Some(rel)) => ws.update = UpdateState::Available(rel),
                    Ok(None) => {
                        ws.update = UpdateState::Idle;
                        if manual {
                            ws.notify_dialog(window_handle, tr("You're up to date"), &trf("Zen Folders {0} is the newest version.", &[&CURRENT]), cx);
                        }
                    }
                    Err(e) => {
                        ws.update = UpdateState::Idle;
                        if manual {
                            ws.notify_dialog(window_handle, tr("Couldn't check for updates"), &e.to_string(), cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn notify_dialog(&self, window: Option<gpui::AnyWindowHandle>, title: &str, detail: &str, cx: &mut Context<Self>) {
        let (title, detail) = (title.to_string(), detail.to_string());
        if let Some(h) = window {
            let _ = h.update(cx, |_, w, cx| drop(w.prompt(PromptLevel::Info, &title, Some(&detail), &[tr("OK")], cx)));
        }
    }

    /// Download → verify → stage; then offer "Relaunch now".
    /// Whether the banner can offer in-app install (signed release + key) or only a download link.
    pub fn can_install_update(&self) -> bool {
        matches!(&self.update, UpdateState::Available(rel) if self.update_cfg.can_install(rel))
    }

    /// Opens the release page so the user can download the new version themselves.
    pub fn open_download_page(&mut self, cx: &mut Context<Self>) {
        if let UpdateState::Available(rel) = &self.update {
            if !cfg!(test) {
                let _ = zen_mac::open(std::path::Path::new(&rel.page_url));
            }
        }
        self.update = UpdateState::Idle;
        cx.notify();
    }

    pub fn install_update(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Available(rel) = self.update.clone() else { return };
        if !self.update_cfg.can_install(&rel) {
            self.open_download_page(cx);
            return;
        }
        let Some(app) = current_app() else {
            self.update = UpdateState::Error(tr("Updates only work in the installed Zen Folders app").into());
            cx.notify();
            return;
        };
        let Some(key) = self.update_cfg.public_key else { return };
        self.update = UpdateState::Downloading(rel.clone(), 0.0);
        cx.notify();
        let (tx, rx) = async_channel::unbounded::<f32>();
        let cancel = Arc::new(AtomicBool::new(false));
        let rel2 = rel.clone();
        let task = cx.background_executor().spawn(async move {
            let d = zen_update::download(&rel2, &zen_update::cache_dir(), &mut |done, total| {
                if total > 0 {
                    let _ = tx.try_send(done as f32 / total as f32);
                }
            }, &cancel)?;
            let verified = zen_update::verify(&d.dmg, &d.sha256, &d.signature, &key);
            if verified.is_err() {
                let _ = std::fs::remove_file(&d.dmg);
                return Err(UpdateError::Verification);
            }
            let staged = zen_update::stage(&d.dmg, &app, &rel2.version.to_string());
            let _ = std::fs::remove_file(&d.dmg);
            staged
        });
        cx.spawn(async move |this, cx| {
            let progress = cx.spawn({
                let this = this.clone();
                let rel = rel.clone();
                async move |cx| {
                    while let Ok(f) = rx.recv().await {
                        let _ = this.update(cx, |ws, cx| {
                            ws.update = if f >= 1.0 { UpdateState::Verifying(rel.clone()) } else { UpdateState::Downloading(rel.clone(), f) };
                            cx.notify();
                        });
                    }
                }
            });
            let res = task.await;
            drop(progress);
            let _ = this.update(cx, |ws, cx| {
                ws.update = match res {
                    Ok(staged) => UpdateState::Ready(rel, staged),
                    Err(UpdateError::Permission) => {
                        let _ = zen_mac::open(std::path::Path::new(&rel.page_url));
                        UpdateState::Error(UpdateError::Permission.to_string())
                    }
                    Err(e) => UpdateState::Error(e.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Saves state, hands the swap to the helper, and quits.
    pub fn relaunch_into_update(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Ready(_, staged) = self.update.clone() else { return };
        let Some(app) = current_app() else { return };
        self.save_now();
        match zen_update::install(&staged, &app, std::process::id(), true) {
            Ok(()) => cx.quit(),
            Err(e) => {
                self.update = UpdateState::Error(e.to_string());
                cx.notify();
            }
        }
    }

    pub fn skip_update(&mut self, cx: &mut Context<Self>) {
        if let UpdateState::Available(rel) = &self.update {
            self.state.skipped_version = Some(rel.version.to_string());
            self.persist(cx);
        }
        self.update = UpdateState::Idle;
        cx.notify();
    }

    pub fn dismiss_update(&mut self, cx: &mut Context<Self>) {
        self.update = UpdateState::Idle;
        cx.notify();
    }

    pub(crate) fn check_for_updates_action(&mut self, _: &CheckForUpdates, window: &mut Window, cx: &mut Context<Self>) {
        self.check_updates(true, Some(window), cx);
    }

    pub(crate) fn toggle_auto_update(&mut self, _: &ToggleAutoUpdate, _: &mut Window, cx: &mut Context<Self>) {
        self.state.auto_update = !self.state.auto_update;
        let msg = if self.state.auto_update { tr("Automatic update checks are on") } else { tr("Automatic update checks are off") };
        self.show_banner(msg.into(), cx);
        self.persist(cx);
    }

    /// Slim banner under the tab strip while an update is available or in progress.
    pub fn render_update_banner(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let link = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .when(primary, |d| d.bg(t.accent).text_color(t.accent_text))
                .when(!primary, |d| d.text_color(t.accent).hover(|s| s.bg(t.hover)))
                .child(label)
        };
        let (message, actions): (String, Vec<AnyElement>) = match &self.update {
            UpdateState::Idle | UpdateState::Checking => return None,
            UpdateState::Available(rel) => {
                let page = rel.page_url.clone();
                (
                    trf("Zen Folders {0} is available.", &[&rel.version]),
                    vec![
                        link("upd-notes", tr("Release notes"), false).on_click(move |_, _, _| {
                            let _ = zen_mac::open(std::path::Path::new(&page));
                        }).into_any_element(),
                        if self.can_install_update() {
                            link("upd-install", tr("Install and relaunch"), true).on_click(cx.listener(|ws, _, _, cx| ws.install_update(cx))).into_any_element()
                        } else {
                            link("upd-download", tr("Download"), true).on_click(cx.listener(|ws, _, _, cx| ws.open_download_page(cx))).into_any_element()
                        },
                        link("upd-later", tr("Later"), false).on_click(cx.listener(|ws, _, _, cx| ws.dismiss_update(cx))).into_any_element(),
                        link("upd-skip", tr("Skip this version"), false).on_click(cx.listener(|ws, _, _, cx| ws.skip_update(cx))).into_any_element(),
                    ],
                )
            }
            UpdateState::Downloading(rel, f) => (trf("Downloading Zen Folders {0}… {1}%", &[&rel.version, &((f * 100.0) as u32)]), vec![]),
            UpdateState::Verifying(rel) => (trf("Verifying Zen Folders {0}…", &[&rel.version]), vec![]),
            UpdateState::Ready(rel, _) => (
                trf("Zen Folders {0} is ready. Restart it to finish updating.", &[&rel.version]),
                vec![link("upd-relaunch", tr("Relaunch now"), true).on_click(cx.listener(|ws, _, _, cx| ws.relaunch_into_update(cx))).into_any_element()],
            ),
            UpdateState::Error(e) => (
                e.clone(),
                vec![link("upd-dismiss", tr("Dismiss"), false).on_click(cx.listener(|ws, _, _, cx| ws.dismiss_update(cx))).into_any_element()],
            ),
        };
        Some(
            div()
                .h(px(32.))
                .px_3()
                .flex()
                .items_center()
                .gap_2()
                .bg(t.selection)
                .border_b_1()
                .border_color(t.border)
                .text_sm()
                .text_color(t.text)
                .child(div().font_weight(FontWeight::MEDIUM).child(message))
                .child(div().flex_1())
                .children(actions)
                .into_any_element(),
        )
    }
}
