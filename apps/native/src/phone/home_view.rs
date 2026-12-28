//! Draws the phone's Home ([`super::home`]): rows and targets at least
//! 44 pt tall, no shortcut hints and nothing that shows only on hover. A
//! row's tap opens the session page `session_view` draws. It only renders
//! and forwards taps.

use std::cell::Cell;
use std::rc::Rc;

use chrono::{DateTime, Utc};
use gpui::{
    App, ClickEvent, Context, Div, FontWeight, Pixels, ScrollEvent, ScrollHandle, SharedString,
    Stateful, StyledText, TouchPhase, Window, canvas, div, prelude::*, px,
};

use super::home::{Home, HomeGroup, HomeHost, HomeRow, Tone, phone_host_state, pinned_host};
use super::hosts_view::{RowParts, behind_badge, phone_button, row_parts, saved_name};
use super::long_press::long_press_area;
use super::root_view::LIST_PANE_WIDTH;
use super::settings_view::{CHECK, CHEVRON};
use super::sheet::CANCEL_LABEL;
use super::tray::{self, Arranged, Buttons, TrayCard};
use super::{PhoneLayout, PhoneRoot};
use crate::RootView;
use crate::buttons::ButtonKind;
use crate::chat_cards;
use crate::connection::Connection;
use crate::driver_id::DriverId as _;
use crate::ellipsis::truncating;
use crate::fonts::{ui_px, ui_text_size, ui_weight_shift};
use crate::linear_card::TitleChip;
use crate::linear_card_view::issue_dot;
use crate::live_times::Shown;
use crate::needs_you;
use crate::sidebar::{DETACHED_BANNER, PhoneOrder};
use crate::sidebar_view::{HostHeaderState, leaf_key};
use crate::target::HostKey;
use crate::ui_theme::{UiTheme, theme};

/// The least height of a row or of anything a finger taps.
pub(super) const TOUCH_TARGET: f32 = 44.0;
/// The status word's and the banner's text size: the sidebar's subline.
pub(super) const STATUS_TEXT_SIZE: f32 = 11.0;
/// The mark's dot.
const DOT: f32 = 8.0;
/// The border of the ring that marks a row with background work running.
const RING_WIDTH: f32 = 1.5;
/// The space either side of a row's content.
pub(super) const SIDE_PADDING: f32 = 16.0;
/// A not-paired host's header button.
const PAIR_LABEL: &str = "Pair";
/// The widest a host chip draws before its name is cut.
const HOST_CHIP_MAX_WIDTH: f32 = 120.0;
/// A title chip's height, radius, text size and horizontal padding, as the
/// desktop's session header chips draw them.
const CHIP_HEIGHT: f32 = 20.0;
const CHIP_RADIUS: f32 = 5.0;
const CHIP_TEXT_SIZE: f32 = 11.0;
const CHIP_PAD: f32 = 7.0;
/// The gap between a title chip's dot and its identifier.
const ISSUE_DOT_GAP: f32 = 5.0;
/// The gap between a title's chip and the rest of the title.
pub(super) const TITLE_CHIP_GAP: f32 = 6.0;

/// The width, in points, of the accent edge on the selected row.
const SELECTED_EDGE_WIDTH: f32 = 3.0;
/// What Home says with no session to list.
const EMPTY_TEXT: &str = "No sessions yet";
/// What Home says under a host whose rows are the ones it listed before the
/// phone came to the foreground.
const REFRESHING_TEXT: &str = "Refreshing…";
/// The Needs you card's height, whatever it holds, so the rows under the
/// tray keep their place while cards come, go and change: room for the
/// session's line and three described answer rows, each a 44 pt target,
/// under the header and above `Open`, with anything longer scrolling
/// inside.
const TRAY_CARD_HEIGHT: f32 = 356.0;
/// The most of the landscape list pane's usable height the card takes: half,
/// so Home still shows under it.
const TRAY_CARD_MAX_SHARE: f32 = 0.5;
/// The card's padding, in points, on every side.
const TRAY_CARD_PAD: f32 = 12.0;
/// The gap, in points, between the card's header, its body and `Open`.
const TRAY_CARD_GAP: f32 = 6.0;
/// A line at the card's text size, in points: the height its header takes.
const TRAY_CARD_LINE: f32 = 18.0;
/// The shortest the landscape card draws, in points: its padding, its
/// header, the gaps above and below its body and `Open` whole, so a pane the
/// keyboard squeezes scrolls the body rather than clipping the button.
const TRAY_CARD_MIN: f32 =
    TRAY_CARD_PAD * 2.0 + TRAY_CARD_LINE + TRAY_CARD_GAP * 2.0 + TOUCH_TARGET;

/// The Needs you card's height in `layout` on a list pane `pane_height` points
/// tall, the pane the content padding leaves so the composer's keyboard
/// shortens it: `TRAY_CARD_HEIGHT` beside the list, and no more than
/// `TRAY_CARD_MAX_SHARE` of it in the landscape list pane, [`TRAY_CARD_MIN`]
/// once half of the pane would clip `Open`, and never the whole pane.
fn tray_card_height(layout: PhoneLayout, pane_height: f32) -> f32 {
    if layout == PhoneLayout::TerminalFull {
        (pane_height * TRAY_CARD_MAX_SHARE)
            .clamp(TRAY_CARD_MIN, TRAY_CARD_HEIGHT)
            .min(pane_height)
    } else {
        TRAY_CARD_HEIGHT
    }
}

/// The button of a card whose prompt is answered on the session's page.
const OPEN_LABEL: &str = "Open";
/// Home's header button that opens the sort sheet, and the sheet's title.
const SORT_LABEL: &str = "Sort";
/// The sort sheet's switch that gathers the sessions waiting on the owner
/// first, whatever the order.
const NEEDS_YOU_LABEL: &str = "Needs you first";
/// The orders the sort sheet offers, in its order: each with the tail of
/// its row's selector and its label.
const ORDERS: [(PhoneOrder, &str, &str); 3] = [
    (PhoneOrder::Manual, "manual", "Manual"),
    (PhoneOrder::Alphabetical, "alphabetical", "A–Z"),
    (PhoneOrder::DesktopTabs, "desktop-tabs", "Desktop tabs"),
];

/// What a card says about its prompt, read before the card is drawn.
struct CardFacts {
    card: TrayCard,
    now: DateTime<Utc>,
    refusal: Option<String>,
}

/// One line of `text`, cut with an ellipsis, tagged `id`.
fn line(id: &str, text: String) -> Div {
    let tag = id.to_owned();
    truncating(id, StyledText::new(text)).driver_id(move || tag)
}

/// The chip naming a row's or a card's host while more than one host is
/// listed: `label` small and muted in a thin rounded outline, cut with an
/// ellipsis past its widest or where its line runs out, tagged `id`.
fn host_chip(id: String, label: &str, t: &UiTheme, cx: &App) -> Div {
    div()
        .driver_id(move || id)
        .flex_shrink(1.0)
        .min_w_0()
        .max_w(px(HOST_CHIP_MAX_WIDTH))
        .px(px(4.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(gpui::rgb(t.line))
        .text_size(ui_px(cx, STATUS_TEXT_SIZE))
        .text_color(gpui::rgb(t.muted))
        .truncate()
        .child(label.to_owned())
}

/// A title chip tagged `id`: the title's identifier behind a 6 px dot in its
/// state's colour, in the desktop chip's look. A tap raises the issue's card
/// as the phone's sheet, and goes no further, so the row or header under it
/// neither opens nor selects anything; on a host that cannot answer it opens
/// the link instead ([`RootView::phone_raise_card`]).
pub(super) fn title_chip(
    id: &str,
    chip: &TitleChip,
    t: &UiTheme,
    cx: &mut Context<PhoneRoot>,
) -> Stateful<Div> {
    let (tag, host, identifier, url) = (
        id.to_owned(),
        chip.host.clone(),
        chip.identifier.clone(),
        chip.open_url().to_owned(),
    );
    div()
        .id(SharedString::from(tag.clone()))
        .driver_id(|| tag)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(ISSUE_DOT_GAP))
        .h(ui_px(cx, CHIP_HEIGHT))
        .px(px(CHIP_PAD))
        .rounded(px(CHIP_RADIUS))
        .bg(gpui::rgb(t.chip))
        .text_size(ui_px(cx, CHIP_TEXT_SIZE))
        .text_color(gpui::rgb(t.text_2))
        .whitespace_nowrap()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            cx.stop_propagation();
            this.root.update(cx, |root, cx| {
                root.phone_raise_card(&host, &identifier, &url, window, cx);
            });
        }))
        .child(issue_dot(chip.dot, t))
        .child(chip.identifier.clone())
}

/// The card's text: the session and, while more than one host is listed,
/// its host's `chip`, the prompt while the card says it, its command, how
/// long it has waited and, after a refused answer, why.
fn card_text(
    facts: &CardFacts,
    chip: Option<&str>,
    prompt: bool,
    t: &UiTheme,
    cx: &Context<PhoneRoot>,
) -> Div {
    let card = &facts.card;
    let small = ui_px(cx, STATUS_TEXT_SIZE);
    // The label gives way last: it keeps its width up to the whole line,
    // the container name shrinking first, then the chip.
    let session = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .overflow_hidden()
        .child(
            line("phone-tray-label", card.label.clone())
                .flex_shrink_0()
                .max_w_full()
                .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD)),
        )
        .child(
            line("phone-tray-container", card.container_name.clone())
                .flex_1()
                .text_color(gpui::rgb(t.muted)),
        )
        .children(chip.map(|label| host_chip("phone-tray-host".to_owned(), label, t, cx)));
    let command = card.command.clone().map(|command| {
        line("phone-tray-command", command)
            .text_size(small)
            .text_color(gpui::rgb(t.text_2))
    });
    let age = card.since.map(|since| {
        line("phone-tray-age", needs_you::waited(facts.now, since))
            .text_size(small)
            .text_color(gpui::rgb(t.muted))
    });
    let refusal = facts.refusal.clone().map(|message| {
        div()
            .driver_id(|| "phone-tray-error".to_owned())
            .child(line("phone-tray-error-text", message))
            .text_size(small)
            .text_color(gpui::rgb(t.danger_text))
    });
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .min_w_0()
        .child(session)
        .when(prompt, |text| {
            text.child(
                div()
                    .driver_id(|| "phone-tray-text".to_owned())
                    .line_clamp(2)
                    .overflow_hidden()
                    .child(card.text.clone()),
            )
        })
        .children(command)
        .children(age)
        .children(refusal)
}

/// The header: `Needs you · {i} of {n}`, and a dot per card while there
/// are several, the shown one lit.
fn tray_header(arranged: &Arranged, t: &UiTheme, cx: &Context<PhoneRoot>) -> Div {
    let text = arranged.header().unwrap_or_default();
    let many = arranged.cards.len() > 1;
    let dots = (0..arranged.cards.len()).filter(|_| many).map(|at| {
        dot(if at == arranged.index {
            t.asking
        } else {
            t.muted
        })
        .size(px(6.0))
    });
    div()
        .driver_id(|| "phone-tray-header".to_owned())
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(ui_px(cx, STATUS_TEXT_SIZE))
        .text_color(gpui::rgb(t.asking))
        .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
        .child(line("phone-tray-header-text", text).flex_1())
        .children(dots)
}

/// Whether `handle`'s body has room to scroll by `delta`: the offset runs
/// from 0 at the top to `-max` at the bottom, so a negative delta heads for
/// the bottom. A pan moves a body that has room that way, and passes at its
/// top or bottom.
fn has_room(handle: &ScrollHandle, delta: Pixels) -> bool {
    if delta == px(0.0) {
        return false;
    }
    let offset = handle.offset().y;
    let max = handle.max_offset().y;
    if delta < px(0.0) {
        offset > -max
    } else {
        offset < px(0.0)
    }
}

/// A dot of `color`.
pub(super) fn dot(color: u32) -> Div {
    div()
        .flex_none()
        .size(px(DOT))
        .rounded_full()
        .bg(gpui::rgb(color))
}

/// A ring of `color`, the size of [`dot`].
fn ring(color: u32) -> Div {
    div()
        .flex_none()
        .size(px(DOT))
        .rounded_full()
        .border(px(RING_WIDTH))
        .border_color(gpui::rgb(color))
}

/// A row's leading mark for `tone`: a hollow ring while background work
/// runs, else a filled dot.
fn tone_mark(tone: Tone, t: &UiTheme) -> Div {
    let color = tone_color(tone, t);
    match tone {
        Tone::Background => ring(color),
        Tone::NeedsYou | Tone::Working | Tone::Quiet => dot(color),
    }
}

/// The colour a row's mark and status word take for `tone`.
pub(super) fn tone_color(tone: Tone, t: &UiTheme) -> u32 {
    match tone {
        Tone::NeedsYou => t.asking,
        Tone::Working | Tone::Background => t.working,
        Tone::Quiet => t.muted,
    }
}

/// The key a host's header and status are tagged with: the desktop's
/// host header's.
fn host_tag(host: &HostKey) -> &str {
    host.wire().unwrap_or("local")
}

/// Whether each of `home`'s hosts draws its rows as the ones it listed
/// before the phone came to the foreground: it lists a session row and has
/// not sent its list since. A host with no rows says nothing, so no line
/// comes or goes over an empty host, and one that listed since says nothing.
fn refreshing_hosts(root: &RootView, home: &Home) -> Vec<bool> {
    home.hosts
        .iter()
        .map(|host| !host.groups.is_empty() && !root.listed_since_foreground(&host.host))
        .collect()
}

/// Which of Home's list children are host headers, in host order, as
/// `home_list` builds them: the tray first while it is shown, then per host
/// its header, its refreshing line while `refreshing` says so, its note while
/// it has one and a child per group. Empty while no host has a header.
fn header_indexes(home: &Home, tray: bool, refreshing: &[bool]) -> Vec<usize> {
    if !home.host_headers {
        return Vec::new();
    }
    let mut at = usize::from(tray);
    home.hosts
        .iter()
        .enumerate()
        .map(|(index, host)| {
            let header = at;
            at += 1
                + usize::from(host.note.is_some())
                + usize::from(refreshing.get(index).copied().unwrap_or(false))
                + host.groups.len();
            header
        })
        .collect()
}

/// The index in Home's hosts of the host whose header is pinned over the
/// list's top, as `handle` last placed the list's children and scrolled
/// them; `headers` are the host headers' child indexes ([`header_indexes`]).
fn pinned_host_index(handle: &ScrollHandle, headers: &[usize]) -> Option<usize> {
    let list_top = handle.bounds().top();
    let tops: Vec<f32> = headers
        .iter()
        .map_while(|&ix| handle.bounds_for_item(ix))
        .map(|bounds| f32::from(bounds.top() - list_top))
        .collect();
    pinned_host(&tops, -f32::from(handle.offset().y))
}

/// A zero-size check drawn after Home's list: once the list's layout has
/// placed its children and clamped its offset, it works out the pinned host
/// again and, when that is not `drawn`, the one this frame pinned, asks for
/// another frame, so a list that changed without a scroll pins the right
/// header.
fn pin_check(handle: ScrollHandle, headers: Vec<usize>, drawn: Option<usize>) -> impl IntoElement {
    canvas(
        move |_, window: &mut Window, cx: &mut App| {
            if pinned_host_index(&handle, &headers) != drawn {
                // A refresh while drawing is ignored: ask once this frame is done.
                window.defer(cx, |window, _| window.refresh());
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_0()
}

/// `host`'s header state as the phone says it: [`phone_host_state`] over
/// the sidebar's.
pub(super) fn header_state(root: &RootView, host: &HostKey) -> HostHeaderState {
    let conn = root.conn_of(host);
    phone_host_state(
        conn.map(Connection::state),
        conn.map_or(0, Connection::attempt),
        root.holds_sessions(host),
        root.host_header_state(host),
    )
}

/// A host header's head row: its state's dot, its name and, while not
/// online, where its connection stands, the status tagged
/// `phone-home-{kind}-status-{tag}` and its word inside it
/// `phone-home-{kind}-status-{tag}-{word}`; the header adds its buttons
/// after it.
fn host_head(host: &HomeHost, state: HostHeaderState, kind: &str, t: &UiTheme, cx: &App) -> Div {
    let status = state.label().map(|text| {
        let status_id = format!("phone-home-{kind}-status-{}", host_tag(&host.host));
        let word_id = format!("{status_id}-{text}");
        div()
            .driver_id(|| status_id)
            .flex_none()
            .text_color(gpui::rgb(t.muted))
            .child(div().driver_id(|| word_id).child(text))
    });
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_h(px(TOUCH_TARGET))
        .px(px(SIDE_PADDING))
        .child(dot(state.dot(t)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                .child(host.label.clone()),
        )
        .children(status)
}

/// A row's second line: its status word in its tone's colour, then, while
/// `look.container`, the repo or workspace it sits under, unless it only
/// repeats the row's title, then, while more than one host is listed, its
/// host's `look.chip`, tagged by the row's `leaf`.
fn status_line(row: &HomeRow, leaf: &str, look: &RowLook<'_>, t: &UiTheme, cx: &App) -> Div {
    let chip = look
        .chip
        .map(|label| host_chip(format!("phone-home-row-host-{leaf}"), label, t, cx));
    let container = if look.container {
        row.container.clone().filter(|name| *name != row.label)
    } else {
        None
    };
    let container = container.map(|name| {
        line(&format!("phone-home-row-container-{leaf}"), name)
            .flex_1()
            .text_size(ui_px(cx, STATUS_TEXT_SIZE))
            .text_color(gpui::rgb(t.muted))
    });
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .min_w_0()
        .overflow_hidden()
        .child(
            div()
                .flex_none()
                .text_size(ui_px(cx, STATUS_TEXT_SIZE))
                .text_color(gpui::rgb(tone_color(row.tone, t)))
                .child(row.status),
        )
        .children(container)
        .children(chip)
}

/// `group`'s heading: its name and, while any of its sessions need the
/// owner, an amber wash, a dot and their count.
fn group_heading(group: &HomeGroup, t: &UiTheme, cx: &Context<PhoneRoot>) -> Div {
    let id = format!("phone-home-group-{}", group.key);
    let marked = group.needs_you > 0;
    let mark = marked.then(|| {
        let mark_id = format!("phone-home-needs-{}", group.key);
        div()
            .driver_id(|| mark_id)
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_color(gpui::rgb(t.asking))
            .child(dot(t.asking))
            .child(group.needs_you.to_string())
    });
    div()
        .driver_id(|| id)
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_h(px(TOUCH_TARGET))
        .px(px(SIDE_PADDING))
        .when(marked, |heading| heading.bg(gpui::rgba(t.ask_wash)))
        .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(group.name.clone()),
        )
        .children(mark)
}

/// What a Detached group says above its rows; it offers no Stop all.
fn detached_banner(t: &UiTheme, cx: &Context<PhoneRoot>) -> Div {
    div()
        .driver_id(|| "detached-banner".to_owned())
        .px(px(SIDE_PADDING))
        .py(px(4.0))
        .text_size(ui_px(cx, STATUS_TEXT_SIZE))
        .text_color(gpui::rgb(t.muted))
        .child(DETACHED_BANNER)
}

/// What a host says under its header while the order picked cannot apply
/// to it.
fn note_line(host: &HostKey, note: &'static str, t: &UiTheme, cx: &Context<PhoneRoot>) -> Div {
    let id = format!("phone-home-note-{}", host_tag(host));
    div()
        .driver_id(|| id)
        .px(px(SIDE_PADDING))
        .py(px(4.0))
        .text_size(ui_px(cx, STATUS_TEXT_SIZE))
        .text_color(gpui::rgb(t.muted))
        .child(note)
}

/// What a host says while its rows are the ones it listed before the phone
/// came to the foreground: under its header, or at its place with one host,
/// over its groups.
fn refreshing_line(host: &HostKey, t: &UiTheme, cx: &Context<PhoneRoot>) -> Div {
    let id = format!("phone-home-refreshing-{}", host_tag(host));
    div()
        .driver_id(|| id)
        .px(px(SIDE_PADDING))
        .py(px(4.0))
        .text_size(ui_px(cx, STATUS_TEXT_SIZE))
        .text_color(gpui::rgb(t.muted))
        .child(REFRESHING_TEXT)
}

/// How a host's rows draw: its chip while more than one host is listed,
/// whether the rows are the ones it listed before the phone came to the
/// foreground, and whether they name the repo or workspace they sit under;
/// with them, the Linear chip the row's title draws, while it names one of
/// its host's teams' identifiers.
#[derive(Clone)]
struct RowLook<'a> {
    chip: Option<&'a str>,
    refreshing: bool,
    issue: Option<TitleChip>,
    container: bool,
}

/// The line between two rows of a group, inset by the side padding.
fn hairline(t: &UiTheme) -> Div {
    div()
        .flex_none()
        .h(px(1.0))
        .mx(px(SIDE_PADDING))
        .bg(gpui::rgb(t.line))
}

/// Home's line with nothing to list.
fn empty_line(t: &UiTheme) -> Div {
    div()
        .driver_id(|| "phone-home-empty".to_owned())
        .flex()
        .items_center()
        .min_h(px(TOUCH_TARGET))
        .px(px(SIDE_PADDING))
        .text_color(gpui::rgb(t.muted))
        .child(EMPTY_TEXT)
}

impl PhoneRoot {
    /// Home: each open host's groups, under a header per host while more
    /// than one is open, scrolling within the height it is given.
    /// Beside it, the layer drawn after the list: the header of the host
    /// scrolled past the list's top, drawn over that top while more than
    /// one host is listed, and the check that pins again once the list's
    /// layout is done.
    pub(super) fn home_list(&self, cx: &mut Context<Self>) -> (Stateful<Div>, Option<Div>) {
        let home = self.home(cx);
        let t = theme(cx);
        let mut children: Vec<Div> = self.needs_you_tray(&home, cx).into_iter().collect();
        let tray = !children.is_empty();
        let refreshing = {
            let root = self.root.read(cx);
            refreshing_hosts(root, &home)
        };
        for (at, host) in home.hosts.iter().enumerate() {
            if home.host_headers {
                let (state, parts) = {
                    let root = self.root.read(cx);
                    let newest = self.hosts.release.newest();
                    (
                        header_state(root, &host.host),
                        row_parts(root, &host.host, newest),
                    )
                };
                children.push(Self::host_header(host, state, &parts, &t, cx));
            }
            let refreshing = refreshing.get(at).copied().unwrap_or(false);
            if refreshing {
                children.push(refreshing_line(&host.host, &t, cx));
            }
            if let Some(note) = host.note {
                children.push(note_line(&host.host, note, &t, cx));
            }
            let look = RowLook {
                chip: home.host_chip(&host.host),
                refreshing,
                issue: None,
                container: false,
            };
            for group in &host.groups {
                let selected = self.selected_in(group);
                children.push(self.home_group(group, selected.as_deref(), &look, &t, cx));
            }
        }
        if home.rows().next().is_none() {
            children.push(empty_line(&t));
        }
        let headers = header_indexes(&home, tray, &refreshing);
        let drawn = pinned_host_index(&self.home_scroll, &headers);
        let pinned = self.pinned_header(&home, drawn, &t, cx);
        // After the list, so its check runs once the list's layout is done.
        let over = div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .child(pin_check(self.home_scroll.clone(), headers, drawn))
            .children(pinned);
        let list = div()
            .id("phone-home")
            .driver_id(|| "phone-home".to_owned())
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            // A sideways swipe on the tray's card must not scroll the list.
            .restrict_scroll_to_axis()
            .track_scroll(&self.home_scroll)
            // The handle holds the last frame's place: draw again with it.
            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
            .children(children);
        (list, Some(over))
    }

    /// The pinned host's header over the list's top, `index` in
    /// `home.hosts`: its head row alone, on the header's ground, taking taps
    /// without acting on them; `None` while no header has scrolled past the
    /// top.
    fn pinned_header(
        &self,
        home: &Home,
        index: Option<usize>,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let host = home.hosts.get(index?)?;
        let root = self.root.read(cx);
        let state = header_state(root, &host.host);
        let behind = row_parts(root, &host.host, self.hosts.release.newest()).behind;
        let tag = host_tag(&host.host);
        let badge = behind.then(|| behind_badge(format!("phone-home-pinned-behind-{tag}"), t, cx));
        let id = format!("phone-home-pinned-{tag}");
        Some(
            div()
                .driver_id(|| id)
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .bg(gpui::rgb(t.raised))
                // A tap stops here; a pan from it still scrolls the list.
                .block_mouse_except_scroll()
                .child(host_head(host, state, "pinned", t, cx).children(badge)),
        )
    }

    /// The tag of the host whose header Home pins over its list's top now
    /// ([`HostKey::wire`], or `local`), as the list's last frame placed it;
    /// `None` while nothing is pinned.
    #[must_use]
    pub fn pinned_host(&self, cx: &App) -> Option<String> {
        let home = self.home(cx);
        let tray = self.tray_now(cx).is_some();
        let refreshing = refreshing_hosts(self.root.read(cx), &home);
        let headers = header_indexes(&home, tray, &refreshing);
        let index = pinned_host_index(&self.home_scroll, &headers);
        let host = home.hosts.get(index?)?;
        Some(host_tag(&host.host).to_owned())
    }

    /// The host chip Home draws on session `session_id`'s row now, the
    /// first row listing that id; `None` while it draws none.
    #[must_use]
    pub fn home_row_chip(&self, session_id: &str, cx: &App) -> Option<String> {
        let home = self.home(cx);
        let row = home.rows().find(|row| row.session_id == session_id)?;
        home.host_chip(&row.host).map(str::to_owned)
    }

    /// Home's list scroll, which a shot sets to draw the list scrolled.
    #[must_use]
    pub fn home_scroll(&self) -> ScrollHandle {
        self.home_scroll.clone()
    }

    /// The Needs you tray: the card the tray shows, drawn off its place by
    /// the swipe in progress, its host's chip read from `home`; `None`
    /// while no session needs the owner.
    fn needs_you_tray(&self, home: &Home, cx: &mut Context<Self>) -> Option<Div> {
        let (arranged, facts) = self.tray_now(cx)?;
        let ages = arranged.cards.iter().filter_map(|card| card.since);
        self.tray_youngest
            .set(ages.map(|since| facts.now - since).min());
        let chip = home.host_chip(&facts.card.key.host);
        let t = theme(cx);
        let card = div()
            .driver_id(|| "phone-tray-card".to_owned())
            .relative()
            .left(px(self.tray.offset()))
            .h(px(tray_card_height(self.layout, self.pane_height)))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(TRAY_CARD_GAP))
            .p(px(TRAY_CARD_PAD))
            .rounded(px(10.0))
            .border_1()
            .border_color(gpui::rgb(t.asking))
            .bg(gpui::rgba(t.ask_wash))
            .child(tray_header(&arranged, &t, cx))
            .child(self.tray_body(&facts, chip, &t, cx))
            .child(Self::tray_buttons(&facts.card, cx));
        Some(
            div()
                .driver_id(|| "phone-tray".to_owned())
                .flex_none()
                .px(px(SIDE_PADDING))
                .py(px(8.0))
                .on_scroll(cx.listener(Self::tray_scrolled))
                .child(card),
        )
    }

    /// The Needs you tray's header as Home draws it now, `Needs you · 1 of
    /// 2`; `None` while the tray is hidden.
    #[must_use]
    pub fn tray_header(&self, cx: &App) -> Option<String> {
        self.tray_now(cx)?.0.header()
    }

    /// Arms the root's live-time timer for what this draw of the phone shows,
    /// once the draw's update is over; called after the page is built, which
    /// notes the tray's youngest age.
    pub(super) fn arm_live_times(&self, host_open: bool, cx: &mut Context<Self>) {
        let tray = self
            .tray_youngest
            .take()
            .filter(|_| self.home_sheet_over(host_open, cx))
            .map(Shown::Age);
        let spawn = self.spawn.is_some().then_some(Shown::Surface);
        let shown: Vec<Shown> = tray.into_iter().chain(spawn).collect();
        let root = self.root.clone();
        cx.defer(move |cx| root.update(cx, |root, cx| root.set_phone_shown(shown, cx)));
    }

    /// The shown card's age as the tray draws it.
    #[must_use]
    pub fn tray_age(&self, cx: &App) -> Option<String> {
        let facts = self.tray_now(cx)?.1;
        facts
            .card
            .since
            .map(|since| needs_you::waited(facts.now, since))
    }

    /// Why the daemon refused the last answer to the card the tray shows,
    /// while that card's wait holds.
    #[must_use]
    pub fn tray_refusal(&self, cx: &App) -> Option<String> {
        self.tray_now(cx)?.1.refusal
    }

    /// The tray's cards as drawn now and the shown card's facts; `None`
    /// while no session needs the owner.
    fn tray_now(&self, cx: &App) -> Option<(Arranged, CardFacts)> {
        let root = self.root.read(cx);
        let open = |host: &HostKey| root.conn_of(host).is_some_and(Connection::is_open);
        let cards = tray::cards(&root.sidebar, open, |host, id| root.phone_ask(host, id));
        let arranged = self.tray.arrange(cards);
        let card = arranged.shown()?.clone();
        let refusal = card.since.and_then(|since| {
            root.answer_refusal(&card.key.host, &card.key.session_id, since)
                .map(str::to_owned)
        });
        let now = root.wall_now();
        Some((arranged, CardFacts { card, now, refusal }))
    }

    /// The card's scrolling body: the session and its wait, then the answer
    /// rows of a card the tray can answer, or every question and option of
    /// one it cannot. Its scroll is the shown card's own, and a vertical
    /// pan in it moves it alone while it has room.
    fn tray_body(
        &self,
        facts: &CardFacts,
        chip: Option<&str>,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let card = &facts.card;
        let listed = matches!(card.buttons, Buttons::Open) && !card.questions.is_empty();
        let handle = self.tray.body_scroll(&card.key);
        let id = format!(
            "phone-tray-body-{}-{}",
            host_tag(&card.key.host),
            card.key.session_id
        );
        let scrolled = handle.clone();
        let sideways = Rc::new(Cell::new(false));
        let seen = Rc::clone(&sideways);
        let body = div()
            .id(id)
            .driver_id(|| "phone-tray-body".to_owned())
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&handle)
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                this.tray_body_scrolled(&scrolled, &seen, event, window, cx);
            }))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(card_text(facts, chip, !listed, t, cx));
        if listed {
            let look = chat_cards::TrayLook {
                offset: ui_text_size(cx),
                shift: ui_weight_shift(cx),
                prefix: "phone-tray",
                min_height: TOUCH_TARGET,
                theme: t,
            };
            body.children(chat_cards::tray_questions(&look, &card.questions))
        } else {
            body.children(Self::tray_answers(card, t, cx))
        }
    }

    /// A pan over the card's body: a vertical move with the body's room left
    /// in that direction scrolls the body alone, so Home's list holds still;
    /// at the body's top or bottom the move goes on to the list, as does any
    /// sideways travel, so the tray's swipe still sees the whole gesture. A
    /// gesture that never travelled sideways ends the tray's swipe here when
    /// the lift carries the last of its vertical travel, so the list takes
    /// none of it.
    fn tray_body_scrolled(
        &mut self,
        handle: &ScrollHandle,
        sideways: &Cell<bool>,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = event
            .delta
            .pixel_delta(window.line_height(), handle.bounds().size);
        match event.touch_phase {
            TouchPhase::Started => {
                sideways.set(false);
                if delta.x == px(0.0) && has_room(handle, delta.y) {
                    // The recogniser folds the gesture's first travel into
                    // its start: the tray still begins the gesture, but the
                    // list takes none of it.
                    let at = cx.background_executor().now();
                    self.tray.touch_started(0.0, at);
                    cx.stop_propagation();
                }
            }
            TouchPhase::Moved => {
                if delta.x != px(0.0) {
                    sideways.set(true);
                } else if has_room(handle, delta.y) {
                    cx.stop_propagation();
                }
            }
            TouchPhase::Ended => {
                if !sideways.get() && delta.x == px(0.0) && has_room(handle, delta.y) {
                    self.tray.touch_cancelled();
                    cx.stop_propagation();
                }
            }
            TouchPhase::Cancelled => sideways.set(false),
        }
    }

    /// A card's answer rows: one per button the tray can send, a full-width
    /// row at the phone's touch target, its description under its label.
    fn tray_answers(card: &TrayCard, t: &UiTheme, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let Buttons::Answer { since, buttons } = &card.buttons else {
            return Vec::new();
        };
        let since = *since;
        buttons
            .iter()
            .enumerate()
            .map(|(at, button)| {
                let id = format!("phone-tray-choice-{}", at + 1);
                let session_id = card.key.session_id.clone();
                let host = card.key.host.clone();
                let choice = button.choice.clone();
                let description_selector = button
                    .description
                    .as_ref()
                    .map(|_| format!("phone-tray-choice-desc-{}", at + 1));
                let row = chat_cards::option_row(
                    chat_cards::OptionRow {
                        offset: ui_text_size(cx),
                        shift: ui_weight_shift(cx),
                        selector: &id,
                        label: &button.label,
                        description: button.description.as_deref(),
                        description_selector,
                        selected: false,
                        enabled: true,
                        read_only: false,
                        min_height: Some(TOUCH_TARGET),
                    },
                    t,
                );
                row.w_full()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.root.update(cx, |root, cx| {
                            root.answer_from_dashboard(
                                &host,
                                &session_id,
                                since,
                                choice.clone(),
                                cx,
                            );
                        });
                    }))
            })
            .collect()
    }

    /// The card's pinned footer: `Open`, which shows the session's page.
    fn tray_buttons(card: &TrayCard, cx: &mut Context<Self>) -> Div {
        let host = card.key.host.clone();
        let session_id = card.key.session_id.clone();
        div().flex().justify_end().min_h(px(TOUCH_TARGET)).child(
            phone_button("phone-tray-open", ButtonKind::Primary, cx)
                .min_h(px(TOUCH_TARGET))
                .child(OPEN_LABEL)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open_session(host.clone(), &session_id, cx);
                })),
        )
    }

    /// A pan over the tray: its sideways travel feeds the swipe; a vertical
    /// pan travels nothing sideways and scrolls the list as before.
    fn tray_scrolled(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let dx = f32::from(
            event
                .delta
                .pixel_delta(window.line_height(), window.viewport_size())
                .x,
        );
        let at = cx.background_executor().now();
        match event.touch_phase {
            TouchPhase::Started => self.tray.touch_started(dx, at),
            TouchPhase::Moved => self.tray.touch_moved(dx, at),
            TouchPhase::Ended => {
                // The tray spans the list pane in two panes, else the window.
                let list = if self.layout.two_pane() {
                    LIST_PANE_WIDTH
                } else {
                    f32::from(window.viewport_size().width)
                };
                let lift = self.tray.touch_ended(dx, at, list - 2.0 * SIDE_PADDING);
                if lift.swiped {
                    // The release starts a fling's coast, and a touch that
                    // lands during one is caught: it could never be a tap.
                    // Stopping it here leaves the next touch free to tap.
                    window.stop_touch_momentum();
                }
            }
            TouchPhase::Cancelled => self.tray.touch_cancelled(),
        }
        cx.notify();
    }

    /// `host`'s header, drawn only while more than one host is listed: its
    /// state's dot, its name, where its connection stands while not online,
    /// `Pair` while it has not approved this phone and `Retry` while it is
    /// offline, as the desktop's host header says them; under it the parts
    /// its connection calls for, drawn as its row on the hosts screen draws
    /// them.
    fn host_header(
        host: &HomeHost,
        state: HostHeaderState,
        parts: &RowParts,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Div {
        let tag = host_tag(&host.host);
        let id = format!("phone-home-host-{tag}");
        let name = saved_name(&host.host);
        let pair = (state == HostHeaderState::NotPaired).then(|| {
            let key = host.host.clone();
            phone_button(
                &format!("phone-home-host-pair-{tag}"),
                ButtonKind::Primary,
                cx,
            )
            .flex_none()
            .min_h(px(TOUCH_TARGET))
            .child(PAIR_LABEL)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.pair(&key, window, cx);
            }))
        });
        let redial = parts.redial.then(|| {
            Self::retry_button(name, &host.host, cx)
                .flex_none()
                .min_h(px(TOUCH_TARGET))
        });
        let badge = parts
            .behind
            .then(|| behind_badge(format!("phone-home-host-behind-{tag}"), t, cx));
        let head = host_head(host, state, "host", t, cx)
            .children(badge)
            .children(pair)
            .children(redial);
        let mut extra = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(SIDE_PADDING))
            .pb(px(6.0));
        if let Some(fingerprint) = parts.prompt.as_deref() {
            extra = extra.child(Self::host_key_prompt(name, &host.host, fingerprint, t, cx));
        }
        if let Some(reason) = parts.reason.as_deref() {
            extra = extra.child(Self::reason_line(name, reason, t));
        }
        if parts.retry {
            extra = extra.child(Self::retry_line(name, &host.host, cx));
        }
        div()
            .driver_id(|| id)
            .flex()
            .flex_col()
            .bg(gpui::rgb(t.raised))
            .child(head)
            .when(
                parts.prompt.is_some() || parts.reason.is_some() || parts.retry,
                |header| header.child(extra),
            )
    }

    /// The identifier the Home row of `session_id` draws as its title's
    /// chip, while its title names one of its host's teams' identifiers.
    #[must_use]
    pub fn home_row_issue(&self, session_id: &str, cx: &App) -> Option<String> {
        let home = self.home(cx);
        let row = home.rows().find(|row| row.session_id == session_id)?;
        let look = RowLook {
            chip: None,
            refreshing: false,
            issue: None,
            container: false,
        };
        self.row_look(row, &look, cx)
            .issue
            .map(|chip| chip.identifier)
    }

    /// The id of the session in `group` selected beside the list, in two
    /// panes.
    fn selected_in(&self, group: &HomeGroup) -> Option<String> {
        group
            .rows
            .iter()
            .find(|row| self.is_selected(&row.host, &row.session_id))
            .map(|row| row.session_id.clone())
    }

    /// `group`'s heading, its banner when Detached, then its rows with a
    /// hairline between each two, the one whose session is `selected`
    /// marked.
    fn home_group(
        &self,
        group: &HomeGroup,
        selected: Option<&str>,
        look: &RowLook<'_>,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Div {
        let banner = group.detached.then(|| detached_banner(t, cx));
        let mut body = div()
            .flex()
            .flex_col()
            .child(group_heading(group, t, cx))
            .children(banner);
        for (at, row) in group.rows.iter().enumerate() {
            if at > 0 {
                body = body.child(hairline(t));
            }
            let chosen = selected == Some(row.session_id.as_str());
            let mut row_look = self.row_look(row, look, cx);
            row_look.container = group.show_container;
            body = body.child(Self::session_row(row, chosen, &row_look, t, cx));
        }
        body
    }

    /// `look`, with `row`'s title's Linear chip, while it names one of its
    /// host's teams' identifiers.
    fn row_look<'a>(&self, row: &HomeRow, look: &RowLook<'a>, cx: &App) -> RowLook<'a> {
        let issue = self.root.read(cx).title_chips().chip(&row.host, &row.label);
        RowLook {
            chip: look.chip,
            refreshing: look.refreshing,
            issue,
            container: look.container,
        }
    }

    /// Home's header button that opens the sort sheet.
    pub(super) fn sort_button(cx: &mut Context<Self>) -> Stateful<Div> {
        phone_button("phone-home-sort", ButtonKind::Outlined, cx)
            .min_h(px(TOUCH_TARGET))
            .flex_none()
            .child(SORT_LABEL)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.sort_menu = true;
                cx.notify();
            }))
    }

    /// Picks `order` for Home: saved, and the sheet closes.
    fn choose_order(&mut self, order: PhoneOrder, cx: &mut Context<Self>) {
        tracing::debug!(?order, "phone: Home's order picked");
        self.sort_menu = false;
        self.root
            .update(cx, |root, cx| root.set_phone_order(order, cx));
        cx.notify();
    }

    /// Flips whether Home gathers the sessions waiting on the owner first:
    /// saved, and the sheet stays open.
    fn toggle_needs_you_first(&mut self, cx: &mut Context<Self>) {
        let on = !self.root.read(cx).sidebar.ui_state().phone_needs_you_first;
        tracing::debug!(on, "phone: Home's Needs you first switched");
        self.root
            .update(cx, |root, cx| root.set_phone_needs_you_first(on, cx));
        cx.notify();
    }

    /// The sort sheet over a scrim, as the long-press sheet draws: its
    /// title, a row per order with the current one checked, the Needs you
    /// first switch, then Cancel, its bottom clear of `bottom`'s home
    /// indicator. `None` while closed.
    pub(super) fn sort_sheet_layer(&self, bottom: Pixels, cx: &mut Context<Self>) -> Option<Div> {
        if !self.sort_menu {
            return None;
        }
        let t = theme(cx);
        let current = self.root.read(cx).sidebar.ui_state().phone_order;
        let needs_you_on = self.root.read(cx).sidebar.ui_state().phone_needs_you_first;
        let close = |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
            this.sort_menu = false;
            cx.notify();
        };
        let scrim = div()
            .id("phone-home-sort-scrim")
            .driver_id(|| "phone-home-sort-scrim".to_owned())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(gpui::rgba(t.scrim))
            .occlude()
            .on_click(cx.listener(close));
        let rows: Vec<Stateful<Div>> = ORDERS
            .iter()
            .map(|&entry| Self::sort_row(entry, entry.0 == current, &t, cx))
            .collect();
        let toggle = crate::spawn_view::checkbox_row(
            ui_text_size(cx),
            ui_weight_shift(cx),
            "phone-home-sort-needs-you",
            needs_you_on,
            false,
            NEEDS_YOU_LABEL,
            &t,
        )
        .min_h(px(TOUCH_TARGET))
        .items_center()
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_needs_you_first(cx)));
        let panel = div()
            .id("phone-home-sort-sheet")
            .driver_id(|| "phone-home-sort-sheet".to_owned())
            .occlude()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(16.0))
            .pt(px(16.0))
            .pb(bottom + px(16.0))
            .rounded_t(px(14.0))
            .border_t_1()
            .border_color(gpui::rgb(t.line))
            .bg(gpui::rgb(t.raised))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_h(px(TOUCH_TARGET))
                    .px(px(4.0))
                    .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                    .child(SORT_LABEL),
            )
            .child(div().flex().flex_col().children(rows))
            .child(toggle)
            .child(
                Self::sheet_button("phone-home-sort-cancel", ButtonKind::Outlined, cx)
                    .child(CANCEL_LABEL)
                    .on_click(cx.listener(close)),
            );
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .flex_col()
                .justify_end()
                .child(scrim)
                .child(panel),
        )
    }

    /// One order's row in the sort sheet (`entry` as [`ORDERS`] lists it),
    /// as Appearance's theme rows draw: the check while it is `current`,
    /// then its label, a touch target tall; a tap picks it.
    fn sort_row(
        entry: (PhoneOrder, &str, &'static str),
        current: bool,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (order, key, label) = entry;
        let id = format!("phone-home-sort-{key}");
        let check_id = format!("{id}-check");
        let mark = div()
            .flex_none()
            .w(px(18.0))
            .text_size(ui_px(cx, crate::UI_TEXT_SIZE))
            .when(current, |mark| mark.driver_id(|| check_id).child(CHECK));
        div()
            .id(SharedString::from(id.clone()))
            .driver_id(|| id)
            .flex()
            .items_center()
            .gap(px(10.0))
            .min_h(px(TOUCH_TARGET))
            .px(px(4.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(gpui::rgb(t.line))
            .child(mark)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(ui_px(cx, crate::UI_TEXT_SIZE))
                    .child(label),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.choose_order(order, cx)))
    }

    /// One session's row: a dot, its label and its status word, then a
    /// chevron at its right edge, on the raised ground with an accent edge
    /// while `selected` and while a finger is down on it; a tap anywhere on
    /// it shows the session (nothing while it is the one selected), a long
    /// press opens its sheet.
    fn session_row(
        row: &HomeRow,
        selected: bool,
        look: &RowLook<'_>,
        t: &UiTheme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let leaf = leaf_key(&row.host, &row.session_id);
        let id = format!("phone-home-row-{leaf}");
        let chevron_id = format!("{id}-chevron");
        let raised = t.raised;
        let mark = selected.then(|| {
            let mark_id = format!("phone-home-row-selected-{leaf}");
            div()
                .driver_id(|| mark_id)
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(px(SELECTED_EDGE_WIDTH))
                .bg(gpui::rgb(t.accent))
        });
        let status_mark = tone_mark(row.tone, t).when(row.tone == Tone::Background, |ring| {
            let ring_id = format!("phone-home-ring-{leaf}");
            ring.driver_id(|| ring_id)
        });
        let host = row.host.clone();
        let session_id = row.session_id.clone();
        let phone = cx.weak_entity();
        let (press_host, press_id) = (row.host.clone(), row.session_id.clone());
        let long_press = long_press_area(move |_, _, cx| {
            // Fails only when the phone's root is gone.
            phone
                .update(cx, |this, cx| {
                    this.open_sheet(press_host.clone(), &press_id, cx);
                })
                .ok();
        });
        div()
            .id(SharedString::from(id.clone()))
            .driver_id(|| id)
            .relative()
            .flex()
            .items_center()
            .gap(px(10.0))
            .min_h(px(TOUCH_TARGET))
            .px(px(SIDE_PADDING))
            .py(px(6.0))
            .when(row.tone == Tone::NeedsYou, |line| {
                line.bg(gpui::rgba(t.ask_wash))
            })
            .when(selected, |line| line.bg(gpui::rgb(t.raised)))
            .active(move |line| line.bg(gpui::rgb(raised)))
            .when(look.refreshing, |line| {
                line.opacity(crate::spawn_view::DISABLED_OPACITY)
            })
            .children(mark)
            .child(status_mark)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(TITLE_CHIP_GAP))
                            .min_w_0()
                            .children(look.issue.as_ref().map(|chip| {
                                title_chip(
                                    &format!("phone-home-row-chip-{}", row.session_id),
                                    chip,
                                    t,
                                    cx,
                                )
                            }))
                            .child(
                                div()
                                    .truncate()
                                    .min_w_0()
                                    .flex_1()
                                    .text_size(ui_px(cx, crate::UI_TEXT_SIZE))
                                    .child(look.issue.as_ref().map_or_else(
                                        || row.label.clone(),
                                        |chip| chip.rest.clone(),
                                    )),
                            ),
                    )
                    .child(status_line(row, &leaf, look, t, cx)),
            )
            .child(
                div()
                    .driver_id(|| chevron_id)
                    .flex_none()
                    .text_color(gpui::rgb(t.muted))
                    .child(CHEVRON),
            )
            .child(long_press)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if !this.is_selected(&host, &session_id) {
                    this.open_session(host.clone(), &session_id, cx);
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{TRAY_CARD_MIN, tray_card_height};
    use crate::phone::{PhoneLayout, content_padding};
    use gpui::{Edges, Size, WindowInsets, px};

    /// The landscape list pane gives the card half its height, and every
    /// other layout keeps the card's own.
    #[test]
    fn tray_card_height_leaves_half_the_landscape_pane() {
        assert_eq!(tray_card_height(PhoneLayout::TerminalFull, 402.0), 201.0);
        assert_eq!(tray_card_height(PhoneLayout::TerminalFull, 800.0), 356.0);
        assert_eq!(tray_card_height(PhoneLayout::TwoPane, 402.0), 356.0);
        assert_eq!(tray_card_height(PhoneLayout::Single, 402.0), 356.0);
    }

    /// On its side the card takes half the pane the keyboard leaves Home's
    /// list, its floor once half would clip `Open`, and its own height in a
    /// tall pane, never more than the pane itself; with the keyboard down it
    /// keeps the height it had.
    #[test]
    fn tray_card_height_leaves_half_the_pane_under_the_keyboard() {
        let viewport = Size {
            width: px(874.0),
            height: px(402.0),
        };
        let up = WindowInsets {
            safe_area: Edges {
                bottom: px(21.0),
                ..Edges::default()
            },
            ime: Edges {
                bottom: px(300.0),
                ..Edges::default()
            },
            ..WindowInsets::default()
        };
        let padding = content_padding(&up);
        let pane = f32::from(viewport.height) - f32::from(padding.top) - f32::from(padding.bottom);
        assert_eq!(pane, 102.0, "the keyboard leaves the pane 102 pt");
        assert_eq!(
            tray_card_height(PhoneLayout::TerminalFull, pane),
            TRAY_CARD_MIN,
            "half of the squeezed pane would clip Open"
        );
        assert_eq!(
            tray_card_height(PhoneLayout::TerminalFull, 300.0),
            150.0,
            "a pane that holds half keeps half"
        );
        assert_eq!(
            tray_card_height(PhoneLayout::TerminalFull, 800.0),
            356.0,
            "a tall pane keeps the card's own height"
        );
        assert_eq!(
            tray_card_height(PhoneLayout::TerminalFull, 60.0),
            60.0,
            "the card is never taller than its pane"
        );

        let down = WindowInsets {
            safe_area: up.safe_area,
            ..WindowInsets::default()
        };
        let padding = content_padding(&down);
        let pane = f32::from(viewport.height) - f32::from(padding.top) - f32::from(padding.bottom);
        assert_eq!(
            tray_card_height(PhoneLayout::TerminalFull, pane),
            190.5,
            "with the keyboard down the card keeps its place"
        );
    }
}
