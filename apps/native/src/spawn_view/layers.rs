//! The layers the dialog draws: the form's card, the card with no repo to spawn
//! into, and the share confirm over the form.

use gpui::{AnyElement, ClickEvent, Context, FontWeight, div, prelude::*, px, relative};
use protocol::SpawnPlacement;

use super::fields::{advanced_section, base_field, branch_field, footer, preview_rows};
use super::targets::{
    existing_field, mode_field, open_in_field, runtime_field, target_field, worktree_checkbox,
};
use super::widgets::{
    close_button, dialog_card, dialog_footer, dialog_title_bar, divided, group, measurer,
};
use super::{
    DIALOG_PAD_X, DIALOG_TITLE, DIALOG_WIDTH, Measured, OUTLINED, PANEL_MAX_HEIGHT, SHARE_BODY,
    SHARE_TITLE, SpawnDialog, SpawnModal,
};
use crate::buttons::{ButtonKind, ButtonSize, Layer, button, button_look};
use crate::driver_id::DriverId as _;
use crate::notice_view::modal_panel;
use crate::remote_mode::spawn_no_repos_note;
use crate::session_menu::{backdrop, dialog_button, dialog_look};
use crate::spawn_form::{Control, ShareButton};
use crate::ui_theme::theme;
use crate::{RootView, agent_options_view, tagged_text, tooltip};

impl RootView {
    /// The dialog over a backdrop that takes every click beneath it, and the
    /// share confirm over it while open.
    pub(crate) fn spawn_dialog_layers(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = theme(cx);
        let dialog = match &self.spawn_dialog {
            None => return Vec::new(),
            Some(SpawnModal::NoRepos(_)) => return vec![self.no_repos_layer(cx)],
            Some(SpawnModal::Form(dialog)) => dialog,
        };
        let form = &dialog.form;
        let focus = form.focused();
        let placement = group()
            .child(target_field(dialog, &focus, cx))
            .child(runtime_field(form, &focus, cx))
            .children(agent_options_view::rows(
                form,
                &dialog.option_inputs,
                SpawnPlacement::Main,
                &focus,
                cx,
            ))
            .child(open_in_field(form, &focus, cx));
        let run = divided(&t).child(advanced_section(dialog, &focus, cx));
        let body = div()
            .id("spawn-body")
            .debug_selector(|| "spawn-body".to_owned())
            .flex()
            .flex_col()
            .gap(px(16.0))
            .px(px(DIALOG_PAD_X))
            .py(px(16.0))
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&dialog.scroll)
            .child(placement)
            .child(divided(&t).children(self.worktree_rows(dialog, &focus, cx)))
            .child(run);
        let close = close_button("spawn-close", focus == Control::Close, &theme(cx)).on_click(
            cx.listener(|this, _: &ClickEvent, window, cx| this.close_spawn_dialog(window, cx)),
        );
        let panel = dialog_card(
            crate::fonts::ui_text_size(cx),
            "spawn-panel",
            DIALOG_WIDTH,
            &theme(cx),
        )
        .max_h(relative(PANEL_MAX_HEIGHT))
        .when(form.share_confirm().is_none(), |panel| {
            panel.track_focus(&self.spawn_focus)
        })
        .child(dialog_title_bar(
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            DIALOG_TITLE,
            close,
            &t,
        ))
        .child(body)
        .child(footer(form, &focus, cx))
        .child(measurer(Measured::Panel, cx));
        let mut layers = vec![backdrop("spawn-dialog", panel, &theme(cx))];
        if let Some(button) = form.share_confirm() {
            layers.push(self.share_layer(button, cx));
        }
        layers
    }

    /// The worktree checkbox and mode, the existing pick, the branch and the
    /// base: a repo's checkbox leads, a workspace's branch field does.
    fn worktree_rows(
        &self,
        dialog: &SpawnDialog,
        focus: &Control,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let form = &dialog.form;
        if !form.git_choices_shown() {
            return Vec::new();
        }
        let now = (self.now)();
        let branch = (!form.pinning()).then(|| branch_field(dialog, focus, now, cx));
        let mut worktree = vec![worktree_checkbox(form, focus, cx)];
        if form.use_worktree() {
            worktree.push(mode_field(form, focus, cx));
        }
        if form.pinning() {
            worktree.push(existing_field(form, focus, cx));
        }
        let mut base = Vec::new();
        if form.use_worktree() && !form.pinning() {
            base.push(base_field(dialog, focus, cx));
            base.extend(preview_rows(form, focus, cx));
        }
        if form.is_workspace() {
            branch.into_iter().chain(worktree).chain(base).collect()
        } else {
            worktree.into_iter().chain(branch).chain(base).collect()
        }
    }

    /// The dialog with no repo to spawn into: the target's no-repos note over
    /// Add repo, and Spawn disabled.
    fn no_repos_layer(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let close = close_button("spawn-close", false, &theme(cx)).on_click(
            cx.listener(|this, _: &ClickEvent, window, cx| this.close_spawn_dialog(window, cx)),
        );
        let gate = self.add_repo_gate();
        let add = button(
            "spawn-add-repo",
            button_look(
                crate::fonts::ui_text_size(cx),
                crate::fonts::ui_weight_shift(cx),
                OUTLINED.0,
                OUTLINED.1,
                gate.enabled,
                Layer::Floating,
                &theme(cx),
            ),
        )
        .flex_none()
        .child("Add repo")
        .tooltip(tooltip(gate.tip))
        .when(gate.enabled, |add| {
            add.on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.add_repo(window, cx);
            }))
        });
        let body = div()
            .driver_id(|| "spawn-no-repos".to_owned())
            .flex()
            .flex_col()
            .items_start()
            .gap(px(12.0))
            .px(px(DIALOG_PAD_X))
            .py(px(16.0))
            .child(
                tagged_text(
                    "spawn-no-repos-note",
                    spawn_no_repos_note(self.conn().target()),
                )
                .text_color(gpui::rgb(t.text_2)),
            )
            .child(add);
        let cancel = button(
            "spawn-cancel",
            button_look(
                crate::fonts::ui_text_size(cx),
                crate::fonts::ui_weight_shift(cx),
                ButtonKind::Outlined,
                ButtonSize::Large,
                true,
                Layer::Floating,
                &theme(cx),
            ),
        )
        .flex_none()
        .child("Cancel")
        .on_click(
            cx.listener(|this, _: &ClickEvent, window, cx| this.close_spawn_dialog(window, cx)),
        );
        let submit = button(
            "spawn-submit",
            button_look(
                crate::fonts::ui_text_size(cx),
                crate::fonts::ui_weight_shift(cx),
                ButtonKind::Primary,
                ButtonSize::Large,
                false,
                Layer::Floating,
                &theme(cx),
            ),
        )
        .flex_none()
        .child("Spawn");
        let panel = dialog_card(
            crate::fonts::ui_text_size(cx),
            "spawn-panel",
            DIALOG_WIDTH,
            &theme(cx),
        )
        .track_focus(&self.spawn_focus)
        .child(dialog_title_bar(
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            DIALOG_TITLE,
            close,
            &t,
        ))
        .child(body)
        .child(dialog_footer(&t).child(cancel).child(submit));
        backdrop("spawn-dialog", panel, &theme(cx))
    }

    fn share_layer(&self, focused: ShareButton, cx: &mut Context<Self>) -> AnyElement {
        let buttons: Vec<AnyElement> = [ShareButton::Cancel, ShareButton::Launch]
            .into_iter()
            .map(|button| {
                dialog_button(
                    button.selector(),
                    button.label().to_owned(),
                    dialog_look(
                        crate::fonts::ui_text_size(cx),
                        crate::fonts::ui_weight_shift(cx),
                        false,
                        true,
                        &theme(cx),
                    ),
                    focused == button,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.answer_share(button, window, cx);
                }))
                .into_any_element()
            })
            .collect();
        let panel = modal_panel(
            crate::fonts::ui_text_size(cx),
            "spawn-share-panel",
            &theme(cx),
        )
        .track_focus(&self.spawn_focus)
        .child(
            div()
                .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                .child(SHARE_TITLE),
        )
        .child(div().child(SHARE_BODY))
        .child(div().flex().justify_end().gap(px(6.0)).children(buttons));
        backdrop("spawn-share-worktree-confirm", panel, &theme(cx))
    }
}
