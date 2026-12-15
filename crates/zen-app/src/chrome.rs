//! Window chrome: tab strip, navigation row, command bar, navigation pane, status bar.

use crate::fit_text::fit_text;
use zen_core::i18n::{tr, trf, trn};
use crate::actions::*;
use crate::assets::icon;
use crate::folder_view::{capacity_bar, is_this_mac, is_trash, this_mac, trash, FolderView};
use crate::state::ViewMode;
use crate::theme::{theme, Theme};
use crate::workspace::{MenuItem, Workspace};
use gpui::{
    div, prelude::*, px, svg, AnyElement, ClickEvent, Context, Div, ElementId, Entity, FontWeight,
    MouseButton, MouseDownEvent, Pixels, Point, SharedString, Stateful, Window,
};
use std::path::PathBuf;
use zen_core::format;

/// Dragging a tab to reorder.
#[derive(Clone)]
pub struct DraggedTab {
    pub ix: usize,
    pub title: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div().px_3().py_1().rounded_md().bg(t.tab_active).text_sm().text_color(t.text).shadow_md().child(self.title.clone())
    }
}

pub fn icon_button(id: impl Into<ElementId>, name: &str, enabled: bool, t: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(30.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .when(enabled, |d| d.hover(|s| s.bg(t.hover)).cursor_pointer())
        .child(svg().path(icon(name)).size(px(16.)).text_color(if enabled { t.text } else { t.text_faint }))
}

fn text_button(id: impl Into<ElementId>, name: &str, label: &str, dropdown: bool, enabled: bool, t: &Theme) -> Stateful<Div> {
    let fg = if enabled { t.text } else { t.text_faint };
    div()
        .id(id)
        .h(px(30.))
        .px_2()
        .flex()
        .items_center()
        .gap_1p5()
        .rounded_md()
        .text_sm()
        .text_color(fg)
        .when(enabled, |d| d.hover(|s| s.bg(t.hover)).cursor_pointer())
        .child(svg().path(icon(name)).size(px(16.)).text_color(fg))
        .child(label.to_string())
        .when(dropdown, |d| d.child(svg().path(icon("chevron-down")).size(px(10.)).text_color(t.text_muted)))
}

fn vsep(t: &Theme) -> Div {
    div().w(px(1.)).h(px(20.)).mx_1().bg(t.border)
}

/// Position just below the element that was clicked.
fn below(ev: &ClickEvent) -> Point<Pixels> {
    let p = ev.position();
    Point::new(p.x - px(12.), p.y + px(14.))
}

impl Workspace {
    /// A click on a place: navigates, or opens a background tab when asked to.
    fn follow(&mut self, path: PathBuf, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        if new_tab {
            self.open_in_new_tab(path, window, cx);
        } else {
            self.navigate(path, window, cx);
        }
    }

    pub fn render_tab_strip(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("tab-strip")
            .h(px(40.))
            .pl(px(84.)) // traffic lights
            .pr_2()
            .flex()
            .items_end()
            .gap_0p5()
            .bg(t.chrome)
            .on_mouse_down(MouseButton::Left, |ev: &MouseDownEvent, window, _| {
                // Only the empty strip moves the window; tabs (which stop propagation) are
                // draggable themselves. GPUI's start_window_move is a no-op on macOS, so use the
                // native window drag.
                if ev.click_count == 2 {
                    window.titlebar_double_click();
                } else if !cfg!(test) {
                    zen_mac::titlebar::begin_window_drag();
                }
            })
            .children(self.tab_strip_items(t, cx))
            .child(
                icon_button("new-tab", "plus", true, t)
                    .mb_0p5()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| this.dispatch_new_tab(window, cx))),
            )
            .child(div().flex_1())
            .child(
                icon_button("open-settings", "settings", true, t)
                    .debug_selector(|| "open-settings".into())
                    .flex_none()
                    .mb_0p5()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| this.open_appearance(window, cx))),
            )
    }

    /// Tabs, with each split pair drawn as one grouped pill (Chrome-style).
    fn tab_strip_items(&self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let mut ix = 0;
        while ix < self.tabs.len() {
            let pair = self.pair_of(ix).filter(|p| p.left == self.tabs[ix].id && self.tabs.get(ix + 1).is_some_and(|n| n.id == p.right));
            if pair.is_some() {
                let shown = self.active == ix || self.active == ix + 1;
                let left = self.tab_el(ix, true, t, cx);
                let right = self.tab_el(ix + 1, true, t, cx);
                out.push(
                    div()
                        .id(("split-group", ix))
                        .h(px(32.))
                        .flex_1()
                        .min_w(px(220.))
                        .max_w(px(420.))
                        .flex()
                        .items_center()
                        .rounded_t_lg()
                        .border_1()
                        .border_b_0()
                        .border_color(if shown { t.accent.opacity(0.55) } else { t.border })
                        .when(shown, |d| d.bg(t.tab_active))
                        .when(!shown, |d| d.bg(t.hover.opacity(0.35)))
                        .child(left)
                        .child(
                            div()
                                .flex_none()
                                .h(px(16.))
                                .w(px(1.))
                                .bg(if shown { t.accent.opacity(0.6) } else { t.text_faint }),
                        )
                        .child(right)
                        .into_any_element(),
                );
                ix += 2;
            } else {
                out.push(self.tab_el(ix, false, t, cx).into_any_element());
                ix += 1;
            }
        }
        out
    }

    /// One tab; inside a split group it drops its own background/rounding and shows which half
    /// is focused.
    fn tab_el(&self, ix: usize, grouped: bool, t: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let focused = ix == self.active;
        let title: SharedString = self.tab_title_cx(ix, cx).into();
        let loading = self.tabs[ix].view.read(cx).is_loading();
        let group_shown = grouped && self.split().is_some_and(|s| s.left == ix || s.right == ix);
        div()
            .id(("tab", ix))
            .h(px(32.))
            .flex_1()
            .min_w(px(if grouped { 100. } else { 120. }))
            .max_w(px(if grouped { 210. } else { 220. }))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .when(!grouped, |d| {
                d.rounded_t_lg()
                    .when(focused, |d| d.bg(t.tab_active).text_color(t.text))
                    .when(!focused, |d| d.text_color(t.text_muted).hover(|s| s.bg(t.hover.opacity(0.6))))
            })
            .when(grouped, |d| {
                d.text_color(if focused { t.text } else { t.text_muted })
                    .when(focused && group_shown, |d| d.border_b_2().border_color(t.accent))
                    .hover(|s| s.bg(t.hover.opacity(0.5)))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.activate_tab(ix, window, cx);
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, window, cx| {
                this.close_tab_at(ix, window, cx);
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.activate_tab(ix, window, cx);
                let mut items = Vec::new();
                if this.pair_of(ix).is_some() {
                    items.push(MenuItem::new(tr("Separate views"), |ws, w, cx| ws.unsplit(w, cx)).key("⌘\\"));
                } else {
                    items.push(MenuItem::new(tr("Open in split view"), move |ws, w, cx| {
                        ws.toggle_split_for_active(w, cx);
                    }).key("⌘\\"));
                }
                items.push(MenuItem::separator());
                items.push(MenuItem::new(tr("Close tab"), move |ws, w, cx| {
                    let a = ws.active;
                    ws.close_tab_at(a, w, cx);
                }).key("⌘W"));
                this.open_menu(ev.position, items, window, cx);
            }))
            .on_drag(DraggedTab { ix, title: title.clone() }, |tab: &DraggedTab, _, _, cx| cx.new(|_| tab.clone()))
            .drag_over::<DraggedTab>({ let c = t.accent; move |s, _, _, _| s.border_l_2().border_color(c) })
            .on_drop(cx.listener(move |this, tab: &DraggedTab, _, cx| this.move_tab(tab.ix, ix, cx)))
            .child(
                svg()
                    .path(icon(if loading { "refresh" } else if grouped { "pane" } else { "view" }))
                    .size(px(13.))
                    .flex_none()
                    .text_color(if focused { t.accent } else { t.text_faint }),
            )
            .child(div().flex_1().min_w_0().overflow_hidden().child(fit_text(title)))
            .child(
                div()
                    .id(("tab-close", ix))
                    .size(px(18.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .hover(|s| s.bg(t.hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.close_tab_at(ix, window, cx)))
                    .child(svg().path(icon("close")).size(px(10.)).text_color(t.text_muted)),
            )
    }

    fn dispatch_new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.dispatch_action(Box::new(NewTab), cx);
    }

    pub fn render_nav_row(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let cur = self.current_path();
        let at_this_mac = is_this_mac(&cur);
        div()
            .h(px(44.))
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .bg(t.toolbar)
            .child(icon_button("back", "back", self.can_go_back(), t).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(GoBack), cx))))
            .child(icon_button("fwd", "forward", self.can_go_forward(), t).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(GoForward), cx))))
            .child(icon_button("up", "up", !at_this_mac, t).on_click(cx.listener(|this, _, w, cx| this.go_up(&GoUp, w, cx))))
            .child(icon_button("refresh", "refresh", true, t).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(Refresh), cx))))
            .child(self.render_address(t, cx))
            .child(
                div()
                    .w(px(240.))
                    .h(px(30.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(t.input_border)
                    .bg(t.input_bg)
                    .text_sm()
                    .text_color(t.text)
                    .child(svg().path(icon("search")).size(px(14.)).text_color(t.text_faint))
                    .child(self.search.clone())
                    .child(
                        div()
                            .id("search-options")
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .hover(|s| s.bg(t.hover))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                                let items = this.search_options_menu(cx);
                                this.open_menu(below(ev), items, window, cx);
                            }))
                            .child(svg().path(icon("filter")).size(px(13.)).text_color(t.text_muted)),
                    ),
            )
    }

    fn render_address(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let base = div()
            .id("address")
            .flex_1()
            .h(px(30.))
            .px_2()
            .flex()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(if self.editing_address { t.accent } else { t.input_border })
            .bg(t.input_bg)
            .text_sm()
            .text_color(t.text);
        if self.editing_address {
            return base
                .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    // Read now, so the menu still works if the field loses focus.
                    let text = this.address.read(cx).selection_or_all();
                    let enabled = !text.is_empty();
                    let copy = MenuItem::new(tr("Copy address"), move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone())));
                    this.open_menu(ev.position, vec![copy.enabled(enabled)], window, cx);
                }))
                .child(self.address.clone())
                .into_any_element();
        }
        if self.view(cx).read(cx).is_searching() {
            let cur = self.current_path();
            let place = if is_this_mac(&cur) { tr("This Mac").to_string() } else { self.path_label(&cur) };
            return base
                .child(svg().path(icon("search")).size(px(14.)).mr_2().text_color(t.text_muted))
                .child(div().child(trf("Search results in {0}", &[&place])))
                .into_any_element();
        }
        let cur = self.current_path();
        if is_trash(&cur) {
            return base.child(svg().path(icon("trash")).size(px(14.)).mr_2().text_color(t.text_muted)).child(tr("Trash")).into_any_element();
        }
        let mut crumbs: Vec<(String, PathBuf)> = vec![(tr("This Mac").into(), this_mac())];
        if !is_this_mac(&cur) {
            let root = self.root_name();
            let mut segs = zen_core::paths::breadcrumbs(&cur, &root);
            if let Some(first) = segs.first_mut() {
                first.0 = self.path_label(&first.1);
            }
            crumbs.extend(segs);
        }
        let last = crumbs.len() - 1;
        let copy_text = if is_this_mac(&cur) { String::new() } else { cur.to_string_lossy().into_owned() };
        base.cursor_text()
            .on_click(cx.listener(|this, _, window, cx| this.begin_address_edit(window, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                let text = copy_text.clone();
                let items = vec![
                    MenuItem::new(tr("Copy address"), move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))).enabled(!copy_text.is_empty()),
                    MenuItem::new(tr("Edit address"), |ws, w, cx| ws.begin_address_edit(w, cx)),
                ];
                this.open_menu(ev.position, items, window, cx);
            }))
            .child(svg().path(icon("monitor")).size(px(14.)).mr_1().text_color(t.text_muted))
            .children(crumbs.into_iter().enumerate().map(|(i, (label, path))| {
                let p1 = path.clone();
                let p2 = path.clone();
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        div()
                            .id(("crumb", i))
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .hover(|s| s.bg(t.hover))
                            .cursor_pointer()
                            .when(i == last, |d| d.font_weight(FontWeight::MEDIUM))
                            .on_mouse_down(MouseButton::Middle, cx.listener({
                                let p = path.clone();
                                move |this, _, window, cx| this.follow(p.clone(), true, window, cx)
                            }))
                            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.follow(p1.clone(), ev.modifiers().platform, window, cx);
                            }))
                            .child(label),
                    )
                    .when(!is_this_mac(&path) || i == 0, |d| {
                        d.child(
                            div()
                                .id(("crumb-menu", i))
                                .px_0p5()
                                .py_1()
                                .rounded_sm()
                                .hover(|s| s.bg(t.hover))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    let items = if is_this_mac(&p2) {
                                        this.volumes
                                            .iter()
                                            .map(|v| {
                                                let mp = v.mount_point.clone();
                                                MenuItem::new(v.name.clone(), move |ws, w, cx| ws.navigate(mp.clone(), w, cx))
                                            })
                                            .collect()
                                    } else {
                                        this.crumb_menu(&p2)
                                    };
                                    if !items.is_empty() {
                                        this.open_menu(below(ev), items, window, cx);
                                    }
                                }))
                                .child(svg().path(icon("chevron-right")).size(px(10.)).text_color(t.text_faint)),
                        )
                    })
            }))
            .into_any_element()
    }

    pub fn render_command_bar(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let view = self.view(cx);
        let v = view.read(cx);
        let has_sel = !v.selection.is_empty();
        let can = self.can_paste();
        if v.is_trash_view() {
            let any = v.visible_count() > 0;
            return div()
                .h(px(42.))
                .px_2()
                .flex()
                .items_center()
                .gap_0p5()
                .bg(t.toolbar)
                .border_b_1()
                .border_color(t.border)
                .child(text_button("trash-restore", "back", tr("Restore"), false, has_sel, t).on_click(cx.listener(|this, _, w, cx| this.restore_from_trash(false, w, cx))))
                .child(text_button("trash-restore-all", "refresh", tr("Restore all"), false, any, t).on_click(cx.listener(|this, _, w, cx| this.restore_from_trash(true, w, cx))))
                .child(vsep(t))
                .child(text_button("trash-delete", "close", tr("Delete permanently"), false, has_sel, t).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(DeletePermanently), cx))))
                .child(text_button("trash-empty", "trash", tr("Empty Trash"), false, any, t).on_click(cx.listener(|this, _, w, cx| this.empty_trash(w, cx))))
                .child(div().flex_1())
                .child(text_button("cmd-view", "view", tr("View"), true, true, t).on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                    let items = this.view_menu(cx);
                    this.open_menu(below(ev), items, window, cx);
                })))
                .into_any_element();
        }
        div()
            .h(px(42.))
            .px_2()
            .flex()
            .items_center()
            .gap_0p5()
            .bg(t.toolbar)
            .border_b_1()
            .border_color(t.border)
            .child(text_button("cmd-new", "plus", tr("New"), true, can, t).on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                let items = this.new_menu();
                this.open_menu(below(ev), items, window, cx);
            })))
            .child(vsep(t))
            .child(icon_button("cmd-cut", "cut", has_sel, t).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(Cut), cx))))
            .child(icon_button("cmd-copy", "copy", has_sel, t).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(Copy), cx))))
            .child(icon_button("cmd-paste", "paste", can, t).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(Paste), cx))))
            .child(icon_button("cmd-rename", "rename", has_sel, t).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(Rename), cx))))
            .child(icon_button("cmd-delete", "trash", has_sel, t).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(Trash), cx))))
            .child(icon_button("cmd-share", "share", self.can_share(cx), t).on_click(cx.listener(|this, ev: &ClickEvent, _, cx| this.share_at(below(ev), cx))))
            .child(vsep(t))
            .child(text_button("cmd-sort", "sort", tr("Sort"), true, true, t).on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                let items = this.sort_menu(cx);
                this.open_menu(below(ev), items, window, cx);
            })))
            .child(text_button("cmd-view", "view", tr("View"), true, true, t).on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                let items = this.view_menu(cx);
                this.open_menu(below(ev), items, window, cx);
            })))
            .child(div().flex_1())
            .child(icon_button("cmd-props", "properties", true, t).on_click(cx.listener(|_, _, w, cx| w.dispatch_action(Box::new(Properties), cx))))
            .child(icon_button("cmd-more", "more", true, t).on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                let items = this.more_menu(cx);
                this.open_menu(below(ev), items, window, cx);
            })))
            .into_any_element()
    }

    pub fn render_sidebar(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let cur = self.current_path();
        let section = |label: &str| {
            div().px_3().pt_3().pb_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(t.text_faint).child(label.to_string())
        };
        let item = |id: ElementId, icon_name: &'static str, label: String, path: PathBuf, active: bool| {
            let p = path.clone();
            div()
                .id(id)
                .mx_1p5()
                .h(px(28.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .text_sm()
                .text_color(t.text)
                .when(active, |d| d.bg(t.selection))
                .when(!active, |d| d.hover(|s| s.bg(t.hover)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| this.follow(p.clone(), ev.modifiers().platform, window, cx)))
                .on_mouse_down(MouseButton::Middle, cx.listener({
                    let p = path.clone();
                    move |this, _, window, cx| this.follow(p.clone(), true, window, cx)
                }))
                .child(svg().path(icon(icon_name)).size(px(15.)).flex_none().text_color(if active { t.accent } else { t.text_muted }))
                .child(div().flex_1().min_w_0().overflow_hidden().child(fit_text(label)))
        };

        let pins = self.state.pins.iter().enumerate().map(|(i, p)| {
            let icon_name = if *p == zen_core::paths::home() { "home" } else { "star" };
            let p2 = p.clone();
            item(ElementId::Name(format!("pin-{i}").into()), icon_name, self.path_label(p), p.clone(), cur == *p)
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    let p3 = p2.clone();
                    let p4 = p2.clone();
                    let items = vec![
                        MenuItem::new(tr("Open in new tab"), move |ws, w, cx| {
                            w.dispatch_action(Box::new(NewTab), cx);
                            ws.navigate(p3.clone(), w, cx);
                        }),
                        MenuItem::new(tr("Unpin from Quick access"), move |ws, _, cx| ws.toggle_pin(p4.clone(), cx)),
                    ];
                    this.open_menu(ev.position, items, window, cx);
                    cx.stop_propagation();
                }))
                .drag_over::<crate::folder_view::DraggedFiles>({ let c = t.selection; move |s, _, _, _| s.bg(c) })
                .on_drop(cx.listener({
                    let dest = p.clone();
                    move |this, files: &crate::folder_view::DraggedFiles, window, cx| {
                        let copy = window.modifiers().alt;
                        this.drop_paths(files.paths.clone(), dest.clone(), copy, cx);
                    }
                }))
        });

        let vols = self.volumes.iter().enumerate().map(|(i, v)| {
            let active = cur == v.mount_point;
            let mp = v.mount_point.clone();
            let mp2 = v.mount_point.clone();
            let ejectable = v.is_external() && v.ejectable;
            div()
                .id(("vol", i))
                .mx_1p5()
                .px_2()
                .py_1p5()
                .flex()
                .flex_col()
                .gap_1()
                .rounded_md()
                .when(active, |d| d.bg(t.selection))
                .when(!active, |d| d.hover(|s| s.bg(t.hover)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| this.follow(mp.clone(), ev.modifiers().platform, window, cx)))
                .on_mouse_down(MouseButton::Middle, cx.listener({
                    let p = v.mount_point.clone();
                    move |this, _, window, cx| this.follow(p.clone(), true, window, cx)
                }))
                .drag_over::<crate::folder_view::DraggedFiles>({ let c = t.selection; move |s, _, _, _| s.bg(c) })
                .on_drop(cx.listener({
                    let dest = v.mount_point.clone();
                    move |this, files: &crate::folder_view::DraggedFiles, window, cx| {
                        let copy = window.modifiers().alt;
                        this.drop_paths(files.paths.clone(), dest.clone(), copy, cx);
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .text_color(t.text)
                        .child(svg().path(icon(if v.is_external() { "usb" } else { "drive" })).size(px(15.)).flex_none().text_color(if active { t.accent } else { t.text_muted }))
                        .child(div().flex_1().min_w_0().overflow_hidden().child(fit_text(v.name.clone())))
                        .when(ejectable, |d| {
                            d.child(
                                div()
                                    .id(("eject", i))
                                    .size(px(20.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_sm()
                                    .hover(|s| s.bg(t.hover))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.eject(mp2.clone(), window, cx);
                                    }))
                                    .child(svg().path(icon("eject")).size(px(12.)).text_color(t.text_muted)),
                            )
                        }),
                )
                .child(div().pl(px(23.)).child(capacity_bar(v.used_fraction(), t)))
                .child(div().pl(px(23.)).text_xs().text_color(t.text_faint).child(trf("{0} free of {1}", &[&format::size_human(v.free), &format::size_human(v.total)])))
        });

        div()
            .id("sidebar")
            .w(px(self.state.sidebar_width))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .bg(t.sidebar)
            .border_r_1()
            .border_color(t.border)
            .pb_3()
            .child(section(tr("Quick access")))
            .children(pins)
            .child(section(tr("This Mac")))
            .child(item("this-mac".into(), "monitor", tr("This Mac").into(), this_mac(), is_this_mac(&cur)))
            .children(vols)
            .child(item(
                "trash".into(),
                "trash",
                match self.trash_count {
                    Some(0) => tr("Trash (empty)").to_string(),
                    Some(n) => trf("Trash ({0})", &[&n]),
                    None => tr("Trash").to_string(),
                },
                trash(),
                is_trash(&cur),
            ))
            .when(!self.cloud.is_empty(), |d| {
                d.child(section(tr("Cloud"))).children(
                    self.cloud
                        .iter()
                        .enumerate()
                        .map(|(i, (label, path))| item(ElementId::Name(format!("cloud-{i}").into()), "cloud", label.clone(), path.clone(), cur == *path)),
                )
            })
            .child(section(tr("Tags")))
            .children(self.favorite_tags.iter().enumerate().map(|(i, name)| {
                let color = zen_core::tags::color_of(name, &self.tag_labels).rgb();
                let n2 = name.clone();
                div()
                    .id(("tag", i))
                    .mx_1p5()
                    .h(px(26.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .text_sm()
                    .text_color(t.text)
                    .hover(|s| s.bg(t.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.show_tag(&n2, window, cx)))
                    .child(match color {
                        Some(c) => div().size(px(10.)).rounded_full().bg(gpui::rgb(c)),
                        None => div().size(px(10.)).rounded_full().border_1().border_color(t.text_faint),
                    })
                    .child(div().flex_1().min_w_0().overflow_hidden().child(fit_text(name.clone())))
            }))
    }

    pub fn drop_paths(&mut self, paths: Vec<PathBuf>, dest: PathBuf, force_copy: bool, cx: &mut Context<Self>) {
        self.handle_drop(paths, dest, force_copy, cx);
    }

    pub fn render_status_bar(&self, view: &Entity<FolderView>, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let v = view.read(cx);
        let count = if is_this_mac(&v.path) { self.volumes.len() } else { v.visible_count() };
        let sel = v.selection.len();
        let bytes = v.selected_bytes();
        let mode = v.prefs.mode;
        let free = self
            .volumes
            .iter()
            .filter(|vol| v.path.starts_with(&vol.mount_point))
            .max_by_key(|vol| vol.mount_point.as_os_str().len())
            .map(|vol| trf("{0} free", &[&format::size_human(vol.free)]));
        div()
            .h(px(26.))
            .px_3()
            .flex()
            .items_center()
            .gap_4()
            .bg(t.toolbar)
            .border_t_1()
            .border_color(t.border)
            .text_xs()
            .text_color(t.text_muted)
            .child(match v.search_status() {
                Some(s) => s,
                None => trn(count as u64, "{0} item", "{0} items"),
            })
            .when(sel > 0, |d| {
                d.child(format!(
                    "{}{}",
                    trn(sel as u64, "{0} item selected", "{0} items selected"),
                    if bytes > 0 { format!("  {}", format::size_human(bytes)) } else { String::new() }
                ))
            })
            .when_some(self.banner.as_ref(), |d, b| d.child(div().text_color(t.text).child(b.0.clone())))
            .child(div().flex_1())
            .when_some(free, |d, f| d.child(f))
            .child(
                div()
                    .flex()
                    .gap_0p5()
                    .child(self.mode_toggle("sb-details", "details", mode == ViewMode::Details, ViewMode::Details, t, cx))
                    .child(self.mode_toggle("sb-icons", "view", mode.icon_px().is_some(), ViewMode::IconsLarge, t, cx))
                    .child({
                        let on = self.state.right_pane != crate::state::RightPane::Off;
                        div()
                            .id("sb-pane")
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .when(on, |d| d.bg(t.selection))
                            .hover(|s| s.bg(t.hover))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                let p = if this.state.right_pane == crate::state::RightPane::Off {
                                    crate::state::RightPane::Preview
                                } else {
                                    this.state.right_pane
                                };
                                this.set_right_pane(p, cx);
                            }))
                            .child(svg().path(icon("pane")).size(px(12.)).text_color(if on { t.accent } else { t.text_muted }))
                    }),
            )
    }

    fn mode_toggle(&self, id: &'static str, name: &str, on: bool, mode: ViewMode, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(id)
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .when(on, |d| d.bg(t.selection))
            .hover(|s| s.bg(t.hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.view(cx).update(cx, |v, cx| v.set_mode(mode, cx))))
            .child(svg().path(icon(name)).size(px(12.)).text_color(if on { t.accent } else { t.text_muted }))
    }
}
