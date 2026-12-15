//! Floating UI: context menus, file-operation progress, conflict dialog, properties, and the
//! Workspace's root `Render` impl.

use crate::fit_text::fit_text;
use zen_core::i18n::{tr, trf, trn};
use crate::assets::icon;
use crate::icons::{self, IconKey};
use crate::theme::{theme, Theme};
use crate::workspace::{JobView, Workspace};
use gpui::{
    anchored, deferred, div, img, prelude::*, px, svg, AnyElement, Context, FontWeight, MouseButton,
    Window,
};
use zen_core::format;
use zen_ops::{ConflictChoice, ConflictReply, JobKind};

impl Workspace {
    fn render_menu(&self, t: &Theme, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref().filter(|m| !m.native)?;
        let el = div()
            .id("context-menu")
            .debug_selector(|| "context-menu".into())
            .occlude()
            .min_w(px(220.))
            .max_w(px(360.))
            // A menu longer than the window scrolls instead of running off the bottom.
            .max_h(window.viewport_size().height - px(16.))
            .overflow_y_scroll()
            .py_1()
            .rounded_lg()
            .border_1()
            .border_color(t.border)
            .bg(t.popover)
            .shadow_lg()
            .text_sm()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .children(menu.items.iter().enumerate().map(|(ix, item)| {
                if item.handler.is_none() {
                    return div().my_1().h(px(1.)).bg(t.divider).into_any_element();
                }
                let fg = if item.enabled { t.text } else { t.text_faint };
                div()
                    .id(("menu-item", ix))
                    .when(ix + 1 == menu.items.len(), |d| d.debug_selector(|| "menu-item-last".into()))
                    .mx_1()
                    .h(px(28.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .text_color(fg)
                    .when(item.enabled, |d| d.hover(|s| s.bg(t.accent).text_color(t.accent_text)).cursor_pointer())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.run_menu_item(ix, window, cx)))
                    .child(div().w(px(14.)).child(if item.checked { "✓" } else { "" }))
                    .child(div().flex_1().overflow_hidden().child(fit_text(item.label.clone())))
                    .when_some(item.shortcut.clone(), |d, k| d.child(div().text_xs().opacity(0.6).child(k)))
                    .into_any_element()
            }));
        Some(deferred(anchored().position(menu.position).snap_to_window_with_margin(px(8.)).child(el)).with_priority(2).into_any_element())
    }

    fn render_jobs(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Quick operations (rename/new) never show a card; others appear once they run >300 ms
        // or need attention.
        let visible: Vec<&JobView> = self
            .jobs
            .iter()
            .filter(|j| !matches!(j.job.kind, JobKind::Rename { .. } | JobKind::RenameMany { .. } | JobKind::NewFolder { .. } | JobKind::NewFile { .. }))
            .filter(|j| j.started.elapsed().as_millis() > 300 || j.conflict.is_some() || j.summary.as_ref().is_some_and(|s| !s.failures.is_empty()))
            .collect();
        if visible.is_empty() {
            return None;
        }
        Some(
            div()
                .absolute()
                .right(px(16.))
                .bottom(px(40.))
                .w(px(380.))
                .flex()
                .flex_col()
                .gap_2()
                .children(visible.into_iter().map(|j| self.render_job_card(j, t, cx)))
                .into_any_element(),
        )
    }

    fn render_job_card(&self, j: &JobView, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = j.handle.id;
        let p = &j.progress;
        let frac = if p.bytes_total > 0 {
            p.bytes_done as f32 / p.bytes_total as f32
        } else if p.items_total > 0 {
            p.items_done as f32 / p.items_total as f32
        } else {
            0.0
        };
        let speed = j.speed();
        let eta = if speed > 1.0 && p.bytes_total > p.bytes_done {
            let secs = ((p.bytes_total - p.bytes_done) as f64 / speed) as u64;
            format!(" · {}", if secs >= 60 { trf("about {0} min left", &[&(secs / 60 + 1)]) } else { trf("about {0} s left", &[&secs]) })
        } else {
            String::new()
        };
        let paused = j.handle.is_paused();
        let finished = j.summary.is_some();
        let failures = j.summary.as_ref().map(|s| s.failures.clone()).unwrap_or_default();
        let max_speed = j.speed_history.iter().cloned().fold(1.0f32, f32::max);

        let status = if !failures.is_empty() {
            trf("{0} item(s) couldn't be processed", &[&failures.len()])
        } else if finished {
            tr("Done").to_string()
        } else {
            format!(
                "{}{}{}",
                trf("{0}% · {1} of {2} items", &[&((frac * 100.0) as u32), &p.items_done, &p.items_total]),
                if speed > 1.0 { format!(" · {}/s", format::size_human(speed as u64)) } else { String::new() },
                eta
            )
        };

        div()
            .id(("job", id as usize))
            .occlude()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(t.border)
            .bg(t.popover)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().overflow_hidden().text_sm().font_weight(FontWeight::MEDIUM).text_color(t.text).child(fit_text(j.title.clone())))
                    .when(!finished, |d| {
                        let h1 = j.handle.clone();
                        d.child(
                            crate::chrome::icon_button(("job-pause", id as usize), if paused { "play" } else { "pause" }, true, t)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    h1.set_paused(!h1.is_paused());
                                    cx.notify();
                                })),
                        )
                    })
                    .child(crate::chrome::icon_button(("job-close", id as usize), "close", true, t).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(j) = this.jobs.iter().find(|j| j.handle.id == id) {
                            j.handle.cancel();
                        }
                        this.dismiss_job(id, cx);
                    }))),
            )
            // Speed graph (Explorer-style), drawn as bars.
            .when(!finished && j.job.kind != JobKind::Trash, |d| {
                d.child(
                    div()
                        .h(px(36.))
                        .flex()
                        .items_end()
                        .gap_px()
                        .rounded_sm()
                        .bg(t.capacity_track.opacity(0.5))
                        .overflow_hidden()
                        .children(j.speed_history.iter().map(|s| {
                            div().flex_1().bg(t.accent.opacity(0.55)).h(gpui::relative((s / max_speed).clamp(0.02, 1.0)))
                        })),
                )
            })
            .child(crate::folder_view::capacity_bar(if finished { 1.0 } else { frac }, t))
            .child(div().text_xs().text_color(if failures.is_empty() { t.text_muted } else { t.danger }).child(status))
            .when(!failures.is_empty(), |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(t.text_muted)
                        .flex()
                        .flex_col()
                        .children(failures.iter().take(4).map(|(p, why)| {
                            format!("{}: {why}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                        })),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .justify_end()
                        .child(button("job-retry", tr("Retry"), true, t).on_click(cx.listener(move |this, _, _, cx| this.retry_job(id, cx))))
                        .child(button("job-dismiss", tr("Dismiss"), false, t).on_click(cx.listener(move |this, _, _, cx| this.dismiss_job(id, cx)))),
                )
            })
            .into_any_element()
    }

    fn render_conflict(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let j = self.jobs.iter().find(|j| j.conflict.is_some())?;
        let req = j.conflict.as_ref()?;
        let id = j.handle.id;
        let name = req.dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let dest_label = req.dst.parent().map(|p| self.path_label(p)).unwrap_or_default();
        let detail = |label: &str, size: u64, m: Option<std::time::SystemTime>| {
            trf("{0}: {1} · modified {2}", &[&label, &if req.is_dir { tr("folder").to_string() } else { format::size_human(size) }, &format::date(m)])
        };
        let option = |ix: usize, title: &'static str, sub: String, choice: ConflictChoice, cx: &mut Context<Self>| {
            div()
                .id(("conflict-opt", ix))
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(t.divider)
                .hover(|s| s.bg(t.hover).border_color(t.accent))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let all = this.conflict_apply_all;
                    this.resolve_conflict(id, ConflictReply { choice, apply_to_all: all }, cx);
                }))
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(t.text).child(title))
                .child(div().text_xs().text_color(t.text_muted).child(sub))
        };
        let all = self.conflict_apply_all;
        Some(modal(
            t,
            div()
                .w(px(460.))
                .p_5()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(tr("Replace or skip files")))
                .child(div().text_sm().text_color(t.text_muted).child(trf("The destination \"{0}\" already has an item named \"{1}\".", &[&dest_label, &name])))
                .child(option(0, if req.is_dir { tr("Merge the folders") } else { tr("Replace the file in the destination") }, detail(tr("Incoming"), req.src_size, req.src_modified), ConflictChoice::Replace, cx))
                .child(option(1, tr("Skip this item"), detail(tr("Existing"), req.dst_size, req.dst_modified), ConflictChoice::Skip, cx))
                .child(option(2, tr("Keep both"), tr("The incoming item will be renamed, e.g. \"name (2)\"").into(), ConflictChoice::KeepBoth, cx))
                .child(
                    div()
                        .id("apply-all")
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .text_color(t.text)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.conflict_apply_all = !this.conflict_apply_all;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .size(px(16.))
                                .rounded_sm()
                                .border_1()
                                .border_color(if all { t.accent } else { t.input_border })
                                .bg(if all { t.accent } else { t.input_bg })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_xs()
                                .text_color(t.accent_text)
                                .child(if all { "✓" } else { "" }),
                        )
                        .child(tr("Do this for all conflicts")),
                )
                .child(div().flex().justify_end().child(button("conflict-cancel", tr("Cancel operation"), false, t).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(j) = this.jobs.iter().find(|j| j.handle.id == id) {
                        j.handle.cancel();
                    }
                    this.dismiss_job(id, cx);
                }))))
                .into_any_element(),
            cx,
        ))
    }

    fn render_props(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.props.as_ref()?;
        let icon_el = match d.icon_path.clone().map(IconKey::Path).and_then(|k| icons::icon(&k, cx)) {
            Some(im) => img(im).size(px(48.)).into_any_element(),
            None => svg().path(icon("properties")).size(px(40.)).text_color(t.text_muted).into_any_element(),
        };
        let size = match d.size {
            Some((bytes, files, folders)) => {
                // The folder being described isn't counted as one of its own.
                let folders = folders.saturating_sub(u64::from(d.kind == tr("File folder")));
                trf(
                    "{0} ({1} bytes) — {2}, {3}",
                    &[
                        &format::size_human(bytes),
                        &format::group_thousands(bytes),
                        &trn(files, "{0} file", "{0} files"),
                        &trn(folders, "{0} folder", "{0} folders"),
                    ],
                )
            }
            None => tr("Calculating…").into(),
        };
        let row = |k: &str, v: String| {
            div()
                .flex()
                .gap_3()
                .text_sm()
                .child(div().w(px(90.)).flex_none().text_color(t.text_muted).child(k.to_string()))
                .child(div().flex_1().min_w_0().text_color(t.text).child(v))
        };
        Some(modal(
            t,
            div()
                .w(px(440.))
                .p_5()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().flex().items_center().gap_3().child(icon_el).child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(t.text).overflow_hidden().child(fit_text(d.title.clone()))))
                .child(div().h(px(1.)).bg(t.divider))
                .child(row(tr("Type"), d.kind.clone()))
                .child(row(tr("Location"), d.location.clone()))
                .child(row(tr("Size"), size))
                .child(div().h(px(1.)).bg(t.divider))
                .child(row(tr("Created"), format::date(d.created)))
                .child(row(tr("Modified"), format::date(d.modified)))
                .child(div().flex().justify_end().child(button("props-ok", tr("OK"), true, t).on_click(cx.listener(|this, _, _, cx| this.close_props(cx)))))
                .into_any_element(),
            cx,
        ))
    }
}

pub(crate) fn button(id: &'static str, label: &'static str, primary: bool, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .text_sm()
        .cursor_pointer()
        .when(primary, |d| d.bg(t.accent).text_color(t.accent_text).hover(|s| s.opacity(0.9)))
        .when(!primary, |d| d.border_1().border_color(t.border).text_color(t.text).hover(|s| s.bg(t.hover)))
        .child(label)
}

pub(crate) fn modal(t: &Theme, content: AnyElement, _cx: &mut Context<Workspace>) -> AnyElement {
    deferred(
        div()
            .id("modal-backdrop")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(t.overlay)
            .child(div().id("modal").occlude().rounded_xl().border_1().border_color(t.border).bg(t.popover).shadow_lg().child(content)),
    )
    .with_priority(1)
    .into_any_element()
}

impl Workspace {
    /// Folder area: one view, or two panes side by side, plus the drag-to-split drop zone.
    fn render_content(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let body: AnyElement = match self.split() {
            None => div().size_full().child(self.view(cx)).into_any_element(),
            Some(s) => {
                let pane = |ix: usize, is_right: bool, cx: &mut Context<Self>| {
                    let focused = ix == self.active;
                    let title = self.tab_title_cx(ix, cx);
                    let view = self.tabs[ix].view.clone();
                    div()
                        .id(("pane", ix))
                        .h_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .border_2()
                        .border_color(if focused { t.accent.opacity(0.7) } else { gpui::transparent_black() })
                        .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                            if this.active != ix {
                                this.activate_tab(ix, window, cx);
                            }
                        }))
                        .child(
                            div()
                                .h(px(26.))
                                .flex_none()
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_2()
                                .bg(if focused { t.selection } else { t.toolbar })
                                .border_b_1()
                                .border_color(t.divider)
                                .text_xs()
                                .text_color(if focused { t.text } else { t.text_muted })
                                .child(svg().path(icon(if is_right { "pane" } else { "view" })).size(px(12.)).text_color(if focused { t.accent } else { t.text_faint }))
                                .child(div().flex_1().min_w_0().overflow_hidden().child(fit_text(title)))
                                .when(is_right, |d| {
                                    d.child(
                                        div()
                                            .id("close-split")
                                            .size(px(18.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded_sm()
                                            .hover(|s| s.bg(t.hover))
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                            .on_click(cx.listener(|this, _, window, cx| this.unsplit(window, cx)))
                                            .child(svg().path(icon("close")).size(px(10.)).text_color(t.text_muted)),
                                    )
                                }),
                        )
                        .child(div().flex_1().min_h_0().child(view))
                };
                div()
                    .size_full()
                    .flex()
                    .child(pane(s.left, false, cx).flex_basis(gpui::relative(s.ratio)).flex_grow().flex_shrink())
                    .child(
                        div()
                            .id("split-divider")
                            .w(px(5.))
                            .h_full()
                            .flex_none()
                            .cursor_col_resize()
                                .bg(t.bg)
                            .child(div().mx_auto().w(px(1.)).h_full().bg(t.border))
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                                this.split_resizing = true;
                                cx.stop_propagation();
                            })),
                    )
                    .child(pane(s.right, true, cx).flex_basis(gpui::relative(1.0 - s.ratio)).flex_grow().flex_shrink())
                    .into_any_element()
            }
        };
        let accent = t.accent;
        div()
            .id("content")
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .on_drag_move::<crate::chrome::DraggedTab>(cx.listener(|this, ev: &gpui::DragMoveEvent<crate::chrome::DraggedTab>, _, cx| {
                let b = ev.bounds;
                let inside = b.contains(&ev.event.position);
                let hot = inside && ev.event.position.x > b.origin.x + b.size.width * 0.66;
                if hot != this.snap_hint {
                    this.snap_hint = hot;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, tab: &crate::chrome::DraggedTab, window, cx| {
                if std::mem::take(&mut this.snap_hint) {
                    this.snap_tab_right(tab.ix, window, cx);
                }
            }))
            .child(body)
            .when(self.snap_hint, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .w(gpui::relative(0.34))
                        .p_2()
                        .child(
                            div()
                                .size_full()
                                .rounded_lg()
                                .border_2()
                                .border_color(accent)
                                .bg(accent.opacity(0.12))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_sm()
                                .text_color(accent)
                                .child(tr("Drop to open side by side")),
                        ),
                )
            })
            .into_any_element()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let view = self.view(cx);
        let root = div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.base)
            .text_color(t.text)
            .font_family(".SystemUIFont")
            // Behind everything else, which is see-through when an image is set.
            .when_some(self.state.appearance.image.clone(), |d, path| {
                d.child(img(path).absolute().top_0().left_0().size_full().object_fit(gpui::ObjectFit::Cover))
            });
        let root = self
            .register_actions(root, cx)
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, window, cx| {
                if ev.pressed_button != Some(gpui::MouseButton::Left) {
                    this.sidebar_resizing = None;
                    this.split_resizing = false;
                }
                if let Some((x0, w0)) = this.sidebar_resizing {
                    this.state.sidebar_width = (w0 + f32::from(ev.position.x - x0)).clamp(crate::state::SIDEBAR_MIN, crate::state::SIDEBAR_MAX);
                    cx.notify();
                }
                if this.split_resizing && this.split().is_some() {
                    let left = this.state.sidebar_width + 5.;
                    let right_pane = if this.state.right_pane != crate::state::RightPane::Off { this.state.pane_width + 5. } else { 0. };
                    let width = (f32::from(window.viewport_size().width) - left - right_pane).max(1.);
                    this.set_split_ratio((f32::from(ev.position.x) - left) / width);
                    cx.notify();
                }
                if let Some((x0, w0)) = this.pane_resizing {
                    if ev.pressed_button == Some(gpui::MouseButton::Left) {
                        this.state.pane_width = (w0 - f32::from(ev.position.x - x0)).clamp(220., 900.);
                        cx.notify();
                    } else {
                        this.pane_resizing = None;
                    }
                }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                let resized = this.pane_resizing.take().is_some() | this.sidebar_resizing.take().is_some() | std::mem::take(&mut this.split_resizing);
                if resized {
                    this.persist(cx);
                }
                if std::mem::take(&mut this.snap_hint) {
                    cx.notify();
                }
            }));
        root.child(self.render_tab_strip(&t, cx))
            .children(self.render_update_banner(&t, cx))
            .child(self.render_nav_row(&t, cx))
            .child(self.render_command_bar(&t, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_sidebar(&t, cx))
                    .child(div().w(px(5.)).h_full().flex_none().bg(t.bg).id("sidebar-resize").cursor_col_resize().on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                        if ev.click_count >= 2 {
                            this.state.sidebar_width = crate::workspace::SIDEBAR_W;
                            this.persist(cx);
                        } else {
                            this.sidebar_resizing = Some((ev.position.x, this.state.sidebar_width));
                        }
                        cx.notify();
                        cx.stop_propagation();
                    })))
                    .child(self.render_content(&t, cx))
                    .when(self.state.right_pane != crate::state::RightPane::Off, |d| {
                        d.child(
                            div()
                                .id("pane-divider")
                                .w(px(5.))
                                .h_full()
                                .flex_none()
                                .cursor_col_resize()
                                .bg(t.bg)
                                .child(div().mx_auto().w(px(1.)).h_full().bg(t.border))
                                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                                    this.pane_resizing = Some((ev.position.x, this.state.pane_width));
                                    cx.stop_propagation();
                                })),
                        )
                        .child(div().w(px(self.state.pane_width)).flex_none().h_full().child(self.preview.clone()))
                    }),
            )
            .child(self.render_status_bar(&view, &t, cx))
            .children(self.render_jobs(&t, cx))
            .children(self.render_conflict(&t, cx))
            .children(self.render_props(&t, cx))
            .children(self.render_batch_rename(&t, cx))
            .children(self.render_appearance(cx))
            .children(self.render_menu(&t, window, cx))
    }
}
