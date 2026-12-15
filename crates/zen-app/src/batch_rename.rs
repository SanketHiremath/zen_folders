//! "Rename N items" dialog: replace text or number the selection, with a live preview.

use crate::fit_text::fit_text;
use zen_core::i18n::{tr, trf};
use crate::overlays::{button, modal};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use crate::workspace::Workspace;
use gpui::{div, prelude::*, px, AnyElement, Context, Entity, Focusable, FontWeight, SharedString, Subscription, Window};
use std::collections::HashSet;
use std::path::PathBuf;
use zen_core::batch::{check, new_names, RenameRule};
use zen_ops::{Job, JobKind};

const PREVIEW_ROWS: usize = 6;

pub struct BatchRename {
    /// `(path, is_folder)` in the order shown, which is the numbering order.
    items: Vec<(PathBuf, bool)>,
    existing: HashSet<String>,
    pub numbering: bool,
    pub find: Entity<TextInput>,
    pub replace: Entity<TextInput>,
    pub base: Entity<TextInput>,
    pub start: Entity<TextInput>,
    _subs: Vec<Subscription>,
}

impl Workspace {
    pub fn open_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.view(cx);
        let v = view.read(cx);
        let items: Vec<(PathBuf, bool)> = v.selected_entries().iter().map(|e| (v.item_path(&e.name), e.is_navigable())).collect();
        if items.len() < 2 {
            return;
        }
        let existing = v.all_paths().iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let mut subs = Vec::new();
        let mut input = |placeholder: &'static str, text: &str, window: &mut Window, cx: &mut Context<Self>| {
            let input = cx.new(|cx| {
                let mut i = TextInput::new(placeholder, cx);
                i.set_text(text.to_string(), None, cx);
                i
            });
            subs.push(cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Submitted(_) => this.apply_batch_rename(window, cx),
                InputEvent::Dismissed => this.close_batch_rename(window, cx),
                InputEvent::Changed(_) => cx.notify(),
            }));
            input
        };
        let find = input(tr("Text to find"), "", window, cx);
        let replace = input(tr("Replace with"), "", window, cx);
        let base = input(tr("Name"), "", window, cx);
        let start = input("1", "1", window, cx);
        window.focus(&find.focus_handle(cx));
        self.batch = Some(BatchRename { items, existing, numbering: false, find, replace, base, start, _subs: subs });
        cx.notify();
    }

    pub fn close_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.batch.take().is_some() {
            self.focus_view(window, cx);
            cx.notify();
        }
    }

    pub fn set_batch_numbering(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(b) = self.batch.as_mut() {
            b.numbering = on;
            window.focus(&if on { &b.base } else { &b.find }.focus_handle(cx));
            cx.notify();
        }
    }

    /// The new names, and why they can't be applied if they can't.
    fn batch_plan(&self, cx: &Context<Self>) -> Option<(Vec<String>, Result<(), String>)> {
        let b = self.batch.as_ref()?;
        let text = |i: &Entity<TextInput>| i.read(cx).text().to_string();
        let start = text(&b.start).trim().parse::<u32>();
        let rule = if b.numbering {
            RenameRule::Number { base: text(&b.base), start: start.clone().unwrap_or(1) }
        } else {
            RenameRule::Replace { find: text(&b.find), replace: text(&b.replace) }
        };
        let names = new_names(&b.items, &rule);
        let state = if b.numbering && start.is_err() {
            Err(tr("The starting number must be a whole number").to_string())
        } else {
            check(&b.items, &names, &b.existing)
        };
        Some((names, state))
    }

    pub fn apply_batch_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((names, Ok(()))) = self.batch_plan(cx) else { return };
        let Some(b) = self.batch.as_ref() else { return };
        let sources = b.items.iter().map(|(p, _)| p.clone()).collect();
        self.close_batch_rename(window, cx);
        self.submit(Job::new(JobKind::RenameMany { names }, sources, None), cx);
    }

    pub fn render_batch_rename(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = self.batch.as_ref()?;
        let (names, state) = self.batch_plan(cx)?;
        let field = |label: &'static str, input: &Entity<TextInput>| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .text_sm()
                .child(div().w(px(120.)).flex_none().text_color(t.text_muted).child(label))
                .child(
                    div()
                        .flex_1()
                        .h(px(28.))
                        .px_2()
                        .flex()
                        .items_center()
                        .rounded_md()
                        .border_1()
                        .border_color(t.input_border)
                        .bg(t.input_bg)
                        .text_color(t.text)
                        .child(input.clone()),
                )
        };
        let preview = b.items.iter().zip(&names).take(PREVIEW_ROWS).map(|((path, _), new)| {
            let old = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            div()
                .flex()
                .gap_2()
                .text_xs()
                .child(div().flex_1().min_w_0().overflow_hidden().text_color(t.text_muted).child(fit_text(SharedString::from(old))))
                .child(div().flex_none().text_color(t.text_faint).child("→"))
                .child(div().flex_1().min_w_0().overflow_hidden().text_color(t.text).child(fit_text(SharedString::from(new.clone()))))
        });
        let ok = state.is_ok();
        let numbering = b.numbering;
        Some(modal(
            t,
            div()
                .w(px(460.))
                .p_5()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(trf("Rename {0} items", &[&b.items.len()])))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("batch-replace", tr("Replace text"), !numbering, t).on_click(cx.listener(|this, _, w, cx| this.set_batch_numbering(false, w, cx))))
                        .child(button("batch-number", tr("Number"), numbering, t).on_click(cx.listener(|this, _, w, cx| this.set_batch_numbering(true, w, cx)))),
                )
                .when(!numbering, |d| d.child(field(tr("Find"), &b.find)).child(field(tr("Replace with"), &b.replace)))
                .when(numbering, |d| d.child(field(tr("Name"), &b.base)).child(field(tr("Start at"), &b.start)))
                .child(div().h(px(1.)).bg(t.divider))
                .child(div().flex().flex_col().gap_1().children(preview))
                .when(b.items.len() > PREVIEW_ROWS, |d| {
                    d.child(div().text_xs().text_color(t.text_faint).child(trf("and {0} more", &[&(b.items.len() - PREVIEW_ROWS)])))
                })
                .child(div().h(px(16.)).text_xs().text_color(t.text_muted).child(SharedString::from(state.err().unwrap_or_default())))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(button("batch-cancel", tr("Cancel"), false, t).on_click(cx.listener(|this, _, w, cx| this.close_batch_rename(w, cx))))
                        .child(button("batch-ok", tr("Rename"), true, t).when(!ok, |d| d.opacity(0.4)).on_click(cx.listener(|this, _, w, cx| this.apply_batch_rename(w, cx)))),
                )
                .into_any_element(),
            cx,
        ))
    }
}
