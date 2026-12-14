//! The phone's Update host page: the desktop's confirm dialog
//! ([`crate::host_update_dialog`]) drawn as a page over Settings, which a
//! Hosts row's Update host opens, and the in-window notices that follow the
//! update it asks for. Their state stays the root view's; this draws them
//! and forwards their buttons.

/// The label of an in-window notice's close button.
const CLOSE_LABEL: &str = "×";

use gpui::{App, ClickEvent, Context, Div, Edges, FontWeight, Pixels, Window, div, prelude::*, px};

use protocol::ClientMessage;

use super::PhoneRoot;
use super::home_view::{SIDE_PADDING, TOUCH_TARGET};
use super::hosts_view::{PHONE_BUTTON_PAD_X, phone_button};
use super::root_view::CHIP_TOP;
use super::settings::Page;
use super::settings_view::{BACK_LABEL, header_frame};
use super::sheet::CANCEL_LABEL;
use crate::RootView;
use crate::buttons::{ButtonKind, ButtonSize, Layer, button, button_look};
use crate::connection_picker_view::UPDATE_HOST_LABEL;
use crate::driver_id::DriverId as _;
use crate::host_update_dialog::{HostUpdateDialogView, session_list};
use crate::notices::{PhoneNotice, ToastKind};
use crate::target::HostKey;
use crate::ui_theme::{UiTheme, theme};

impl PhoneRoot {
    /// Whether the Update host page is open: the root view's confirm dialog
    /// is.
    pub(super) fn update_page_open(&self, cx: &App) -> bool {
        self.root.read(cx).host_update_dialog.is_some()
    }

    /// Update host on `key`'s Hosts row, named `name`: the page opens over
    /// Settings while the row still offers it.
    pub(super) fn update_host(
        &mut self,
        key: &HostKey,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.host_offers(key, cx).0 {
            return;
        }
        let (key, name) = (key.clone(), name.to_owned());
        self.root.update(cx, |root, cx| {
            root.open_host_update_dialog(key, name, window, cx);
        });
    }

    /// Opens Settings' Hosts page, then the Update host page over it for the
    /// saved host `name`, as its row's Update host does; says whether the
    /// page opened, which it does only while the row offers it.
    pub fn open_update_host(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = self
            .root
            .read(cx)
            .sidebar
            .ui_state()
            .saved_hosts
            .iter()
            .find(|host| host.name == name)
            .and_then(|host| host.target().ok())
            .map(|target| HostKey::of(&target));
        let Some(key) = key else {
            return false;
        };
        self.open_settings_on(Page::Hosts, cx);
        self.update_host(&key, name, window, cx);
        self.update_page_open(cx)
    }

    /// Update connected clients on `key`'s Hosts row: the host's daemon
    /// tells every other client of its to update itself, while the row still
    /// offers it. Its answer shows as an in-window notice.
    pub(super) fn update_connected_clients(&mut self, key: &HostKey, cx: &mut Context<Self>) {
        if !self.host_offers(key, cx).1 {
            return;
        }
        tracing::info!(host = ?key, "update: asking a host's daemon to update its clients");
        self.root.read(cx).send_to(
            key,
            ClientMessage::UpdateConnectedClients {
                request_id: Some(crate::new_request_id()),
            },
        );
    }

    /// A notification tap's session opens over the page: it closes and
    /// nothing is sent, as Back closes it.
    pub(super) fn close_update_page_for_tap(&mut self, cx: &mut Context<Self>) {
        self.root.update(cx, RootView::drop_host_update_dialog);
    }

    /// Back, Cancel or a back gesture: the page closes and nothing is sent.
    pub(super) fn close_update_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.root
            .update(cx, |root, cx| root.close_host_update_dialog(window, cx));
    }

    /// Update: the host is asked and the page closes; nothing happens while
    /// the release check runs.
    fn confirm_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.root
            .update(cx, |root, cx| root.confirm_host_update(window, cx));
    }

    /// While the Update host page is open: its header (Back and the title)
    /// over the question, the host's sessions, what the release breaks and
    /// the Update and Cancel buttons, scrolling.
    pub(super) fn update_page(&self, cx: &mut Context<Self>) -> Option<Div> {
        let view = self.root.read(cx).host_update_dialog()?;
        let t = theme(cx);
        let warnings = view
            .warnings
            .iter()
            .map(|line| div().text_color(gpui::rgb(t.danger)).child(line.clone()));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .px(px(SIDE_PADDING))
            .py(px(12.0))
            .child(
                div()
                    .driver_id(|| "phone-host-update-heading".to_owned())
                    .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                    .child(view.title.clone()),
            )
            .child(
                div()
                    .text_color(gpui::rgb(t.muted))
                    .child(view.body.clone()),
            )
            .child(session_list(&view, "phone-host-update-session", &t))
            .children(warnings)
            .child(Self::update_buttons(&view, &t, cx));
        Some(
            div()
                .driver_id(|| "phone-host-update".to_owned())
                .size_full()
                .flex()
                .flex_col()
                .child(Self::update_header(&t, cx))
                .child(
                    div()
                        .id("phone-host-update-body")
                        .driver_id(|| "phone-host-update-body".to_owned())
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .restrict_scroll_to_axis()
                        .child(body),
                ),
        )
    }

    /// The page's header: Back, then the title.
    fn update_header(t: &UiTheme, cx: &mut Context<Self>) -> Div {
        let back = phone_button("phone-host-update-back", ButtonKind::Outlined, cx)
            .min_h(px(TOUCH_TARGET))
            .flex_none()
            .child(BACK_LABEL)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.close_update_page(window, cx);
            }));
        header_frame(t).child(back).child(
            div()
                .driver_id(|| "phone-host-update-title".to_owned())
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                .child(UPDATE_HOST_LABEL),
        )
    }

    /// Update, dimmed and inert while the release check runs, over Cancel,
    /// each the page's width.
    fn update_buttons(view: &HostUpdateDialogView, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        let look = button_look(
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            ButtonKind::Primary,
            ButtonSize::Large,
            view.confirm_enabled,
            Layer::Base,
            t,
        );
        let confirm = button("phone-host-update-confirm", look)
            .px(px(PHONE_BUTTON_PAD_X))
            .min_h(px(TOUCH_TARGET))
            .w_full()
            .justify_center()
            .child(view.confirm.clone())
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.confirm_update(window, cx);
            }));
        let cancel = phone_button("phone-host-update-cancel", ButtonKind::Outlined, cx)
            .min_h(px(TOUCH_TARGET))
            .w_full()
            .justify_center()
            .child(CANCEL_LABEL)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.close_update_page(window, cx);
            }));
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(confirm)
            .child(cancel)
    }

    /// The in-window notices of a host's update, of Update connected
    /// clients and of input not sent, oldest first, [`CHIP_TOP`] under the safe area's top on
    /// every page, each with its ×; `None` while none shows.
    pub(super) fn update_notice_layer(
        &self,
        padding: Edges<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let notices = self.root.read(cx).phone_update_notices();
        if notices.is_empty() {
            return None;
        }
        let t = theme(cx);
        let cards: Vec<Div> = notices
            .into_iter()
            .map(|notice| Self::notice_card(notice, &t, cx))
            .collect();
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(padding.top + px(CHIP_TOP))
                .px(px(SIDE_PADDING))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .children(cards),
        )
    }

    /// One notice's card, tagged `phone-update-notice-{id}`: its title in
    /// its kind's colour over its detail, and its × beside them.
    fn notice_card(notice: PhoneNotice, t: &UiTheme, cx: &mut Context<Self>) -> Div {
        let id = notice.id;
        let colour = match notice.kind {
            ToastKind::Info => t.text,
            ToastKind::Warning => t.warning,
            ToastKind::Error => t.danger,
        };
        let close = phone_button(
            &format!("phone-update-notice-close-{id}"),
            ButtonKind::Outlined,
            cx,
        )
        .flex_none()
        .min_h(px(TOUCH_TARGET))
        .justify_center()
        .child(CLOSE_LABEL)
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.root.update(cx, |root, cx| root.dismiss_toast(id, cx));
        }));
        let detail = notice
            .detail
            .map(|detail| div().text_color(gpui::rgb(t.muted)).child(detail));
        div()
            .driver_id(move || format!("phone-update-notice-{id}"))
            .flex()
            .items_center()
            .gap(px(8.0))
            .p(px(12.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(gpui::rgb(t.line))
            .bg(gpui::rgb(t.raised))
            // A tap on the card, its × included, stops here: nothing under
            // it takes it.
            .occlude()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                            .text_color(gpui::rgb(colour))
                            .child(notice.title),
                    )
                    .children(detail),
            )
            .child(close)
    }
}
