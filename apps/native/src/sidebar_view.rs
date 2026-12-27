//! Renders the activity rail, the panel it picks and the drag divider beside
//! the terminal; the sessions panel is a header, the spawn toolbar, and
//! container rows with their session leaves.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::Pick;
use crate::assets::{
    SIDEBAR_BRANCH_ICON, SIDEBAR_CHEVRON_DOWN_ICON, SIDEBAR_CHEVRON_RIGHT_ICON,
    SIDEBAR_COLLAPSE_ALL_ICON, SIDEBAR_EXPAND_ALL_ICON, SIDEBAR_FOLDER_ICON, SIDEBAR_MORE_ICON,
    SIDEBAR_PLAY_ICON, SIDEBAR_PLUS_ICON, SIDEBAR_SHELL_ICON, SIDEBAR_TABS_ICON,
    SIDEBAR_WORKSPACE_ICON,
};
use crate::buttons::{ButtonSize, Layer, focus_ring, outlined_button, primary_button};
use crate::connection::{Connection, State};
use crate::drag::{self, DragPayload, Side, SidebarRow};
use crate::driver_id::DriverId as _;
use crate::ellipsis::{ellipsized, truncating};
use crate::fonts::{self, DEFAULT_FAMILY};
use crate::fonts::{ui_px, ui_px_at};
use crate::grid_view::{ADD_REPO_TIP, HostLabel, NO_REPOS_TIP, SPAWN_TIP};
use crate::launch_last;
use crate::linear_card::{TitleChip, TitleChips};
use crate::linear_card_view::{CARD_GAP, card_tooltip, issue_dot};
use crate::palette::ROW_GAP;
use crate::preset_launch::LaunchHighlight;
use crate::remote_mode::{Capabilities, sidebar_no_repos_note};
use crate::repo_add::RepoAdd;
use crate::runtime_icon::runtime_icon_view;
use crate::session_actions::inline_actions;
use crate::session_menu::disabled_row;
use crate::session_menu::{
    BorderedButton, MENU_MAX_SHARE, MenuContainer, bordered_button, menu_frame, menu_item,
    menu_separator,
};
use crate::sidebar::{
    Activity, Container, ContainerKind, DETACHED_BANNER, HostGroup, Leaf, LeafDensity, LeafKind,
    RepoFilter, RepoSort, SessionsUnderRepos, SidebarView, SubagentRows, can_attach, chip_tip,
    fold_all_target, session_fold_states,
};
use crate::spawn_view::SpawnEntry;
use crate::status_glyph::{GlyphSize, glyph, glyph_view, marker_mode};
use crate::subagents;
use crate::tab_bar::host_chip;
use crate::tabs::{SessionRef, TabPill};
use crate::target::HostKey;
use crate::target::Target;
use crate::ui_theme::{UiTheme, theme};
use crate::{Drag, RootView, UI_TEXT_SIZE, drag_handle, tagged_text, tooltip};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Corners, Div, DragMoveEvent, Entity, FontWeight,
    MouseButton, MouseDownEvent, PathBuilder, Pixels, Point, SharedString, Stateful, StyledText,
    Svg, TextRun, Window, anchored, canvas, deferred, div, font, point, prelude::*, px, svg,
};
use protocol::{ClientMessage, ContainerRef, SessionStatus};

/// A row's height: one line of text, in a resizable pane or a table.
pub(crate) const ROW_HEIGHT: f32 = 22.0;
pub(crate) const ROW_PADDING: f32 = 8.0;
const LEAF_INDENT: f32 = 22.0;
const TAG_TEXT_SIZE: f32 = 10.0;
const ACCENT_STRIPE_WIDTH: f32 = 3.0;
/// How far the stripe sits from the leaf's left, top and bottom edges.
const STRIPE_LEFT: f32 = 3.0;
const STRIPE_INSET_Y: f32 = 7.0;
/// The sessions body's inset: 8 px at the sides, 2 px at the top and
/// bottom.
const BODY_INSET_X: f32 = 8.0;
const BODY_INSET_Y: f32 = 2.0;
/// A leaf's left padding, before its glyph.
const LEAF_PAD_LEFT: f32 = 12.0;
/// How far a nested leaf's card, stripe included, sits right of its host's
/// per level of [`Leaf::depth`].
const NEST_INDENT: f32 = 14.0;
/// How far every leaf's card sits right of its container header, so the
/// leaf's stripe does not sit under the header's.
const LEAF_INSET: f32 = 8.0;
/// How far a container header's stripe sits from the row's top and bottom.
const HEADER_STRIPE_INSET_Y: f32 = 3.0;
/// The gap between a tab header's stripe slices.
const STRIPE_SLICE_GAP: f32 = 2.0;
/// The shortest a tab header's stripe slice may draw beside that gap.
const STRIPE_SLICE_MIN_WITH_GAP: f32 = 3.0;
/// The shortest a tab header's stripe slice may draw with no gap.
const STRIPE_SLICE_MIN: f32 = 2.0;
/// A Compact leaf's one line, in a pane that resizes.
const COMPACT_LEAF_HEIGHT: f32 = 26.0;
/// The subline's and chip row's indent under the label, past the glyph.
const SUBLINE_INDENT: f32 = 20.0;
const SUBLINE_TEXT_SIZE: f32 = 11.5;
/// The gap between the subline's text and chips.
const SUBLINE_GAP: f32 = 8.0;
/// The line the sessions body shows when the Active filter leaves no repo or
/// workspace row.
const NO_ACTIVE_REPOS: &str = "No active repos or workspaces";
/// The widest a `T:<name>` chip grows before its name truncates; its tooltip carries the whole name.
const PILL_MAX_WIDTH: f32 = 96.0;

/// Which window the sessions panel is drawn for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SidebarChrome {
    /// The desktop's panel beside the panes: its header, its spawn toolbar,
    /// and rows that select, launch, drag and open menus.
    Desktop,
}

/// How wide the sessions panel draws and for which window.
#[derive(Clone, Copy)]
struct PanelLayout {
    width: f32,
    chrome: SidebarChrome,
}

impl RootView {
    /// The rail, the panel it picks with its divider, and the terminal pane
    /// side by side; a folded panel leaves the rail alone.
    pub(crate) fn main_row(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        let row = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.0))
            .child(self.activity_rail(cx));
        let row = if self.sidebar.is_collapsed() {
            row
        } else {
            let width = self.sidebar.width(window.viewport_size().width / px(1.0));
            let active = matches!(self.drag, Some(Drag::Sidebar));
            let panel = match self.shown_activity() {
                Activity::Sessions => self.sidebar_panel(width, SidebarChrome::Desktop, window, cx),
                Activity::SourceControl => self.source_control_view(width, window, cx),
                Activity::NeedsYou => self.needs_you_view(width, cx),
                Activity::Gates => self.gates_view(width, cx),
            };
            row.child(panel).child(divider(active, cx))
        };
        row.child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .bg(gpui::rgb(t.ground))
                .child(self.tab_bar(cx))
                .child(self.grid_area(cx)),
        )
    }

    /// The fill the main area paints: the ground, so no window or desktop
    /// shows through the tab bar's strip, an empty main area, the pane
    /// gutter or the first-run dialog's backdrop.
    #[must_use]
    pub fn main_area_fill(&self, cx: &App) -> u32 {
        theme(cx).ground
    }

    /// The rows of `containers` and of the listed sessions that draw
    /// dimmed.
    fn dimmed_rows(&self, containers: &[Container]) -> DimmedRows<'_> {
        DimmedRows {
            containers: containers
                .iter()
                .filter(|container| self.host_dimmed(&container.host))
                .map(|container| container.key.clone())
                .collect(),
            sessions: self
                .sidebar
                .all_sessions()
                .filter(|session| self.session_dimmed(&session.id))
                .map(|session| session.id.as_str())
                .collect(),
            hosts: self
                .sidebar
                .hosts()
                .filter(|host| self.host_dimmed(host))
                .cloned()
                .collect(),
        }
    }

    /// The repos view's host groups, none in the tabs view or while This PC
    /// is the only host configured.
    fn shown_host_groups(&self, _chrome: SidebarChrome) -> Vec<HostGroup> {
        if self.sidebar.sidebar_view() == SidebarView::Repos {
            self.sidebar.host_groups()
        } else {
            Vec::new()
        }
    }

    /// Where `host`'s header says its connection stands.
    pub(crate) fn host_header_state(&self, host: &HostKey) -> HostHeaderState {
        match self.conn_of(host).map(Connection::state) {
            Some(State::Open { .. }) => HostHeaderState::Online,
            Some(State::Init | State::Connecting) => HostHeaderState::Connecting,
            Some(State::NotApproved { .. }) => HostHeaderState::NotPaired,
            Some(State::Closed { .. } | State::AuthFailed { .. } | State::Error { .. }) | None => {
                HostHeaderState::Offline
            }
        }
    }

    /// Folds or unfolds `host`'s header and saves it.
    fn toggle_host(&mut self, host: &HostKey, cx: &mut Context<Self>) {
        self.sidebar.toggle_host(host);
        self.preselected_target = None;
        self.prune_container_row_focus();
        self.save_ui();
        cx.notify();
    }

    /// The sessions panel `width` wide in `chrome`: the desktop.s with its
    /// header and spawn toolbar.
    pub(crate) fn sidebar_panel(
        &mut self,
        width: f32,
        chrome: SidebarChrome,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = theme(cx);
        let layout = PanelLayout { width, chrome };
        let containers = self.sidebar_containers();
        let fold_all = fold_all_target(&session_fold_states(&containers));
        let groups = self.shown_host_groups(chrome);
        // The chip is the only way to arm, so an arm cannot outlive it.
        if !detached_stop_all_shown(&containers) {
            self.detached_stop_all.disarm();
        }
        let body = div()
            .id("sidebar-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .px(px(BODY_INSET_X))
            .py(px(BODY_INSET_Y))
            .overflow_y_scroll()
            .track_scroll(&self.sidebar_scroll);
        // With no repo or workspace, the note leads and the folder and shell
        // sessions still list under it; "No sessions" is for a registry
        // with nothing to list.
        let no_repos = self.no_repos_yet();
        // The Active filter's line stands where the repo rows would, above the
        // shell, folder and Detached rows it keeps.
        // A folded host's rows still count: the line is about the filter.
        let filter_empty = if groups.is_empty() {
            self.sidebar.active_filter_empty(&containers)
        } else {
            let listed: Vec<Container> = groups
                .iter()
                .flat_map(|group| group.containers.iter().cloned())
                .collect();
            self.sidebar.active_filter_empty(&listed)
        };
        if self.sidebar_reveal.is_some() {
            let notes = BodyNotes {
                no_repos,
                filter_empty,
            };
            let host_note = |host: &HostKey| self.shows_host_no_repos_note(host);
            let children = body_children(notes, &containers, &groups, &host_note);
            self.schedule_sidebar_reveal(&children, window, cx);
        }
        // While host groups show, This PC's note sits under its header
        // instead ([`Self::sidebar_rows`]).
        let body = body
            .when(no_repos && groups.is_empty(), |body| {
                body.child(no_repos_note(
                    AddRepoGate::for_caps(self.capabilities_of(&HostKey::Local)),
                    self.conn().target(),
                    cx,
                ))
            })
            .when(filter_empty, |body| {
                body.child(body_note(Some("sidebar-filter-empty"), NO_ACTIVE_REPOS, &t))
            });
        let body = if containers.is_empty() && groups.is_empty() {
            body.when(!no_repos && !filter_empty, |body| {
                body.child(body_note(None, "No sessions", &t))
            })
        } else {
            body.children(self.sidebar_rows(&containers, &groups, layout, window, cx))
        };
        let shell_in_toolbar = groups.is_empty();
        self.sidebar_frame(layout, body, shell_in_toolbar, fold_all, window, cx)
    }

    /// The panel `layout.width` wide around `body`: its fill and, in the
    /// desktop chrome, the header and the toolbar above the body.
    fn sidebar_frame(
        &self,
        layout: PanelLayout,
        body: Stateful<Div>,
        shell_in_toolbar: bool,
        fold_all: Option<bool>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = theme(cx);
        div()
            .flex()
            .flex_col()
            .w(px(layout.width))
            .flex_none()
            .h_full()
            .driver_id(|| "sidebar-panel".to_owned())
            .track_focus(&self.sidebar_focus)
            .bg(gpui::rgb(t.panel_bg))
            .text_size(ui_px(cx, UI_TEXT_SIZE))
            .text_color(gpui::rgb(t.text))
            .child(header(
                self.sidebar.sidebar_view(),
                self.sidebar.repo_filter(),
                fold_all,
                cx,
            ))
            .child(self.toolbar(shell_in_toolbar, window, cx))
            .child(body)
    }

    /// How `host`'s header draws now, the body's `first` or not.
    fn host_header_look(
        &self,
        host: &HostKey,
        first: bool,
        chrome: SidebarChrome,
    ) -> HostHeaderLook {
        HostHeaderLook {
            state: self.host_header_state(host),
            first,
            chrome,
            offers_tips: self.header_tips_free(),
        }
    }

    /// Whether the host header may offer its tooltips: no dialog, no menu (the
    /// main window's menus, the More menu and the host menu) is open.
    fn header_tips_free(&self) -> bool {
        !(self.overlay_open()
            || self.menu_open()
            || self.footer_menu_open()
            || self.sidebar_more_open()
            || self.host_menu_open())
    }

    /// The body's rows: each of `containers` with its leaves, or, while
    /// host groups show, each host's header followed (unless folded) by its
    /// containers' rows.
    fn sidebar_rows(
        &self,
        containers: &[Container],
        groups: &[HostGroup],
        layout: PanelLayout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let PanelLayout { width, chrome } = layout;
        let attached = self.focused_session();
        // The ring and the row keys follow the keyboard: a row the sidebar
        // no longer holds (a menu or a pane took over) draws none.
        let focused_row = self
            .sidebar_focus
            .is_focused(window)
            .then_some(self.row_focus.as_deref())
            .flatten();
        let rows = LeafRows {
            attached: attached.as_deref(),
            accents: self.sidebar.session_accents(),
            container_accents: containers
                .iter()
                .filter_map(|container| {
                    let accent = self.sidebar.container_accent(container)?;
                    Some((container.key.clone(), accent))
                })
                .collect(),
            pills: self.tabs.is_loaded().then(|| self.leaf_pills()),
            view: self.sidebar.sidebar_view(),
            headless: self
                .sidebar
                .all_sessions()
                .filter(|s| !can_attach(s))
                .map(|s| s.id.as_str())
                .collect(),
            density: self.sidebar.leaf_density(),
            subagent_rows: self.sidebar.subagent_rows(),
            under_repos: self.sidebar.sessions_under_repos(),
            focused_row,
            hovered_row: crate::sidebar::shown_hovered_row(
                self.hovered_container.as_deref(),
                self.window_hover_override
                    .unwrap_or_else(|| window.is_window_hovered()),
            ),
            detached_stop_all: self.detached_stop_all.armed(),
            host_chips: containers
                .iter()
                .filter(|container| {
                    matches!(container.kind, ContainerKind::Tab | ContainerKind::Unbound)
                })
                .flat_map(|container| &container.leaves)
                .filter_map(|leaf| {
                    let label = self.host_chip_label(&leaf.host)?;
                    Some((leaf.host.clone(), label))
                })
                .collect(),
            dimmed: self.dimmed_rows(containers),
            highlighted: &self.launched_highlight,
            dragged: self.dragged_sidebar_row(cx),
            drop_mark: self.sidebar_drop_mark(cx),
            subline_room: width
                - 2.0 * BODY_INSET_X
                - LEAF_INSET
                - LEAF_PAD_LEFT
                - ROW_PADDING
                - SUBLINE_INDENT,
            chrome,
            title_chips: self.title_chips(),
        };
        let row_of = |container: &Container, cx: &mut Context<Self>| {
            let add_workspace = container
                .path
                .as_deref()
                .and_then(|path| self.cwd_workspace_suggestion_on(&container.host, path))
                .map(|suggestion| suggestion.suggested_name.clone());
            container_rows(container, add_workspace.as_deref(), &rows, window, cx)
        };
        let host_note = |host: &HostKey| self.shows_host_no_repos_note(host);
        body_rows(self.no_repos_yet(), containers, groups, &host_note)
            .into_iter()
            .filter_map(|child| match child {
                BodyChild::Container(container) => Some(row_of(container, cx)),
                BodyChild::HostHeader(index) => groups.get(index).map(|group| {
                    let look = self.host_header_look(&group.host, index == 0, chrome);
                    host_header(group, look, cx)
                }),
                BodyChild::LocalNoRepos => Some(
                    no_repos_note(
                        AddRepoGate::for_caps(self.capabilities_of(&HostKey::Local)),
                        self.conn().target(),
                        cx,
                    )
                    .into_any_element(),
                ),
                BodyChild::HostNoRepos(host) => self.host_no_repos_note(host, cx),
                BodyChild::Note => None,
            })
            .collect()
    }

    /// Scrolls the container row a jump revealed into view once this frame
    /// has laid it out: when the row is not already whole in view, the top
    /// of its group (where the row sits) goes to the body's top.
    /// `children` are the body's children ([`body_children`]).
    fn schedule_sidebar_reveal(
        &mut self,
        children: &[BodyChild<'_>],
        window: &Window,
        cx: &Context<Self>,
    ) {
        let Some(key) = self.sidebar_reveal.take() else {
            return;
        };
        let Some((index, container)) = row_child_index(children, &key) else {
            return;
        };
        let row = row_height(crate::fonts::ui_text_size(cx), container.summary.is_some());
        let handle = self.sidebar_scroll.clone();
        window.on_next_frame(move |window, _| {
            let Some(item) = handle.bounds_for_item(index) else {
                return;
            };
            let view = handle.bounds();
            let top = item.top() + handle.offset().y;
            if top < view.top() || top + row > view.bottom() {
                handle.scroll_to_top_of_item(index);
                window.refresh();
            }
        });
    }

    /// The spawns under the header, in one row: Session, Shell (unless host
    /// headers carry it, `with_shell` false) and the ⋯ menu.
    fn toolbar(&self, with_shell: bool, window: &Window, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .pt(px(10.0))
            .px(px(10.0))
            .pb(px(8.0))
            .child(add_session(self.has_repos(), cx))
            .when(with_shell, |row| {
                row.child(add_shell(self.quick_shell_tip(), cx))
            })
            .child(self.more_button(window, cx))
    }

    /// The ⋯ button, with its menu under it while open.
    fn more_button(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = theme(cx);
        // The tip names the rows the menu actually shows: Resume all is
        // suppressed below two abandoned sessions.
        let tip = if crate::sidebar::resume_all_label(self.sidebar.abandoned_count()).is_some() {
            MORE_TIP
        } else {
            MORE_TIP_WITHOUT_RESUME
        };
        let button = div()
            .id(MORE_BUTTON)
            .driver_id(|| MORE_BUTTON.to_owned())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(MORE_BUTTON_SIZE))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(move |style| style.bg(gpui::rgb(t.hover)))
            .tooltip(tooltip(tip))
            .child(icon(SIDEBAR_MORE_ICON, 15.0, t.text_2))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.open_more_menu(window, cx);
            }));
        let menu = self.sidebar_more_open().then(|| {
            let shell = menu_item(MORE_SHELL_ROW, "Shell…", false, &theme(cx)).on_click(
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.close_more_menu(window, cx);
                    this.open_shell_dialog(window, cx);
                }),
            );
            let fetch_file = self.more_fetch_file_row(cx);
            let add_repo = self.more_add_repo_row(cx);
            let add_workspace = self.more_add_workspace_row(cx);
            let resume =
                crate::sidebar::resume_all_label(self.sidebar.abandoned_count()).map(|label| {
                    menu_item(MORE_RESUME_ALL_ROW, label, false, &theme(cx)).on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            this.close_more_menu(window, cx);
                            this.send_to(&HostKey::Local, ClientMessage::ResumeAllAbandoned);
                        },
                    ))
                });
            let frame = menu_frame(
                crate::fonts::ui_text_size(cx),
                "sidebar-more-menu",
                &self.menu_focus,
                window.viewport_size().height * MENU_MAX_SHARE,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.close_more_menu(window, cx);
                    cx.stop_propagation();
                }),
                &theme(cx),
            )
            .child(shell)
            .children(fetch_file)
            .child(menu_separator(&theme(cx)))
            .child(add_repo)
            .child(add_workspace);
            let frame = if let Some(row) = resume {
                frame
                    .child(
                        menu_separator(&theme(cx))
                            .driver_id(|| MORE_RESUME_ALL_SEPARATOR.to_owned()),
                    )
                    .child(row)
            } else {
                frame
            };
            let panel = anchored()
                .anchor(gpui::Anchor::TopRight)
                .offset(point(px(MORE_BUTTON_SIZE), px(MORE_BUTTON_SIZE + 2.0)))
                .snap_to_window()
                .child(frame);
            deferred(panel).with_priority(1)
        });
        div().relative().flex_none().child(button).children(menu)
    }

    /// The ⋯ menu's Add workspace row: muted, with why, while the focused
    /// session's host (This PC with none focused), which the creator it
    /// opens acts on, is offline or holds fewer than two repos.
    fn more_add_workspace_row(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = theme(cx);
        let host = self.focused_host();
        if self.is_remote_offline(&host) {
            return div()
                .id(MORE_ADD_WORKSPACE_ROW)
                .driver_id(|| MORE_ADD_WORKSPACE_ROW.to_owned())
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(4.0))
                .text_color(gpui::rgb(t.muted))
                .child("Add workspace…")
                .tooltip(tooltip(format!("{} is offline", self.host_name(&host))));
        }
        if self.sidebar.repos_of(&host).len() < 2 {
            div()
                .id(MORE_ADD_WORKSPACE_ROW)
                .driver_id(|| MORE_ADD_WORKSPACE_ROW.to_owned())
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(4.0))
                .text_color(gpui::rgb(t.muted))
                .child("Add workspace…")
                .child(
                    div()
                        .driver_id(|| "sidebar-more-add-workspace-hint".to_owned())
                        .text_size(ui_px(cx, 11.0))
                        .child(NEEDS_TWO_REPOS),
                )
        } else {
            menu_item(MORE_ADD_WORKSPACE_ROW, "Add workspace…", false, &t).on_click(cx.listener(
                |this, _: &ClickEvent, window, cx| {
                    this.close_more_menu(window, cx);
                    let host = this.focused_host();
                    this.open_workspace_creator(host, window, cx);
                },
            ))
        }
    }

    /// Whether the toolbar's ⋯ menu is open.
    #[must_use]
    pub fn sidebar_more_open(&self) -> bool {
        self.more_menu == MoreMenu::Open
    }

    /// Opens the ⋯ menu, taking the keyboard so Esc reaches it; any other
    /// menu gives way.
    pub fn open_more_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_session_menu(window, cx);
        self.close_shell_menu(window, cx);
        self.close_tab_menu(window, cx);
        self.close_container_menu(window, cx);
        self.close_sc_picker(window, cx);
        self.close_sc_file_menu(window, cx);
        self.close_pane_overflow_menu(window, cx);
        self.close_viewer_menu(window, cx);
        self.more_menu = MoreMenu::Open;
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    /// Closes the ⋯ menu and hands the keyboard back to the active pane.
    pub(crate) fn close_more_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.more_menu, MoreMenu::Closed) == MoreMenu::Open {
            self.focus_active_pane(window, cx);
            cx.notify();
        }
    }

    /// The muted line an online remote host's group shows once its registry
    /// has arrived and holds no repo or workspace; This PC's empty registry
    /// has the note with the Add repo button instead.
    fn shows_host_no_repos_note(&self, host: &HostKey) -> bool {
        *host != HostKey::Local
            && !self.is_remote_offline(host)
            && self.sidebar.repos_loaded_of(host)
            && self.sidebar.repos_of(host).is_empty()
            && self.sidebar.workspaces_of(host).is_empty()
            && self.conn_of(host).is_some()
    }

    /// [`Self::shows_host_no_repos_note`]'s note.
    fn host_no_repos_note(&self, host: &HostKey, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.shows_host_no_repos_note(host) {
            return None;
        }
        let target = self.conn_of(host)?.target();
        let key = host.wire().unwrap_or("local");
        let tag = format!("sidebar-host-no-repos-{key}");
        let text = sidebar_no_repos_note(target);
        let shown = format!("{tag}={text}");
        let t = theme(cx);
        Some(
            div()
                .driver_id(move || tag)
                .px(px(ROW_PADDING))
                .py(px(6.0))
                .text_color(gpui::rgb(t.muted))
                .child(div().driver_id(move || shown).child(text))
                .into_any_element(),
        )
    }

    /// Whether the daemon's registry is in and holds no repo or workspace,
    /// which the sessions panel notes over an Add repo button.
    #[must_use]
    pub fn no_repos_yet(&self) -> bool {
        self.sidebar.repos_loaded()
            && self.sidebar.repos().is_empty()
            && self.sidebar.workspaces().is_empty()
    }

    /// The ⋯ menu's Fetch file… row: only on a remote host, whose files are
    /// not on this PC, and with a pane focused, whose session's repos the
    /// dialog fetches from.
    fn more_fetch_file_row(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if self.focused_capabilities().opens_local_files() || self.focused_session().is_none() {
            return None;
        }
        Some(
            menu_item(MORE_FETCH_ROW, "Fetch file…", false, &theme(cx)).on_click(cx.listener(
                |this, _: &ClickEvent, window, cx| {
                    this.close_more_menu(window, cx);
                    this.open_fetch_dialog(window, cx);
                },
            )),
        )
    }

    /// The ⋯ menu's Add repo… row, drawn as [`Self::add_repo_gate`] says.
    fn more_add_repo_row(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let gate = self.add_repo_gate();
        if !gate.enabled {
            return disabled_row(MORE_ADD_REPO_ROW, "Add repo…", gate.tip, &theme(cx));
        }
        menu_item(MORE_ADD_REPO_ROW, "Add repo…", false, &theme(cx)).on_click(cx.listener(
            |this, _: &ClickEvent, window, cx| {
                this.close_more_menu(window, cx);
                this.add_repo(window, cx);
            },
        ))
    }

    /// How every Add repo control but a host header's is drawn: for the
    /// focused session's host, else This PC.
    pub(crate) fn add_repo_gate(&self) -> AddRepoGate {
        AddRepoGate::for_caps(self.capabilities_of(&self.focused_host()))
    }

    /// Add repo outside a host header: on the focused session's host, else
    /// on This PC.
    pub(crate) fn add_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.focused_host();
        self.add_repo_on(host, window, cx);
    }

    /// Add repo on `host`: the picker opens at the folder the last added
    /// repo sits in, and the folder picked is registered with the daemon.
    /// On a remote host, whose folders this PC's picker cannot show, the
    /// prompt for a typed host path opens instead. A cancel sends nothing;
    /// a refusal comes back as the daemon's error toast.
    pub(crate) fn add_repo_on(
        &mut self,
        host: HostKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.capabilities_of(&host).opens_local_files() {
            self.open_host_path_prompt(host, window, cx);
            return;
        }
        let start = self.sidebar.last_repo_dir().map(PathBuf::from);
        self.pick_local(Pick::Folder, start, cx, |this, picked, _| {
            this.finish_add_repo(picked);
        });
    }

    /// The picker's answer: the folder beside it is remembered and the
    /// folder registered.
    pub(crate) fn finish_add_repo(&mut self, picked: Option<PathBuf>) {
        let Some(add) = RepoAdd::from_pick(picked) else {
            return;
        };
        if let Some(last_dir) = &add.last_dir
            && self.sidebar.set_last_repo_dir(last_dir)
        {
            self.save_ui();
        }
        tracing::info!("adding repo {} as {}", add.path, add.name);
        self.send_to(&HostKey::Local, add.message());
    }

    /// Add repo for a DIR or SH container's folder on `host`, the
    /// container's own: the folder is registered there straight away, with
    /// no picker and no change to the next pick's folder.
    pub(crate) fn add_repo_at(&mut self, host: &HostKey, path: String) {
        tracing::info!(?host, "adding repo {path}");
        self.send_to(host, ClientMessage::AddRepo { path, name: None });
    }

    /// Add workspace for a DIR or SH container's folder on `host`, the
    /// container's own: accepts the `.code-workspace` that host's scan
    /// found, without watching it.
    pub(crate) fn add_workspace_from_scan(&mut self, host: &HostKey, path: &str) {
        let Some(suggestion) = self.cwd_workspace_suggestion_on(host, path).cloned() else {
            return;
        };
        self.send_to(
            host,
            ClientMessage::AcceptVscodeWorkspaceSuggestion {
                suggestion,
                watch: false,
            },
        );
    }

    /// Whether a host header's menu is open.
    #[must_use]
    pub fn host_menu_open(&self) -> bool {
        self.host_menu.is_some()
    }

    /// Opens `host`'s header menu, named `name`, at `at`: Unbind and
    /// Rebind… of its sessions. Any other menu gives way.
    pub(crate) fn open_host_menu(
        &mut self,
        host: &HostKey,
        name: String,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_more_menu(window, cx);
        self.close_session_menu(window, cx);
        self.close_shell_menu(window, cx);
        self.close_tab_menu(window, cx);
        self.close_container_menu(window, cx);
        self.host_menu = Some(HostMenu {
            host: host.clone(),
            name,
            online: self.rebind_host_online(host),
            at,
            max_height: window.viewport_size().height * MENU_MAX_SHARE,
        });
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    /// Closes the host header menu, handing the keyboard back to the pane.
    pub(crate) fn close_host_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.host_menu.take().is_some() {
            self.focus_active_pane(window, cx);
            cx.notify();
        }
    }

    /// The open host header menu over a layer that keeps a click outside it
    /// from reaching what lies beneath.
    pub(crate) fn host_menu_layer(&self, cx: &mut Context<Self>) -> Option<[AnyElement; 2]> {
        let menu = self.host_menu.as_ref()?;
        let t = theme(cx);
        let backdrop = div().absolute().top_0().left_0().size_full().occlude();
        let row = |selector: &'static str, label: String, rebind: bool, cx: &mut Context<Self>| {
            if !menu.online {
                return disabled_row(selector, label, format!("{} is offline", menu.name), &t)
                    .into_any_element();
            }
            let host = menu.host.clone();
            menu_item(selector, label, false, &t)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.close_host_menu(window, cx);
                        if rebind {
                            this.open_host_rebind(&host, window, cx);
                        } else {
                            this.unbind_host(&host);
                        }
                    }),
                )
                .into_any_element()
        };
        let unbind = row(
            "host-menu-unbind",
            format!("Unbind {}'s sessions", menu.name),
            false,
            cx,
        );
        let rebind = row(
            "host-menu-rebind",
            format!("Rebind {}'s sessions…", menu.name),
            true,
            cx,
        );
        let panel = menu_frame(
            crate::fonts::ui_text_size(cx),
            "host-menu",
            &self.menu_focus,
            menu.max_height,
            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                this.close_host_menu(window, cx);
                cx.stop_propagation();
            }),
            &t,
        )
        .child(unbind)
        .child(rebind);
        let panel = anchored().position(menu.at).snap_to_window().child(panel);
        Some([
            backdrop.into_any_element(),
            deferred(panel).with_priority(1).into_any_element(),
        ])
    }

    /// The layers of the sidebar's own menus: the ⋯ menu's and a host
    /// header's.
    pub(crate) fn sidebar_toolbar_menu_layers(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut layers: Vec<AnyElement> = self.more_menu_layer().into_iter().collect();
        layers.extend(self.host_menu_layer(cx).into_iter().flatten());
        layers
    }

    /// The layer under the open ⋯ menu that keeps a click outside it from
    /// reaching what lies beneath.
    pub(crate) fn more_menu_layer(&self) -> Option<AnyElement> {
        self.sidebar_more_open().then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .into_any_element()
        })
    }
}

/// What an Add repo control says on a remote host, where it opens the
/// prompt for a typed host path.
pub(crate) const ADD_HOST_REPO_TIP: &str =
    "Type the path of a folder on the host to register as a repo";

/// Whether an Add repo control takes a press, and its tooltip. Add repo
/// opens this PC's folder picker where `caps` opens local files, and the
/// prompt for a typed host path elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AddRepoGate {
    pub(crate) enabled: bool,
    pub(crate) tip: &'static str,
}

impl AddRepoGate {
    pub(crate) fn for_caps(caps: Capabilities) -> Self {
        let tip = if caps.opens_local_files() {
            ADD_REPO_TIP
        } else {
            ADD_HOST_REPO_TIP
        };
        Self { enabled: true, tip }
    }
}

/// The open right-click menu of a host header: its host, the name its header
/// draws, whether the host was online when it opened, where it opened, and
/// the most height its frame may take.
pub(crate) struct HostMenu {
    host: HostKey,
    name: String,
    online: bool,
    at: Point<Pixels>,
    max_height: Pixels,
}

/// Whether the toolbar's ⋯ menu is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MoreMenu {
    Closed,
    Open,
}

/// The ⋯ button's selector.
const MORE_BUTTON: &str = "sidebar-more";
/// The ⋯ menu's row that opens the shell folder dialog.
const MORE_SHELL_ROW: &str = "sidebar-more-shell-dialog";
/// The ⋯ menu's row that opens the Fetch file… dialog, on a remote host
/// with a pane focused.
const MORE_FETCH_ROW: &str = "sidebar-more-fetch-file";
/// The ⋯ menu's row that picks a folder to register as a repo.
const MORE_ADD_REPO_ROW: &str = "sidebar-more-add-repo";
/// The ⋯ menu's row that opens the workspace creator.
const MORE_ADD_WORKSPACE_ROW: &str = "sidebar-more-add-workspace";
/// The note the workspace row carries while fewer than two repos exist.
const NEEDS_TWO_REPOS: &str = "needs 2 repos";
/// The ⋯ menu's row that resumes every abandoned session.
const MORE_RESUME_ALL_ROW: &str = "more-resume-all";
/// The line above that row.
const MORE_RESUME_ALL_SEPARATOR: &str = "more-resume-all-separator";
/// The ⋯ button's hover text while Resume all is shown.
const MORE_TIP: &str = "More: Shell…, Add repo…, Add workspace…, Resume all";
/// The ⋯ button's hover text while fewer than two abandoned sessions leave
/// Resume all off the menu.
const MORE_TIP_WITHOUT_RESUME: &str = "More: Shell…, Add repo…, Add workspace…";

/// The note an empty registry shows, with the Add repo button under it,
/// drawn as `gate` says, in the wording `target` calls for.
fn no_repos_note(gate: AddRepoGate, target: &Target, cx: &mut Context<RootView>) -> Div {
    let t = theme(cx);
    let add = BorderedButton {
        selector: "sidebar-add-repo".to_owned(),
        label: "Add repo",
        tip: gate.tip,
        enabled: gate.enabled,
    };
    div()
        .driver_id(|| "sidebar-no-repos".to_owned())
        .flex()
        .flex_col()
        .items_start()
        .gap(px(6.0))
        .px(px(ROW_PADDING))
        .py(px(6.0))
        .child(
            tagged_text("sidebar-no-repos-note", sidebar_no_repos_note(target))
                .text_color(gpui::rgb(t.muted)),
        )
        .child(bordered_button(add, cx, |this, window, cx| {
            this.add_repo_on(HostKey::Local, window, cx);
        }))
}
/// The ⋯ button's side, in px.
const MORE_BUTTON_SIZE: f32 = 30.0;

/// A `size` px square icon from `path`, drawn in `color`.
fn icon(path: &'static str, size: f32, color: u32) -> Svg {
    svg()
        .path(path)
        .flex_none()
        .size(px(size))
        .text_color(gpui::rgb(color))
}

/// Session, which opens the spawn dialog, with its `Ctrl N` hint; disabled
/// with no repo, when the hint still shows.
fn add_session(has_repos: bool, cx: &mut Context<RootView>) -> Stateful<Div> {
    let t = theme(cx);
    let tip = if has_repos { SPAWN_TIP } else { NO_REPOS_TIP };
    let hint = div()
        .driver_id(|| "sidebar-session-hint".to_owned())
        .flex_none()
        .ml(px(2.0))
        .font_family(DEFAULT_FAMILY)
        .font_weight(crate::fonts::mono_weight())
        .text_size(ui_px(cx, 10.0))
        .opacity(0.7)
        .child("Ctrl N");
    primary_button(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        "sidebar-add-session",
        ButtonSize::Toolbar,
        has_repos,
        Layer::Base,
        &theme(cx),
    )
    .flex_1()
    .min_w(px(0.0))
    .overflow_hidden()
    .gap(px(6.0))
    .child(icon(SIDEBAR_PLUS_ICON, 14.0, t.on_accent))
    .child("Session")
    .child(hint)
    .tooltip(tooltip(tip))
    .when(has_repos, |button| {
        button.on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
            this.open_spawn_dialog(SpawnEntry::Toolbar, window, cx);
        }))
    })
}

/// Shell, the quick shell, its `tip` saying where it opens; enabled even
/// with no repo.
fn add_shell(tip: String, cx: &mut Context<RootView>) -> Stateful<Div> {
    let t = theme(cx);
    outlined_button(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        "sidebar-add-shell",
        ButtonSize::Toolbar,
        true,
        Layer::Base,
        &theme(cx),
    )
    .flex_none()
    .gap(px(6.0))
    .child(icon(SIDEBAR_SHELL_ICON, 14.0, t.text))
    .child("Shell")
    .tooltip(tooltip(tip))
    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.quick_shell(cx)))
}

/// Where a host's header says its connection stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostHeaderState {
    Online,
    Connecting,
    Offline,
    /// The host has not approved this device.
    NotPaired,
    /// A host that held sessions, dialling again; only the phone says it.
    Reconnecting,
}

impl HostHeaderState {
    /// The text after the host's name; none while online.
    pub(crate) fn label(self) -> Option<&'static str> {
        match self {
            Self::Online => None,
            Self::Connecting => Some("Connecting…"),
            Self::Offline => Some("Offline"),
            Self::NotPaired => Some("Not paired"),
            Self::Reconnecting => Some("Reconnecting…"),
        }
    }

    /// The state dot's colour, as the Connections picker colours its rows.
    pub(crate) fn dot(self, t: &UiTheme) -> u32 {
        match self {
            Self::Online => t.status_ok,
            Self::Connecting | Self::Reconnecting | Self::Offline => t.status_idle,
            Self::NotPaired => t.asking,
        }
    }
}

/// A host header's height: one line above its rows.
const HOST_HEADER_HEIGHT: f32 = 26.0;
/// A host header's state dot, across.
const HOST_DOT_SIZE: f32 = 6.0;
/// How hard a host header's name shrinks: far harder than its state text,
/// which truncates only once the name has given way altogether.
const HOST_NAME_SHRINK: f32 = 1000.0;

/// How a host header draws.
#[derive(Clone, Copy)]
struct HostHeaderLook {
    state: HostHeaderState,
    /// Whether it is the body's first header, which has no rule above it.
    first: bool,
    chrome: SidebarChrome,
    /// Whether its buttons offer tooltips: not while a dialog or a menu is
    /// open, since a tooltip paints above its backdrop or the menu.
    offers_tips: bool,
}

/// `group`'s header: its fold (chevron, state dot, name and, unless online,
/// its state), then `+ Repo` and `+ Shell`, or `Pair` on a host that has not approved
/// this device. Every header but the first has a rule above it. It is not
/// a keyboard stop and takes no drop; a right-click opens its host's menu.
fn host_header(group: &HostGroup, look: HostHeaderLook, cx: &mut Context<RootView>) -> AnyElement {
    let desktop = look.chrome == SidebarChrome::Desktop;
    let t = theme(cx);
    let key = group.host.wire().unwrap_or("local");
    let fold_host = group.host.clone();
    let chevron = if group.collapsed {
        SIDEBAR_CHEVRON_RIGHT_ICON
    } else {
        SIDEBAR_CHEVRON_DOWN_ICON
    };
    let name_id = format!("host-name-{key}");
    let fold = div()
        .id(SharedString::from(format!("host-fold-{key}")))
        .driver_id({
            let selector = format!("host-fold-{key}");
            move || selector
        })
        .flex()
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .h_full()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .child(icon(chevron, 13.0, t.subtle))
        .child(
            div()
                .flex_none()
                .size(px(HOST_DOT_SIZE))
                .rounded_full()
                .bg(gpui::rgb(look.state.dot(&t))),
        )
        .child({
            let mut name = ellipsized_box()
                .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                .text_color(gpui::rgb(t.text))
                .children(ellipsized(
                    &name_id,
                    SharedString::from(group.label.clone()),
                    StyledText::new(group.label.clone()),
                ));
            name.style().flex_shrink = Some(HOST_NAME_SHRINK);
            let selector = name_id.clone();
            name.driver_id(move || selector)
        })
        .when_some(look.state.label(), |fold, text| {
            let selector = format!("host-status-{key}");
            fold.child(
                ellipsized_box()
                    .driver_id(move || selector)
                    .text_color(gpui::rgb(t.subtle))
                    .children(ellipsized(
                        &format!("host-status-{key}"),
                        SharedString::from(text),
                        StyledText::new(text),
                    )),
            )
        })
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.toggle_host(&fold_host, cx);
        }));
    let action = host_header_action(group, key, look, cx);
    let (menu_host, menu_name) = (group.host.clone(), group.label.clone());
    div()
        .driver_id({
            let selector = format!("host-header-{key}");
            move || selector
        })
        .when(desktop, |row| {
            row.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.open_host_menu(&menu_host, menu_name.clone(), event.position, window, cx);
                    cx.stop_propagation();
                }),
            )
        })
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.0))
        .h(ui_px(cx, HOST_HEADER_HEIGHT))
        .pl(px(4.0))
        .pr(px(4.0))
        .when(!look.first, |row| {
            row.border_t_1().border_color(gpui::rgb(t.line))
        })
        .child(fold)
        .child(action)
        .into_any_element()
}

/// What sits right of `group`'s fold (`key` its wire key): `Pair` on a host
/// that has not approved this device, else `+ Repo` and `+ Shell`.
fn host_header_action(
    group: &HostGroup,
    key: &str,
    look: HostHeaderLook,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let target = HostButton {
        key,
        host: &group.host,
        name: &group.label,
        online: look.state == HostHeaderState::Online,
        offers_tip: look.offers_tips,
    };
    if look.state == HostHeaderState::NotPaired {
        return host_pair(target, cx);
    }
    div()
        .flex()
        .flex_none()
        .items_center()
        .child(host_add_repo(target, cx))
        .child(host_shell(target, cx))
        .into_any_element()
}

/// What a host header's button acts on and shows.
#[derive(Clone, Copy)]
struct HostButton<'a> {
    /// The host's wire key, which ends the button's selector.
    key: &'a str,
    host: &'a HostKey,
    name: &'a str,
    online: bool,
    /// Whether it draws its tooltip ([`HostHeaderLook::offers_tips`]).
    offers_tip: bool,
}

/// A host header's small text button, `selector`, reading `label` after
/// `glyph` when there is one.
fn host_header_button(
    offset: i8,
    selector: String,
    glyph: Option<&'static str>,
    label: &'static str,
    t: &UiTheme,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(selector.clone()))
        .driver_id(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .h(ui_px_at(offset, 20.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .text_color(gpui::rgb(t.text_2))
        .when_some(glyph, |button, glyph| {
            button.child(icon(glyph, 12.0, t.text_2))
        })
        .child(label)
}

/// `+ Shell` on `host`'s header: a plain shell on that host; disabled, with
/// "{name} is offline" as its tip, unless the host is `online`.
fn host_shell(target: HostButton<'_>, cx: &mut Context<RootView>) -> AnyElement {
    let HostButton {
        key,
        host,
        name,
        online,
        offers_tip,
    } = target;
    let t = theme(cx);
    let button = host_header_button(
        crate::fonts::ui_text_size(cx),
        format!("host-shell-{key}"),
        Some(SIDEBAR_PLUS_ICON),
        "Shell",
        &t,
    );
    if !online {
        return button
            .opacity(DISABLED_HEADER_BUTTON_OPACITY)
            .when(offers_tip, |button| {
                button.tooltip(tooltip(format!("{name} is offline")))
            })
            .into_any_element();
    }
    let host = host.clone();
    button
        .cursor_pointer()
        .hover(move |style| style.bg(gpui::rgb(t.hover_bg)))
        .when(offers_tip, |button| {
            button.tooltip(tooltip(format!("Open a shell on {name}")))
        })
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.quick_shell_on(&host, cx);
        }))
        .into_any_element()
}

/// `+ Repo` on `host`'s header: Add repo on that host; disabled, with
/// "{name} is offline" as its tip, unless the host is `online`.
fn host_add_repo(target: HostButton<'_>, cx: &mut Context<RootView>) -> AnyElement {
    let HostButton {
        key,
        host,
        name,
        online,
        offers_tip,
    } = target;
    let t = theme(cx);
    let button = host_header_button(
        crate::fonts::ui_text_size(cx),
        format!("host-add-repo-{key}"),
        Some(SIDEBAR_PLUS_ICON),
        "Repo",
        &t,
    );
    if !online {
        return button
            .opacity(DISABLED_HEADER_BUTTON_OPACITY)
            .when(offers_tip, |button| {
                button.tooltip(tooltip(format!("{name} is offline")))
            })
            .into_any_element();
    }
    let host = host.clone();
    button
        .cursor_pointer()
        .hover(move |style| style.bg(gpui::rgb(t.hover_bg)))
        .when(offers_tip, |button| {
            button.tooltip(tooltip(format!("Add a repo on {name}")))
        })
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.add_repo_on(host.clone(), window, cx);
        }))
        .into_any_element()
}

/// `Pair` on the header of a host that has not approved this device, as
/// its Connections row's `Pair` does.
fn host_pair(target: HostButton<'_>, cx: &mut Context<RootView>) -> AnyElement {
    let HostButton {
        key,
        host,
        name,
        offers_tip,
        ..
    } = target;
    let host = host.clone();
    let t = theme(cx);
    let offset = crate::fonts::ui_text_size(cx);
    host_header_button(offset, format!("host-pair-{key}"), None, "Pair", &t)
        .cursor_pointer()
        .hover(move |style| style.bg(gpui::rgb(t.hover_bg)))
        .when(offers_tip, |button| {
            button.tooltip(tooltip(format!("Pair this PC with {name}")))
        })
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.pair_with_host(&host, window, cx);
        }))
        .into_any_element()
}

/// How opaque a disabled header button draws.
const DISABLED_HEADER_BUTTON_OPACITY: f32 = 0.45;

/// A muted line in the sessions body; `selector` tags it for the specs.
fn body_note(selector: Option<&'static str>, text: &'static str, t: &UiTheme) -> impl IntoElement {
    div()
        .when_some(selector, |line, selector| {
            line.driver_id(move || selector.to_owned())
        })
        .px(px(ROW_PADDING))
        .py(px(6.0))
        .text_color(gpui::rgb(t.muted))
        .child(text)
}

/// One segment of a segmented control: the value it picks, its label, its
/// hover text and the selector a spec finds it by.
type Segment<C> = (C, &'static str, &'static str, &'static str);

/// The All / Active row filter the repos view's header offers.
const FILTER_CHOICES: [Segment<RepoFilter>; 2] = [
    (
        RepoFilter::All,
        "All",
        "Show every repo and workspace",
        "sidebar-filter-all",
    ),
    (
        RepoFilter::Active,
        "Active",
        "Show only the repos and workspaces a live session works in",
        "sidebar-filter-active",
    ),
];

/// The Repos / Tabs grouping toggle the header always offers.
const VIEW_CHOICES: [Segment<SidebarView>; 2] = [
    (
        SidebarView::Repos,
        "Repos",
        "Group by workspace/repo",
        "sidebar-view-repos",
    ),
    (
        SidebarView::Tabs,
        "Tabs",
        "Group by tab",
        "sidebar-view-tabs",
    ),
];

/// The segmented control offering `choices`, the `current` one drawn as
/// chosen, `pad` either side of each label.
fn segmented<C: Copy + PartialEq + 'static>(
    choices: &[Segment<C>],
    current: C,
    pad: f32,
    cx: &mut Context<RootView>,
    pick: fn(&mut RootView, C, &mut Context<RootView>),
) -> Div {
    let t = theme(cx);
    let segments = choices.iter().map(|&(choice, label, tip, selector)| {
        let active = choice == current;
        div()
            .id(selector)
            .driver_id(move || selector.to_owned())
            .flex()
            .items_center()
            .h(ui_px(cx, 22.0))
            .px(px(pad))
            .rounded(px(4.0))
            .text_size(ui_px(cx, 11.5))
            .cursor_pointer()
            .tooltip(tooltip(tip))
            .when(active, |segment| {
                segment
                    .bg(gpui::rgb(t.hover))
                    .font_weight(crate::fonts::ui_weight(cx, FontWeight::MEDIUM))
                    .text_color(gpui::rgb(t.text))
            })
            .when(!active, |segment| {
                segment
                    .text_color(gpui::rgb(t.text_2))
                    .hover(move |style| style.text_color(gpui::rgb(t.text)))
            })
            .child(label)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| pick(this, choice, cx)))
    });
    div()
        .flex()
        .flex_none()
        .p(px(2.0))
        .rounded(px(6.0))
        .bg(gpui::rgb(t.raised))
        .children(segments)
}

/// The fold-all button's hover text while any session's ends are open.
const COLLAPSE_ALL_TIP: &str = "Collapse all subagent and run trees";
/// The fold-all button's hover text while every session's ends are closed.
const EXPAND_ALL_TIP: &str = "Expand all subagent and run trees";

/// The fold-all button: it closes every session's nested rows while any
/// one is open, and opens them all when every one is closed.
fn fold_all_button(collapse: bool, cx: &mut Context<RootView>) -> Stateful<Div> {
    let t = theme(cx);
    let (path, tip) = if collapse {
        (SIDEBAR_COLLAPSE_ALL_ICON, COLLAPSE_ALL_TIP)
    } else {
        (SIDEBAR_EXPAND_ALL_ICON, EXPAND_ALL_TIP)
    };
    div()
        .id("sidebar-fold-all")
        .driver_id(|| "sidebar-fold-all".to_owned())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(ui_px(cx, 22.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .hover(|s| s.bg(gpui::rgb(t.hover_bg)))
        .child(icon(path, 13.0, t.subtle))
        .tooltip(tooltip(tip.to_owned()))
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.fold_all_sessions(cx);
        }))
}

/// The panel's title, the fold-all button's place (the button while a
/// session has rows nested under it, an empty slot of the button's size
/// otherwise), the All / Active row filter the repos view gets and the
/// Repos / Tabs grouping toggle. The slot always takes the button's room,
/// so the header's height and wrapping never change when it appears.
fn header(
    view: SidebarView,
    filter: RepoFilter,
    fold_all: Option<bool>,
    cx: &mut Context<RootView>,
) -> Div {
    let t = theme(cx);
    let filtering = view == SidebarView::Repos;
    let pad = if filtering { 4.0 } else { 9.0 };
    let filter_control = filtering.then(|| {
        segmented(&FILTER_CHOICES, filter, pad, cx, |this, choice, cx| {
            this.set_repo_filter(choice, cx);
        })
    });
    let view_control = segmented(&VIEW_CHOICES, view, pad, cx, |this, choice, cx| {
        this.set_sidebar_view(choice, cx);
    });
    let gap = if filtering { 4.0 } else { 8.0 };
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(px(gap))
        .gap_y(px(6.0))
        .min_h(ui_px(cx, 44.0))
        .pl(px(14.0))
        .pr(px(10.0))
        .border_b_1()
        .border_color(gpui::rgb(t.line))
        .child(
            ellipsized_box()
                .driver_id(|| "sidebar-title".to_owned())
                .flex_basis(px(0.0))
                .flex_grow(1.0)
                // At the default width the whole title fits beside the
                // button's slot and the controls; narrower, the title gives
                // way down to this floor before the controls wrap.
                .min_w(ui_px(cx, 24.0))
                .text_size(ui_px(cx, 13.0))
                .font_weight(crate::fonts::ui_weight(cx, FontWeight::BOLD))
                .text_color(gpui::rgb(t.text))
                .children(ellipsized(
                    "sidebar-title",
                    SharedString::from("Sessions"),
                    StyledText::new("Sessions"),
                )),
        )
        .child(match fold_all {
            Some(collapse) => fold_all_button(collapse, cx).into_any_element(),
            None => div().flex_none().size(ui_px(cx, 22.0)).into_any_element(),
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .max_w_full()
                .gap(px(gap))
                .children(filter_control)
                .child(view_control),
        )
}

/// The drag handle; a press starts a resize the root follows until release.
fn divider(active: bool, cx: &mut Context<RootView>) -> Stateful<Div> {
    let t = theme(cx);
    drag_handle("sidebar-divider", true, active, &t)
        .driver_id(|| "sidebar-divider".to_owned())
        .on_mouse_down(MouseButton::Left, cx.listener(RootView::start_drag))
}

/// One direct child of the sidebar body, in the order the body draws them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyChild<'a> {
    /// The lead no-repos note, the Active filter's note or "No sessions".
    Note,
    /// The header of host group `index`.
    HostHeader(usize),
    /// This PC's no-repos note under its header.
    LocalNoRepos,
    /// A remote host's no-repos note under its header.
    HostNoRepos(&'a HostKey),
    /// A container's group: its row, then its banners and leaves.
    Container(&'a Container),
}

/// The notes that lead the sidebar body.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BodyNotes {
    /// The registry is in and holds no repo or workspace.
    pub no_repos: bool,
    /// The Active filter left no repo or workspace row.
    pub filter_empty: bool,
}

/// The sidebar body's children in drawing order: the lead notes, then
/// [`body_rows`], or "No sessions" when there is no row.
pub(crate) fn body_children<'a>(
    notes: BodyNotes,
    containers: &'a [Container],
    groups: &'a [HostGroup],
    host_note: &dyn Fn(&HostKey) -> bool,
) -> Vec<BodyChild<'a>> {
    let mut children = Vec::new();
    if notes.no_repos && groups.is_empty() {
        children.push(BodyChild::Note);
    }
    if notes.filter_empty {
        children.push(BodyChild::Note);
    }
    if containers.is_empty() && groups.is_empty() {
        if !notes.no_repos && !notes.filter_empty {
            children.push(BodyChild::Note);
        }
        return children;
    }
    children.extend(body_rows(notes.no_repos, containers, groups, host_note));
    children
}

/// The body's rows ([`RootView::sidebar_rows`] draws one element each):
/// each of `containers`, or, while host groups show, each host's header
/// followed (unless folded) by This PC's no-repos note when `no_repos`, a
/// remote host's note when `host_note` says it shows, and its containers.
pub(crate) fn body_rows<'a>(
    no_repos: bool,
    containers: &'a [Container],
    groups: &'a [HostGroup],
    host_note: &dyn Fn(&HostKey) -> bool,
) -> Vec<BodyChild<'a>> {
    if groups.is_empty() {
        return containers.iter().map(BodyChild::Container).collect();
    }
    let mut rows = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        rows.push(BodyChild::HostHeader(index));
        if group.collapsed {
            continue;
        }
        if group.host == HostKey::Local && no_repos {
            rows.push(BodyChild::LocalNoRepos);
        }
        if host_note(&group.host) {
            rows.push(BodyChild::HostNoRepos(&group.host));
        }
        rows.extend(group.containers.iter().map(BodyChild::Container));
    }
    rows
}

/// Where container `key`'s group sits among the body's `children`, and the
/// container; `None` when the body does not draw it.
pub(crate) fn row_child_index<'a>(
    children: &[BodyChild<'a>],
    key: &str,
) -> Option<(usize, &'a Container)> {
    children
        .iter()
        .enumerate()
        .find_map(|(index, child)| match child {
            BodyChild::Container(container) if container.key == key => Some((index, *container)),
            _ => None,
        })
}

/// A container row, then (unless it is collapsed) the folder banner of a DIR
/// or SH container, the Unbound or Detached container's banner, and its
/// leaves; grouped under the container's key, since the tabs view can list a
/// session under more than one tab.
fn container_rows(
    container: &Container,
    add_workspace: Option<&str>,
    ctx: &LeafRows<'_>,
    window: &Window,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let focused = ctx.focused_row == Some(container.key.as_str());
    let hovered = ctx.hovered_row == Some(container.key.as_str());
    let header = SidebarRow::Container(container.key.clone());
    let payload =
        drag::container_payload(container).filter(|_| ctx.chrome == SidebarChrome::Desktop);
    let dragged = payload.is_some() && ctx.dragged == payload;
    let issue = ctx
        .title_chips
        .container_chip(container.kind, &container.host, &container.name);
    let marks = RowMarks { focused, hovered };
    let stripe_height = row_height(crate::fonts::ui_text_size(cx), container.summary.is_some())
        - px(2.0 * HEADER_STRIPE_INSET_Y);
    let row =
        draggable_row(
            container_row(container, issue.as_ref(), marks, ctx.chrome, cx)
                .children(container_stripe(container, ctx, &t, stripe_height)),
            payload,
            &header,
            &container.name,
            cx,
        );
    let dim = ctx.dimmed.containers.contains(&container.key);
    let mut rows = vec![dimmed(row, dim).into_any_element()];
    if !container.collapsed {
        if shows_folder_banner(container, ctx.chrome)
            && let Some(path) = container.path.as_deref()
        {
            let banner = path_banner(container, path, add_workspace, cx);
            rows.push(dimmed(banner, dim).into_any_element());
        }
        if container.kind == ContainerKind::Unbound {
            rows.push(
                dimmed(unbound_banner(crate::fonts::ui_text_size(cx), &t), dim).into_any_element(),
            );
        }
        if container.kind == ContainerKind::Detached {
            let banner = detached_banner(container, ctx.detached_stop_all, ctx.chrome, cx);
            rows.push(dimmed(banner, dim).into_any_element());
        }
        for leaf in shown_leaves(&container.leaves, |leaf| ctx.shows(container.kind, leaf)) {
            rows.push(leaf_drag_row(container, leaf, ctx, window, cx).into_any_element());
        }
    }
    let line = ctx.mark_at(&header).map(|side| {
        let selector = format!("sidebar-drop-mark-{}", container.key);
        drop_line(selector, side, &t)
    });
    div()
        .id(SharedString::from(format!("group-{}", container.key)))
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .when(dragged, |group| group.opacity(DRAGGED_ROW_OPACITY))
        .children(rows)
        .children(line)
        .into_any_element()
}

/// Whether `container` draws the folder banner with its Add repo and Add
/// workspace links: a DIR or SH container with a folder.
fn shows_folder_banner(container: &Container, _chrome: SidebarChrome) -> bool {
    // The account service's login session sits in the daemon's scratch
    // folder, which offers no Add repo; every other shell keeps its banner.
    match container.kind {
        ContainerKind::Dir => container.path.is_some(),
        ContainerKind::Shell => {
            container.path.is_some() && !container.leaves.iter().any(|leaf| leaf.account_login)
        }
        ContainerKind::Workspace
        | ContainerKind::Repo
        | ContainerKind::Detached
        | ContainerKind::Tab
        | ContainerKind::Unbound => false,
    }
}

/// The leaves of one container that draw: a row at depth 0 when `shows`
/// answers yes for it, a nested row exactly when its host session's row in
/// the same container draws and is not folded, and a run's subagent exactly
/// when its run's row draws.
fn shown_leaves(leaves: &[Leaf], shows: impl Fn(&Leaf) -> bool) -> Vec<&Leaf> {
    // A tab's leaves span hosts, so a row is matched by host and id.
    let open_hosts: HashSet<(&HostKey, &str)> = leaves
        .iter()
        .filter(|leaf| leaf.host_session.is_none() && !leaf.collapsed && shows(leaf))
        .map(|leaf| (&leaf.host, leaf.id.as_str()))
        .collect();
    let shown_runs: HashSet<(&HostKey, &str)> = leaves
        .iter()
        .filter(|leaf| {
            leaf.kind == LeafKind::Dispatch && leaf.host_session.is_none() && shows(leaf)
        })
        .map(|leaf| (&leaf.host, leaf.id.as_str()))
        .collect();
    leaves
        .iter()
        .filter(|leaf| match leaf.host_session.as_deref() {
            Some(host_id) => open_hosts.contains(&(&leaf.host, host_id)),
            None => match leaf.run_id.as_deref() {
                Some(run_id) => shown_runs.contains(&(&leaf.host, run_id)),
                None => shows(leaf),
            },
        })
        .collect()
}

/// How opaque a dragged container's group or leaf stays in its place.
const DRAGGED_ROW_OPACITY: f32 = 0.4;
/// How opaque the rows of a remote host that is not open draw.
const DIMMED_ROW_OPACITY: f32 = 0.55;

/// `row` at [`DIMMED_ROW_OPACITY`] when `dim`; it stays clickable.
fn dimmed<E: Styled>(row: E, dim: bool) -> E {
    if dim {
        row.opacity(DIMMED_ROW_OPACITY)
    } else {
        row
    }
}
/// The insertion line's thickness.
const DROP_LINE_HEIGHT: f32 = 2.0;
/// Where a row's drag ghost sits, right of and below the pointer.
const ROW_GHOST_NUDGE: Point<Pixels> = Point {
    x: px(10.0),
    y: px(14.0),
};

/// `leaf`'s row in `container`, which drags in every container (onto a
/// pane or a tab pill) and reorders only within a workspace, repo or tab
/// container, with the insertion line when a drop would land at it.
fn leaf_drag_row(
    container: &Container,
    leaf: &Leaf,
    ctx: &LeafRows<'_>,
    window: &Window,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let t = theme(cx);
    let target = SidebarRow::Leaf {
        container_key: container.key.clone(),
        session_id: leaf.id.clone(),
    };
    // The leaf's own host: a tab's leaves span hosts, so its container's
    // host does not name theirs.
    let session = SessionRef::new(leaf.host.clone(), leaf.id.clone());
    // An offline host's leaf is as inert as its other dimmed rows: like an
    // SH or DIR header it neither drags nor takes a drop, so no drag starts
    // and no drop mark shows while the host is away.
    let kind = leaf.kind;
    let dim_host = ctx.dimmed.hosts.contains(&leaf.host);
    let desktop = ctx.chrome == SidebarChrome::Desktop;
    let payload = if ctx.dimmed.containers.contains(&container.key) || dim_host || !desktop {
        None
    } else {
        match leaf.kind {
            LeafKind::Session => drag::leaf_payload(container, &session),
            // A dispatch run's leaf drags its run, and a subagent's drags the
            // subagent, to a pane that follows it.
            LeafKind::Dispatch => Some(DragPayload::Run {
                run_id: leaf.id.clone(),
                host: leaf.host.clone(),
            }),
            // A session subagent's follow names the session it runs under,
            // so a leaf without one drags nothing, and a run's subagent
            // drags the run's subagent by its run and agent id.
            LeafKind::Subagent if leaf.run_id.is_some() => {
                leaf.run_id.clone().map(|run_id| DragPayload::RunSubagent {
                    run_id,
                    agent_id: leaf.id.clone(),
                    host: leaf.host.clone(),
                })
            }
            LeafKind::Subagent => {
                leaf.host_session
                    .as_ref()
                    .map(|host_session| DragPayload::Subagent {
                        session_id: host_session.clone(),
                        agent_id: leaf.id.clone(),
                        host: leaf.host.clone(),
                    })
            }
        }
    };
    let dragged = payload.is_some() && ctx.dragged == payload;
    let line = ctx.mark_at(&target).map(|side| {
        let selector = format!("sidebar-drop-mark-{}-{}", container.key, leaf.id);
        drop_line(selector, side, &t)
    });
    // The menu opens for the session of this row's host, whichever other
    // host lists the same id; a dispatch run's leaf opens the run's menu,
    // and a subagent's opens none: Open, its click, is its only action.
    let menu_session = session.clone();
    let row = leaf_row(leaf, &session.host, ctx, window, cx).when(desktop, |row| {
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                let SessionRef { host, id } = &menu_session;
                match kind {
                    LeafKind::Session => {
                        this.open_session_menu(host, id, None, event.position, window, cx);
                    }
                    LeafKind::Dispatch => {
                        this.open_dispatch_menu(host, id, event.position, window, cx);
                    }
                    LeafKind::Subagent => {}
                }
                cx.stop_propagation();
            }),
        )
    });
    let dim = match leaf.kind {
        LeafKind::Session => ctx.dimmed.sessions.contains(leaf.id.as_str()),
        LeafKind::Dispatch | LeafKind::Subagent => ctx.dimmed.hosts.contains(&leaf.host),
    };
    dimmed(draggable_row(row, payload, &target, &leaf.label, cx), dim)
        .when(dragged, |row| row.opacity(DRAGGED_ROW_OPACITY))
        .children(line)
}

/// `row` as a drag source carrying `payload` and as the drop target
/// `target`; a row with no payload (an SH, DIR, Detached or Unbound
/// container's header) neither drags nor takes drops. Every leaf drags;
/// only leaves of workspace, repo and tab containers reorder.
fn draggable_row(
    row: Stateful<Div>,
    payload: Option<DragPayload>,
    target: &SidebarRow,
    label: &str,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let Some(payload) = payload else {
        return row;
    };
    let (move_target, drop_target) = (target.clone(), target.clone());
    row.on_drag_move(
        cx.listener(move |this, event: &DragMoveEvent<DragPayload>, _, cx| {
            this.on_sidebar_drag_move(&move_target, event, cx);
        }),
    )
    .on_drop(cx.listener(move |this, payload: &DragPayload, _, cx| {
        this.on_sidebar_drop(&drop_target, payload, cx);
    }))
    .on_drag(payload, row_ghost(label, cx))
}

/// What starts a sidebar row's drag: it records the dragged row on the root
/// and builds the label that follows the pointer.
fn row_ghost(
    label: &str,
    cx: &mut Context<RootView>,
) -> impl Fn(&DragPayload, Point<Pixels>, &mut Window, &mut App) -> Entity<RowGhost> + 'static {
    let root = cx.entity().downgrade();
    let label: SharedString = label.to_owned().into();
    move |payload, offset, _, cx| {
        let payload = payload.clone();
        if let Err(err) = root.update(cx, |this, _| this.note_sidebar_drag(payload)) {
            tracing::warn!(%err, "sidebar drag: the window's root view is gone");
        }
        let label = label.clone();
        cx.new(|_| RowGhost { label, offset })
    }
}

/// The accent line at `side` of a row or a container's group, where a
/// dragged row lands.
fn drop_line(selector: String, side: Side, t: &UiTheme) -> Div {
    let line = div()
        .driver_id(move || selector)
        .absolute()
        .left(px(ROW_PADDING))
        .right(px(ROW_PADDING))
        .h(px(DROP_LINE_HEIGHT))
        .rounded(px(DROP_LINE_HEIGHT / 2.0))
        .bg(gpui::rgb(t.accent));
    match side {
        Side::Before => line.top(px(-DROP_LINE_HEIGHT / 2.0)),
        Side::After => line.bottom(px(-DROP_LINE_HEIGHT / 2.0)),
    }
}

/// The label of a dragged sidebar row that follows the pointer.
pub(crate) struct RowGhost {
    label: SharedString,
    /// Where the pointer sat in the row when the drag started. gpui draws
    /// the ghost that far up and left of the pointer; the ghost moves back
    /// by it.
    offset: Point<Pixels>,
}

impl Render for RowGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div().child(
            div()
                .driver_id(|| "sidebar-drag-ghost".to_owned())
                .absolute()
                .left(self.offset.x + ROW_GHOST_NUDGE.x)
                .top(self.offset.y + ROW_GHOST_NUDGE.y)
                .flex()
                .items_center()
                .h(ui_px(cx, 26.0))
                .px(px(10.0))
                .whitespace_nowrap()
                .rounded(px(6.0))
                .bg(gpui::rgb(t.raised))
                .border_1()
                .border_color(gpui::rgb(t.line_strong))
                .shadow_lg()
                .opacity(0.85)
                .font_family(fonts::ui_family(cx))
                .font_weight(fonts::ui_weight(cx, gpui::FontWeight::NORMAL))
                .text_size(ui_px(cx, 11.0))
                .text_color(gpui::rgb(t.text))
                .child(self.label.clone()),
        )
    }
}

impl RootView {
    /// Records the row a sidebar drag picked up: a tab container's tab as a
    /// pill drag does, so the pills mark and take it, else the container or
    /// leaf.
    fn note_sidebar_drag(&mut self, payload: DragPayload) {
        match payload {
            DragPayload::Tab(id) => self.tab_drag = Some(id),
            other => self.sidebar_drag = Some(other),
        }
    }

    /// The sidebar row being dragged, a tab container's tab included, while
    /// gpui's drag under way is a sidebar row or pill drag.
    fn dragged_sidebar_row(&self, cx: &App) -> Option<DragPayload> {
        self.active_sidebar_drag(cx).cloned().or_else(|| {
            self.active_tab_drag(cx)
                .map(|id| DragPayload::Tab(id.to_owned()))
        })
    }

    /// The sidebar row the insertion line stands at and the side of it,
    /// while a sidebar row or pill drag is under way and a drop there would
    /// change the order.
    #[must_use]
    pub fn sidebar_drop_mark(&self, cx: &App) -> Option<(SidebarRow, Side)> {
        self.sidebar_drop
            .clone()
            .filter(|_| self.dragged_sidebar_row(cx).is_some())
    }

    /// Follows a drag over the sidebar row `row`: a drag over its half that
    /// a drop would turn into a new order marks that side; anything else
    /// takes the mark off this row. gpui calls this for every move of the
    /// drag, over the row or not.
    fn on_sidebar_drag_move(
        &mut self,
        row: &SidebarRow,
        event: &DragMoveEvent<DragPayload>,
        cx: &mut Context<Self>,
    ) {
        let at = event.event.position;
        let bounds = event.bounds;
        let target = bounds
            .contains(&at)
            .then(|| {
                let side = drag::side_of(
                    at.y / px(1.0),
                    bounds.origin.y / px(1.0),
                    bounds.size.height / px(1.0),
                );
                self.sidebar_drop_message(event.drag(cx), row, side)
                    .map(|_| (row.clone(), side))
            })
            .flatten();
        let marked_here = self.sidebar_drop.as_ref().is_some_and(|(r, _)| r == row);
        if target.is_some() && target != self.sidebar_drop {
            self.sidebar_drop = target;
            cx.notify();
        } else if target.is_none() && marked_here {
            self.sidebar_drop = None;
            cx.notify();
        }
    }

    /// What a sidebar drop of `payload` at `side` of `row` sends. A workspace
    /// or repo dropped on another one's header moves in the full manual order,
    /// so a row the Active filter hides keeps its place; the drop is refused
    /// on another host's row, and under a repo sort other than Manual unless
    /// both rows sort into the same group.
    fn sidebar_drop_message(
        &self,
        payload: &DragPayload,
        row: &SidebarRow,
        side: Side,
    ) -> Option<ClientMessage> {
        let shown = self.sidebar_containers();
        let (DragPayload::Container(dragged), SidebarRow::Container(target)) = (payload, row)
        else {
            return drag::sidebar_reorder(payload, &shown, row, side);
        };
        let dragged_key = &shown
            .iter()
            .find(|c| drag::container_ref(c).as_ref() == Some(dragged))?
            .key;
        if self.host_of_container(dragged_key) != self.host_of_container(target) {
            return None;
        }
        let sorted = self.sidebar.sidebar_view() == SidebarView::Repos
            && self.sidebar.repo_sort() != RepoSort::Manual;
        if sorted && !self.sidebar.same_sort_group(dragged_key, target) {
            return None;
        }
        drag::sidebar_reorder(payload, &shown, row, side)?;
        drag::sidebar_reorder(payload, &self.sidebar.containers(), row, side)
    }

    /// Splits a container order over every host's containers into one per
    /// host, each keeping its containers' order.
    fn containers_by_host(&self, ordered: Vec<ContainerRef>) -> Vec<(HostKey, Vec<ContainerRef>)> {
        let mut by_host: Vec<(HostKey, Vec<ContainerRef>)> = Vec::new();
        for container in ordered {
            let host = match &container {
                ContainerRef::Repo(id) => self.host_of_repo(id),
                ContainerRef::Workspace(id) => self.host_of_workspace(id),
            };
            match by_host.iter_mut().find(|(owner, _)| *owner == host) {
                Some((_, refs)) => refs.push(container),
                None => by_host.push((host, vec![container])),
            }
        }
        by_host
    }

    /// Splits a container order over every host's containers into one per
    /// host, and takes and sends each to its own host; a host whose order
    /// it leaves unchanged is sent nothing.
    fn reorder_containers_by_host(&mut self, ordered: Vec<ContainerRef>) {
        let current: Vec<ContainerRef> = self
            .sidebar
            .containers()
            .iter()
            .filter_map(drag::container_ref)
            .collect();
        let before = self.containers_by_host(current);
        for (host, ordered) in self.containers_by_host(ordered) {
            let unchanged = before
                .iter()
                .any(|(owner, refs)| *owner == host && *refs == ordered);
            if unchanged {
                continue;
            }
            self.sidebar.reorder_containers_local(&host, &ordered);
            self.send_to(&host, ClientMessage::ReorderContainers { ordered });
        }
    }

    /// A drop on the sidebar row `row` where the line stands: the new order
    /// shows at once and goes to the daemon, whose broadcast then agrees. A
    /// tab reorders the strip as a pill drop does.
    fn on_sidebar_drop(&mut self, row: &SidebarRow, payload: &DragPayload, cx: &mut Context<Self>) {
        let mark = self.sidebar_drop.take();
        self.sidebar_drag = None;
        self.tab_drag = None;
        self.tab_drop = None;
        cx.notify();
        let Some((target, side)) = mark.filter(|(marked, _)| marked == row) else {
            return;
        };
        match self.sidebar_drop_message(payload, &target, side) {
            Some(ClientMessage::ReorderTabs { ordered_ids, .. }) => {
                self.reorder_tabs_by_drop(ordered_ids);
            }
            Some(ClientMessage::ReorderContainers { ordered }) => {
                self.reorder_containers_by_host(ordered);
            }
            Some(ClientMessage::ReorderSessions {
                container_id,
                ordered_ids,
            }) => {
                // The container's id holds no host, and another host may
                // register the same repo id: the row dropped on names it.
                let key = match &target {
                    SidebarRow::Leaf { container_key, .. } => container_key,
                    SidebarRow::Container(key) => key,
                };
                let host = self.host_of_container(key);
                self.sidebar
                    .reorder_sessions_local(&host, &container_id, &ordered_ids);
                self.send_to(
                    &host,
                    ClientMessage::ReorderSessions {
                        container_id,
                        ordered_ids,
                    },
                );
            }
            _ => {}
        }
    }
}

/// The folder under an expanded DIR or SH container, with the actions its
/// container offers: Add repo always, Add workspace once a scan found a
/// `.code-workspace` file there.
fn path_banner(
    container: &Container,
    path: &str,
    add_workspace: Option<&str>,
    cx: &mut Context<RootView>,
) -> Div {
    let t = theme(cx);
    let key = container.key.clone();
    let banner_selector = format!("container-{key}-banner");
    let repo_selector = format!("container-{key}-add-repo");
    let repo_path = path.to_owned();
    let repo_host = container.host.clone();
    let repo_tip = format!("Add repo: {path}");
    let banner = div()
        .driver_id(move || banner_selector.clone())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(6.0))
        .pl(px(LEAF_INDENT))
        .pr(px(ROW_PADDING))
        .py(px(4.0))
        .text_size(ui_px(cx, TAG_TEXT_SIZE + 1.0))
        .text_color(gpui::rgb(t.muted))
        .child(div().flex_1().min_w(px(0.0)).child(truncating(
            &format!("container-{key}-path"),
            StyledText::new(path.to_owned()),
        )))
        .child(
            banner_link(repo_selector, "Add repo", repo_tip, &t).on_click(cx.listener(
                move |this, _: &ClickEvent, _window, _cx| {
                    this.add_repo_at(&repo_host, repo_path.clone());
                },
            )),
        );
    let Some(name) = add_workspace else {
        return banner;
    };
    let workspace_selector = format!("container-{key}-add-workspace");
    let workspace_path = path.to_owned();
    let workspace_host = container.host.clone();
    let workspace_tip = format!("Add workspace: {name}");
    banner.child(
        banner_link(workspace_selector, "Add workspace", workspace_tip, &t).on_click(cx.listener(
            move |this, _: &ClickEvent, _window, _cx| {
                this.add_workspace_from_scan(&workspace_host, &workspace_path);
            },
        )),
    )
}

/// A banner action: plain text that reads as a link, naming what it acts on
/// in its hover text.
fn banner_link(selector: String, label: &'static str, tip: String, t: &UiTheme) -> Stateful<Div> {
    div()
        .id(SharedString::from(selector.clone()))
        .driver_id(move || selector.clone())
        .flex_none()
        .cursor_pointer()
        .text_color(gpui::rgb(t.text_2))
        .hover(move |style| style.text_color(gpui::rgb(t.text)))
        .tooltip(tooltip(tip))
        .child(label)
}

/// The text under an expanded Unbound container, with the pill it names.
fn unbound_banner(offset: i8, t: &UiTheme) -> Div {
    div()
        .driver_id(|| "unbound-banner".to_owned())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(3.0))
        .pl(px(LEAF_INDENT))
        .pr(px(ROW_PADDING))
        .py(px(4.0))
        .text_size(ui_px_at(offset, TAG_TEXT_SIZE + 1.0))
        .text_color(gpui::rgb(t.muted))
        .child("These sessions are alive but no tab currently references them. Click the")
        .child(unbound_pill_look(offset, div(), t).child("unbound"))
        .child("pill on a session to open it in a new tab.")
}

/// The Detached banner's Stop all waiting for its second click.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DetachedStopAll {
    #[default]
    Idle,
    Armed,
}

impl DetachedStopAll {
    /// Whether the chip shows its confirming label.
    pub(crate) const fn armed(self) -> bool {
        matches!(self, Self::Armed)
    }

    /// A click with no argument carrying whether it was armed on entry: the
    /// first click arms it, the second disarms it.
    pub(crate) fn click(&mut self) -> bool {
        let armed = self.armed();
        *self = if armed { Self::Idle } else { Self::Armed };
        armed
    }

    /// Returns whether it was armed.
    pub(crate) fn disarm(&mut self) -> bool {
        let armed = self.armed();
        *self = Self::Idle;
        armed
    }
}

/// The Detached banner's Stop all chip: selector, both labels and each
/// state's hover text.
const DETACHED_STOP_ALL_SELECTOR: &str = "detached-stop-all";
const DETACHED_STOP_ALL: &str = "Stop all";
const DETACHED_STOP_ALL_ARMED: &str = "Confirm: stop all";
const DETACHED_STOP_ALL_TIP: &str = "Stop every session still running in this container";
const DETACHED_STOP_ALL_ARMED_TIP: &str = "Click again to stop every running session";

/// Whether the Detached container's banner shows its Stop all chip: the
/// container is expanded and one of its leaves still runs.
fn detached_stop_all_shown(containers: &[Container]) -> bool {
    containers.iter().any(|container| {
        container.kind == ContainerKind::Detached
            && !container.collapsed
            && container
                .leaves
                .iter()
                .any(|leaf| leaf.kind == LeafKind::Session && leaf.status != SessionStatus::Stopped)
    })
}

/// The text under an expanded Detached container, with its Stop all chip
/// while one of its leaves still runs.
fn detached_banner(
    container: &Container,
    armed: bool,
    chrome: SidebarChrome,
    cx: &mut Context<RootView>,
) -> Div {
    let t = theme(cx);
    let live: Vec<String> = container
        .leaves
        .iter()
        .filter(|_| chrome == SidebarChrome::Desktop)
        .filter(|leaf| leaf.kind == LeafKind::Session && leaf.status != SessionStatus::Stopped)
        .map(|leaf| leaf.id.clone())
        .collect();
    let banner = div()
        .driver_id(|| "detached-banner".to_owned())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(3.0))
        .pl(px(LEAF_INDENT))
        .pr(px(ROW_PADDING))
        .py(px(4.0))
        .text_size(ui_px(cx, TAG_TEXT_SIZE + 1.0))
        .text_color(gpui::rgb(t.muted));
    if live.is_empty() {
        return banner.child(DETACHED_BANNER);
    }
    banner
        .child(div().flex_1().min_w(px(0.0)).child(DETACHED_BANNER))
        .child(detached_stop_all_chip(live, armed, cx))
}

/// The Detached banner's Stop all chip: the first click arms it, the second
/// stops every leaf in `live`.
fn detached_stop_all_chip(
    live: Vec<String>,
    armed: bool,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let tip = if armed {
        DETACHED_STOP_ALL_ARMED_TIP
    } else {
        DETACHED_STOP_ALL_TIP
    };
    chip(
        crate::fonts::ui_text_size(cx),
        div()
            .id(SharedString::from(DETACHED_STOP_ALL_SELECTOR))
            .driver_id(|| DETACHED_STOP_ALL_SELECTOR.to_owned()),
        ChipSize::Row,
        &t,
    )
    .cursor_pointer()
    .text_color(gpui::rgb(if armed { t.danger } else { t.text_2 }))
    .hover(move |style| style.bg(gpui::rgb(t.hover)))
    .tooltip(tooltip(tip))
    .child(if armed {
        DETACHED_STOP_ALL_ARMED
    } else {
        DETACHED_STOP_ALL
    })
    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
        this.click_detached_stop_all(&live, cx);
    }))
    .into_any_element()
}

/// The unbound pill's look: dim italic text in a dim border.
fn unbound_pill_look<E: Styled>(offset: i8, pill: E, t: &UiTheme) -> E {
    pill.flex_none()
        .px(px(4.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(gpui::rgb(t.muted))
        .text_size(ui_px_at(offset, TAG_TEXT_SIZE))
        .text_color(gpui::rgb(t.muted))
        .italic()
        .opacity(0.8)
}

/// The sidebar rows whose host is a remote host that is not open, which
/// draw dimmed.
struct DimmedRows<'a> {
    /// The containers, by key: their header and banners dim.
    containers: HashSet<String>,
    /// The sessions, by id: their rows dim.
    sessions: HashSet<&'a str>,
    /// The hosts, by key: their dispatch runs' rows dim.
    hosts: Vec<HostKey>,
}

/// What every leaf row of one render shares.
struct LeafRows<'a> {
    /// The session the active pane shows.
    attached: Option<&'a str>,
    accents: HashMap<&'a str, u32>,
    /// Each repo and workspace header's stripe accent, by container key
    /// ([`crate::sidebar::SidebarModel::container_accent`]).
    container_accents: HashMap<String, u32>,
    /// Each shown session's pill, by host and session id; `None` until the
    /// daemon's tab list is in, when every session would look unbound.
    pills: Option<HashMap<SessionRef, TabPill>>,
    /// The grouping drawn, which decides which pills a leaf shows
    /// ([`shown_pill`]).
    view: SidebarView,
    /// The sessions that cannot be shown in a pane.
    headless: HashSet<&'a str>,
    density: LeafDensity,
    /// How subagent rows and dispatch run rows draw.
    subagent_rows: SubagentRows,
    /// How many of a repo or workspace's sessions show under its row.
    under_repos: SessionsUnderRepos,
    /// The width a Comfortable subline's text and chips share, in px.
    subline_room: f32,
    /// The container row the sidebar's keys act on, if any.
    focused_row: Option<&'a str>,
    /// The container row the pointer is over, if any.
    hovered_row: Option<&'a str>,
    /// The Detached banner's Stop all is armed.
    detached_stop_all: bool,
    /// The chip label of each remote host a tab or Unbound container's leaf
    /// is on; empty in the Repos view, whose host headers name the host.
    host_chips: HashMap<HostKey, HostLabel>,
    /// The rows whose host is a remote host that is not open.
    dimmed: DimmedRows<'a>,
    /// The sessions Select launched marked.
    highlighted: &'a LaunchHighlight,
    /// What the sidebar row or pill drag under way carries.
    dragged: Option<DragPayload>,
    /// The row the insertion line stands at, and the side of it.
    drop_mark: Option<(SidebarRow, Side)>,
    /// The window the rows are drawn for.
    chrome: SidebarChrome,
    /// What a session label's Linear chip reads.
    title_chips: TitleChips<'a>,
}

impl LeafRows<'_> {
    /// The side of `row` the insertion line stands at, when it is there.
    fn mark_at(&self, row: &SidebarRow) -> Option<Side> {
        self.drop_mark
            .as_ref()
            .filter(|(marked, _)| marked == row)
            .map(|(_, side)| *side)
    }

    /// `host`'s session `id`'s tab pill; `None` until the tab list is in.
    fn pill(&self, host: &HostKey, id: &str) -> Option<TabPill> {
        let shown = SessionRef::new(host.clone(), id);
        self.pills.as_ref().and_then(|pills| {
            shown_pill(
                pills.get(&shown).cloned().unwrap_or(TabPill::Unbound),
                self.view,
            )
        })
    }

    /// Whether session `id` can be shown in a pane.
    fn attachable(&self, id: &str) -> bool {
        !self.headless.contains(id)
    }

    /// Whether `leaf` of a repo or workspace row shows in the chosen mode;
    /// every other kind of row shows all its leaves, and the session the
    /// focused pane shows always keeps its row.
    fn shows(&self, kind: ContainerKind, leaf: &Leaf) -> bool {
        if self.attached == Some(leaf.id.as_str()) {
            return true;
        }
        match kind {
            ContainerKind::Repo | ContainerKind::Workspace => self.under_repos.shows(leaf),
            _ => true,
        }
    }
}

/// The hover of an unbound pill on a session that cannot be shown in a pane.
const HEADLESS_PILL_TIP: &str =
    "Headless sessions run without a terminal, so they can't be opened in a tab";

/// A leaf chip's size: at the subline's end, or in the chip row and a
/// Compact line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChipSize {
    Subline,
    Row,
}

impl ChipSize {
    const fn height(self) -> f32 {
        match self {
            Self::Subline => 17.0,
            Self::Row => 20.0,
        }
    }

    /// The chip's drawn height at UI text offset `offset`, as [`chip`]
    /// sizes it.
    pub(crate) fn drawn_height(self, offset: i8) -> Pixels {
        ui_px_at(offset, self.height())
    }

    const fn padding(self) -> f32 {
        match self {
            Self::Subline => 5.0,
            Self::Row => 7.0,
        }
    }

    const fn text_size(self) -> f32 {
        match self {
            Self::Subline => 10.0,
            Self::Row => 11.0,
        }
    }
}

/// An outlined Geist Mono chip of `size`, lettered in `t.subtle`.
pub(crate) fn chip<E: Styled>(offset: i8, element: E, size: ChipSize, t: &UiTheme) -> E {
    element
        .flex()
        .flex_none()
        .items_center()
        .h(ui_px_at(offset, size.height()))
        .px(px(size.padding()))
        .rounded(px(5.0))
        .border_1()
        .border_color(gpui::rgb(t.line_strong))
        .font_family(DEFAULT_FAMILY)
        .font_weight(crate::fonts::mono_weight())
        .text_size(ui_px_at(offset, size.text_size()))
        .text_color(gpui::rgb(t.subtle))
}

/// A chip's lettering, ending in `…` when the chip is capped. `id` names it
/// for the ellipsis probe.
fn chip_text(id: &str, text: String) -> Div {
    ellipsized_box().children(ellipsized(
        id,
        SharedString::from(text.clone()),
        StyledText::new(text),
    ))
}

/// The box a content-sized text sits in when it may shrink: the invisible
/// copy sizes it and the drawn copy lies over it.
fn ellipsized_box() -> Div {
    div()
        .relative()
        .min_w(px(0.0))
        .overflow_hidden()
        .whitespace_nowrap()
}

/// The pill a leaf draws in `view`: none in the Tabs view for a session a
/// tab shows, since its leaf already sits under each such tab; the
/// `unbound` pill, which opens the session in a tab, shows in both.
pub(crate) fn shown_pill(pill: TabPill, view: SidebarView) -> Option<TabPill> {
    (view == SidebarView::Repos || pill == TabPill::Unbound).then_some(pill)
}

/// A tab pill's lettering.
fn pill_text(pill: &TabPill) -> String {
    match pill {
        TabPill::Unbound => "unbound".to_owned(),
        TabPill::One { name, .. } => format!("T:{name}"),
        TabPill::Many(names) => format!("T:×{}", names.len()),
    }
}

/// A leaf's tab pill as its row draws it: whether its session can show in
/// a pane, and the host of the row, whose session the pill opens.
struct PillChip<'a> {
    pill: TabPill,
    attachable: bool,
    host: &'a HostKey,
}

/// A leaf's tab pill: `unbound` opens the session in a new tab when it can
/// be shown in a pane; `T:<name>` and `T:×N` say where it is shown and do
/// nothing of their own.
fn leaf_pill(
    shown: &PillChip<'_>,
    session_id: &str,
    size: ChipSize,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let (pill, attachable) = (&shown.pill, shown.attachable);
    let t = theme(cx);
    let selector = format!("leaf-pill-{}", leaf_key(shown.host, session_id));
    let text = chip_text(&selector, pill_text(pill));
    let base = chip(
        crate::fonts::ui_text_size(cx),
        div()
            .id(SharedString::from(selector.clone()))
            .driver_id(move || selector),
        size,
        &t,
    )
    .child(text);
    let tip = pill.hover();
    match pill {
        TabPill::Unbound if !attachable => {
            base.tooltip(tooltip(HEADLESS_PILL_TIP)).into_any_element()
        }
        TabPill::Unbound => {
            let id = session_id.to_owned();
            let host = shown.host.clone();
            base.cursor_pointer()
                .hover(move |style| style.bg(gpui::rgb(t.hover)))
                .tooltip(tooltip(tip))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open_in_new_tab(&host, &id);
                    cx.stop_propagation();
                }))
                .into_any_element()
        }
        TabPill::One { .. } => base
            .max_w(px(PILL_MAX_WIDTH))
            .tooltip(tooltip(tip))
            .into_any_element(),
        TabPill::Many(_) => base
            .bg(gpui::rgb(t.raised))
            .border_color(gpui::rgb(t.raised))
            .text_color(gpui::rgb(t.text_2))
            .tooltip(tooltip(tip))
            .into_any_element(),
    }
}

/// The id part of every selector `host`'s leaf of session `id` carries:
/// `{id}` on This PC, `{host key}::{id}` on a remote host (the container
/// key convention), so two hosts' leaves of one id stay apart and all of a
/// leaf's selectors move together.
#[must_use]
pub fn leaf_key(host: &HostKey, id: &str) -> String {
    match host.wire() {
        None => id.to_owned(),
        Some(key) => format!("{key}::{id}"),
    }
}

/// The leaf's chips: its tab pill, when the tab list is in, then the
/// session's provider, then its orphan, abandoned or parked tag. `key` is
/// the leaf's [`leaf_key`].
fn leaf_chips(
    leaf: &Leaf,
    key: &str,
    pill: Option<PillChip<'_>>,
    size: ChipSize,
    cx: &mut Context<RootView>,
) -> Vec<AnyElement> {
    let t = theme(cx);
    let mut chips: Vec<AnyElement> = pill
        .map(|pill| leaf_pill(&pill, &leaf.id, size, cx))
        .into_iter()
        .collect();
    for (index, agent_chip) in leaf.chips.iter().enumerate() {
        let name = if index == 0 {
            format!("leaf-provider-{key}")
        } else {
            format!("leaf-provider-{key}-{index}")
        };
        let selector = name.clone();
        chips.push(
            chip(
                crate::fonts::ui_text_size(cx),
                div()
                    .id(SharedString::from(name.clone()))
                    .driver_id(move || selector),
                size,
                &t,
            )
            .bg(gpui::rgb(t.chip))
            .border_color(gpui::rgba(t.transparent))
            .text_color(gpui::rgb(t.text_2))
            .tooltip(tooltip(chip_tip(agent_chip).to_owned()))
            .child(chip_text(&name, agent_chip.text.clone()))
            .into_any_element(),
        );
    }
    if let Some((text, tip)) = leaf.state.tag() {
        let name = format!("leaf-state-{key}");
        chips.push(
            chip(
                crate::fonts::ui_text_size(cx),
                div().id(SharedString::from(name.clone())),
                size,
                &t,
            )
            .tooltip(tooltip(tip))
            .child(chip_text(&name, text))
            .into_any_element(),
        );
    }
    chips
}

/// The lettering of the chips [`leaf_chips`] draws for `leaf`: its tab pill
/// when the tab list is in, then the session's provider, then its orphan,
/// abandoned or parked tag. It is what the subline measures its fit
/// against.
fn chip_texts(leaf: &Leaf, pill: Option<&TabPill>) -> Vec<String> {
    pill.map(pill_text)
        .into_iter()
        .chain(leaf.chips.iter().map(|agent_chip| agent_chip.text.clone()))
        .chain(leaf.state.tag().map(|(text, _)| text))
        .collect()
}

/// The width `text` takes in `family` at `weight` and `size`, in px.
fn text_width(
    window: &Window,
    text: &str,
    family: impl Into<SharedString>,
    weight: FontWeight,
    size: Pixels,
) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: gpui::Font {
            weight,
            ..font(family)
        },
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line =
        window
            .text_system()
            .shape_line(SharedString::from(text.to_owned()), size, &[run], None);
    line.width / px(1.0)
}

/// Whether the subline's `text` and the subline-sized `chips` (their
/// lettering) fit side by side in `room` px, measured in the interface's
/// family at the sizes they draw at.
fn chips_fit(window: &Window, text: Option<&str>, chips: &[String], room: f32, cx: &App) -> bool {
    if chips.is_empty() {
        return true;
    }
    let size = ChipSize::Subline;
    let chip_frame = 2.0 * size.padding() + 2.0;
    let chips_width: f32 = chips
        .iter()
        .map(|chip| {
            let size = ui_px(cx, size.text_size());
            let width =
                text_width(window, chip, DEFAULT_FAMILY, fonts::mono_weight(), size) + chip_frame;
            width.min(PILL_MAX_WIDTH) + SUBLINE_GAP
        })
        .sum::<f32>()
        - SUBLINE_GAP;
    let text_width = text.map_or(0.0, |text| {
        let size = ui_px(cx, SUBLINE_TEXT_SIZE);
        let weight = fonts::ui_weight(cx, FontWeight::NORMAL);
        text_width(window, text, fonts::ui_family(cx), weight, size) + SUBLINE_GAP
    });
    text_width + chips_width <= room
}

/// The chevron before a container's name: right while folded, down while
/// open, none (an empty slot) for a tab with no sessions.
fn chevron(container: &Container, t: &UiTheme) -> AnyElement {
    let path = if container.kind == ContainerKind::Tab && container.leaves.is_empty() {
        None
    } else if container.collapsed {
        Some(SIDEBAR_CHEVRON_RIGHT_ICON)
    } else {
        Some(SIDEBAR_CHEVRON_DOWN_ICON)
    };
    match path {
        Some(path) => icon(path, 13.0, t.subtle).into_any_element(),
        None => div().flex_none().size(px(13.0)).into_any_element(),
    }
}

/// A container kind's icon, the selector suffix naming it and its colour;
/// none for Unbound.
fn kind_icon(
    kind: ContainerKind,
    plain: bool,
    t: &UiTheme,
) -> Option<(&'static str, &'static str, u32)> {
    match kind {
        ContainerKind::Workspace => Some((SIDEBAR_WORKSPACE_ICON, "ws", t.lilac)),
        ContainerKind::Repo if plain => Some((SIDEBAR_FOLDER_ICON, "folder", t.text_2)),
        ContainerKind::Repo => Some((SIDEBAR_BRANCH_ICON, "repo", t.text_2)),
        ContainerKind::Shell => Some((SIDEBAR_SHELL_ICON, "shell", t.text_2)),
        ContainerKind::Dir | ContainerKind::Detached => {
            Some((SIDEBAR_FOLDER_ICON, "folder", t.text_2))
        }
        ContainerKind::Tab => Some((SIDEBAR_TABS_ICON, "tabs", t.text_2)),
        ContainerKind::Unbound => None,
    }
}

/// Whether a container row holds the keyboard and the pointer.
#[derive(Debug, Clone, Copy)]
struct RowMarks {
    focused: bool,
    hovered: bool,
}

/// What a one-line container row draws before its badge: a lone shell's
/// Linear chip, if its name leads with an issue, and the name to show.
struct ContainerHead {
    lead: Option<AnyElement>,
    name: String,
}

/// `container`'s head: with title chip `issue`, the chip, tagged
/// `container-<key>-issue`, and the name's rest; else the whole name.
fn container_head(
    container: &Container,
    issue: Option<&TitleChip>,
    cx: &mut Context<RootView>,
) -> ContainerHead {
    let Some(issue) = issue else {
        return ContainerHead {
            lead: None,
            name: container.name.clone(),
        };
    };
    let offset = crate::fonts::ui_text_size(cx);
    let selector = format!("container-{}-issue", container.key);
    ContainerHead {
        lead: Some(issue_chip(offset, selector, issue, cx)),
        name: issue.rest.clone(),
    }
}

/// A container row's parts after the chevron: the kind icon, `head`'s chip,
/// the name, the attention badge, the kind tag and the session count, each
/// tagged `container-<key>-<part>`.
fn container_parts(
    offset: i8,
    shift: i8,
    container: &Container,
    head: ContainerHead,
    t: &UiTheme,
) -> Vec<AnyElement> {
    let mut parts = Vec::new();
    if let Some(icon) = container_icon(container, t) {
        parts.push(icon);
    }
    parts.extend(head.lead);
    parts.extend(container_info_parts(
        offset, shift, container, &head.name, t,
    ));
    parts
}

/// The container's kind icon, when its kind has one.
fn container_icon(container: &Container, t: &UiTheme) -> Option<AnyElement> {
    let part = |suffix: &str| format!("container-{}-{suffix}", container.key);
    let (path, suffix, color) = kind_icon(container.kind, container.plain, t)?;
    let selector = part(&format!("icon-{suffix}"));
    Some(
        div()
            .driver_id(|| selector)
            .flex()
            .flex_none()
            .child(icon(path, 14.0, color))
            .into_any_element(),
    )
}

/// The row's name, drawn as `name`, then its badge, tag and count.
fn container_info_parts(
    offset: i8,
    shift: i8,
    container: &Container,
    name: &str,
    t: &UiTheme,
) -> Vec<AnyElement> {
    let part = |suffix: &str| format!("container-{}-{suffix}", container.key);
    let mut parts = Vec::new();
    parts.push(
        truncating(&part("name"), StyledText::new(name.to_owned()))
            .flex_1()
            .text_size(ui_px_at(offset, 12.5))
            .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::SEMIBOLD))
            .text_color(gpui::rgb(t.text))
            .into_any_element(),
    );
    if container.attention {
        parts.push(container_badge(offset, shift, part("badge"), t).into_any_element());
    }
    let tag = part("tag");
    parts.push(
        div()
            .driver_id(|| tag)
            .flex_none()
            .font_family(DEFAULT_FAMILY)
            .font_weight(crate::fonts::mono_weight())
            .text_size(ui_px_at(offset, TAG_TEXT_SIZE))
            .text_color(gpui::rgb(t.subtle))
            .child(container.tag())
            .into_any_element(),
    );
    let count = part("count");
    parts.push(
        div()
            .driver_id(|| count)
            .flex_none()
            .min_w(px(14.0))
            .text_right()
            .text_size(ui_px_at(offset, 11.0))
            .text_color(gpui::rgb(t.subtle))
            .child(container.leaves.len().to_string())
            .into_any_element(),
    );
    parts
}

/// The `!` badge of a container holding a session that needs attention.
fn container_badge(offset: i8, shift: i8, selector: String, t: &UiTheme) -> Div {
    div()
        .driver_id(|| selector)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.0))
        .rounded(px(4.0))
        .bg(gpui::rgb(t.asking))
        .text_color(gpui::rgb(t.on_asking))
        .text_size(ui_px_at(offset, 11.0))
        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::BOLD))
        .child("!")
}

/// A container row's fixed height at UI text size `offset`: 30 px for one
/// line, 46 px for two (a launch summary under the name), each line adding
/// the offset once so rows stay even.
fn row_height(offset: i8, two_line: bool) -> Pixels {
    let (base, lines) = if two_line { (46.0, 2.0) } else { (30.0, 1.0) };
    px(base + lines * f32::from(offset))
}

/// A tab header's stripe `count` slices tall `height` px draw: how many
/// slices show, and the gap between them. The gap stays [`STRIPE_SLICE_GAP`]
/// while every slice stays at least [`STRIPE_SLICE_MIN_WITH_GAP`] tall; past
/// that the slices are gapless while they stay at least [`STRIPE_SLICE_MIN`];
/// past that only the first `floor(height / 2)` show, still with no gap.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a slice count far below f32's exact range and a small non-negative px height"
)]
pub(crate) fn stripe_layout(count: usize, height: f32) -> (usize, f32) {
    if count == 0 {
        return (0, STRIPE_SLICE_GAP);
    }
    let slices = count as f32;
    let gapped = (height - STRIPE_SLICE_GAP * (slices - 1.0)) / slices;
    if gapped >= STRIPE_SLICE_MIN_WITH_GAP {
        return (count, STRIPE_SLICE_GAP);
    }
    if height / slices >= STRIPE_SLICE_MIN {
        return (count, 0.0);
    }
    ((height / STRIPE_SLICE_MIN).floor().max(0.0) as usize, 0.0)
}

/// A header's stripe at its left edge, `height` px tall: a repo or
/// workspace's in its [`LeafRows::container_accents`] entry, a tab's sliced
/// into one equal slice per top-level session ([`tab_slices`]), drawing the
/// slices and gap [`stripe_layout`] keeps. `None` for every other header
/// and for a tab with no session.
fn container_stripe(
    container: &Container,
    ctx: &LeafRows<'_>,
    t: &UiTheme,
    height: Pixels,
) -> Option<Div> {
    let slices = match container.kind {
        ContainerKind::Tab => tab_slices(&container.leaves, &ctx.accents, t.accent),
        ContainerKind::Repo | ContainerKind::Workspace => ctx
            .container_accents
            .get(&container.key)
            .copied()
            .into_iter()
            .collect(),
        ContainerKind::Dir
        | ContainerKind::Shell
        | ContainerKind::Detached
        | ContainerKind::Unbound => Vec::new(),
    };
    if slices.is_empty() {
        return None;
    }
    let (shown, gap) = stripe_layout(slices.len(), height / px(1.0));
    Some(
        div()
            .absolute()
            .left(px(0.0))
            .top(px(HEADER_STRIPE_INSET_Y))
            .bottom(px(HEADER_STRIPE_INSET_Y))
            .w(px(ACCENT_STRIPE_WIDTH))
            .flex()
            .flex_col()
            .gap(px(gap))
            .children(
                slices
                    .into_iter()
                    .take(shown)
                    .map(|accent| div().flex_1().rounded(px(2.0)).bg(gpui::rgb(accent))),
            ),
    )
}

/// A tab header's stripe slices: the accent of each top-level session among
/// `leaves`, in row order; subagent and run rows add none.
pub(crate) fn tab_slices(leaves: &[Leaf], accents: &HashMap<&str, u32>, fallback: u32) -> Vec<u32> {
    leaves
        .iter()
        .filter(|leaf| leaf.kind == LeafKind::Session && leaf.depth == 0)
        .map(|leaf| leaf_accent(leaf, accents, fallback))
        .collect()
}

/// The accent `leaf`'s stripe draws in: a session's own, a subagent or run's
/// its parent session's, else `fallback`, the app accent.
fn leaf_accent(leaf: &Leaf, accents: &HashMap<&str, u32>, fallback: u32) -> u32 {
    let owner = match leaf.kind {
        LeafKind::Session => Some(leaf.id.as_str()),
        LeafKind::Subagent | LeafKind::Dispatch => leaf.host_session.as_deref(),
    };
    owner
        .and_then(|id| accents.get(id))
        .copied()
        .unwrap_or(fallback)
}

/// A container row: a click focuses and folds it; a right-click on a repo
/// or workspace opens its menu; a double-click there replays its last
/// launch, and its ▶ replays into the current tab. A row with a launch
/// summary is two lines.
fn container_row(
    container: &Container,
    issue: Option<&TitleChip>,
    marks: RowMarks,
    chrome: SidebarChrome,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let desktop = chrome == SidebarChrome::Desktop;
    let two_line = container.summary.is_some();
    let row = container_frame(container, two_line, marks, cx);
    let row = container_body(row, container, issue, cx);
    let row = row.when(
        container_launchable(container, desktop) && (marks.hovered || marks.focused),
        |row| row.child(container_launch(container, two_line, cx)),
    );
    container_handlers(row, container, desktop, cx)
}

/// Whether container row `container` replays its last launch: a repo or
/// workspace row in the desktop's panel.
fn container_launchable(container: &Container, desktop: bool) -> bool {
    desktop
        && matches!(
            container.kind,
            ContainerKind::Repo | ContainerKind::Workspace
        )
}

/// Container row `container`'s frame: its identity, height, padding and
/// hover fill, and the focus ring and marker while `marks` says it is
/// focused.
fn container_frame(
    container: &Container,
    two_line: bool,
    marks: RowMarks,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let t = theme(cx);
    let key = container.key.clone();
    let name = format!("container-{}", container.key);
    div()
        .id(SharedString::from(name.clone()))
        .driver_id(|| name)
        .relative()
        .flex()
        .flex_none()
        .gap(px(7.0))
        .h(row_height(crate::fonts::ui_text_size(cx), two_line))
        .pl(px(4.0))
        .pr(px(8.0))
        .cursor_pointer()
        .hover(move |style| style.bg(gpui::rgb(t.hover_bg)))
        .when(marks.focused, |row| {
            row.child(container_focus_ring(container, &theme(cx)))
                .child(focused_row_marker(key.clone(), cx))
        })
}

/// Container row `container`'s body after its frame `row`: with a launch
/// summary, its chevron, icon and summary lines; else its head and parts.
/// `issue` is the row's Linear chip.
fn container_body(
    row: Stateful<Div>,
    container: &Container,
    issue: Option<&TitleChip>,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let t = theme(cx);
    let row = if container.summary.is_some() {
        row.items_start().pt(px(5.0))
    } else {
        row.items_center()
    };
    let Some(summary) = container.summary.as_deref() else {
        let head = container_head(container, issue, cx);
        return row.child(chevron(container, &t)).children(container_parts(
            crate::fonts::ui_text_size(cx),
            crate::fonts::ui_weight_shift(cx),
            container,
            head,
            &t,
        ));
    };
    let row = row.child(div().mt(px(2.0)).child(chevron(container, &t)));
    let row = if let Some(icon) = container_icon(container, &t) {
        row.child(div().mt(px(2.0)).child(icon))
    } else {
        row
    };
    row.child(container_lines(
        crate::fonts::ui_text_size(cx),
        crate::fonts::ui_weight_shift(cx),
        container,
        summary,
        &t,
    ))
}

/// Container row `row`'s handlers: its tooltip, its menu on a right-click
/// (`desktop` only), the hover the sidebar tracks, and its click.
fn container_handlers(
    row: Stateful<Div>,
    container: &Container,
    desktop: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let key = container.key.clone();
    let hover_key = key.clone();
    let click = ContainerClick {
        key,
        id: container.id.clone(),
        host: container.host.clone(),
        launchable: container_launchable(container, desktop),
        workspace: container.kind == ContainerKind::Workspace,
    };
    let menu = MenuContainer::of(container).filter(|_| desktop);
    row.when_some(container.tooltip(), |row, tip| row.tooltip(tooltip(tip)))
        .when_some(menu, |row, menu| {
            row.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.open_container_menu(menu.clone(), event.position, window, cx);
                    cx.stop_propagation();
                }),
            )
        })
        .on_hover(cx.listener(move |this, over: &bool, _window, cx| {
            this.set_hovered_container(&hover_key, *over, cx);
        }))
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            container_click(this, &click, event, window, cx);
        }))
}

/// What a container row's click needs once the row is built: its key, id
/// and host, and whether it launches.
struct ContainerClick {
    key: String,
    id: String,
    host: HostKey,
    launchable: bool,
    workspace: bool,
}

/// What click `event` on container row `click` does: a double-click on a
/// launchable row replays its last launch into the current tab; any other
/// click focuses and folds it.
fn container_click(
    this: &mut RootView,
    click: &ContainerClick,
    event: &ClickEvent,
    window: &mut Window,
    cx: &mut Context<RootView>,
) {
    if click.launchable && event.click_count() >= 2 {
        let container = if click.workspace {
            launch_last::Container::Workspace(&click.id)
        } else {
            launch_last::Container::Repo(&click.id)
        };
        this.launch_last_row(
            &click.host,
            container,
            launch_last::Placement::CurrentTab,
            window,
            cx,
        );
        return;
    }
    this.focus_container_row(&click.key, window, cx);
    this.toggle_container(&click.key);
    cx.notify();
}

/// Laid over the focused container row `key`: where it lands is where a key
/// that opens the row's menu anchors it.
fn focused_row_marker(key: String, cx: &mut Context<RootView>) -> impl IntoElement {
    let root = cx.weak_entity();
    canvas(
        move |bounds, _, cx| {
            // Fails only when the view is gone, and the row with it.
            root.update(cx, |this, _| this.note_focused_row_bounds(&key, bounds))
                .ok();
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A repo or workspace row's launch-last ▶, at the row's right. It acts on
/// the press and stops it reaching the row, so the row never folds.
fn container_launch(
    container: &Container,
    two_line: bool,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let t = theme(cx);
    let selector = format!("container-{}-launch", container.key);
    let name = selector.clone();
    let group = selector.clone();
    let id = container.id.clone();
    let host = container.host.clone();
    let workspace = container.kind == ContainerKind::Workspace;
    div()
        .id(SharedString::from(selector))
        .group(group.clone())
        .driver_id(|| name)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .hover(move |style| style.bg(gpui::rgb(t.hover)))
        .when(two_line, |button| button.mt(px(2.0)))
        .tooltip(tooltip("Launch last again in the current tab"))
        .child(
            icon(SIDEBAR_PLAY_ICON, 12.0, t.subtle)
                .group_hover(group, move |style| style.text_color(gpui::rgb(t.text_2))),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let container = if workspace {
                    launch_last::Container::Workspace(&id)
                } else {
                    launch_last::Container::Repo(&id)
                };
                this.launch_last_row(
                    &host,
                    container,
                    launch_last::Placement::CurrentTab,
                    window,
                    cx,
                );
            }),
        )
}

/// The 2 px accent ring of the container row holding the keyboard.
fn container_focus_ring(container: &Container, t: &UiTheme) -> Div {
    focus_ring(4.0, t).driver_id(|| format!("container-{}-focus", container.key))
}

/// A two-line row's text: the name line over the launch summary.
fn container_lines(
    offset: i8,
    shift: i8,
    container: &Container,
    summary: &str,
    t: &UiTheme,
) -> Div {
    let part = |suffix: &str| format!("container-{}-{suffix}", container.key);
    let line = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .children(container_info_parts(
            offset,
            shift,
            container,
            &container.name,
            t,
        ));
    let selector = part("summary");
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.0))
        .child(line)
        .child(
            truncating(&selector, StyledText::new(summary.to_owned()))
                .driver_id(|| selector)
                .mt(px(1.0))
                .text_size(ui_px_at(offset, 10.5))
                .text_color(gpui::rgb(t.muted)),
        )
}

/// A session's leaf at the panel's density: a stripe in its accent down
/// its left edge, the label line, and in Comfortable the subline and, when
/// the chips do not fit beside it, the chip row.
fn leaf_row(
    leaf: &Leaf,
    host: &HostKey,
    ctx: &LeafRows<'_>,
    window: &Window,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let t = theme(cx);
    let id = leaf.id.as_str();
    let selected = ctx.attached == Some(id);
    let accent = leaf_accent(leaf, &ctx.accents, t.accent);
    let ground = leaf_ground(selected, ctx.highlighted.contains(id), &t);
    let key = leaf_key(host, id);
    let density = crate::subagents::row_density(leaf, ctx.density, ctx.subagent_rows);
    let row = leaf_click(
        leaf_frame(leaf, &key, ground, accent, density, cx),
        leaf,
        host,
        ctx.chrome,
        cx,
    );
    let inline = if ctx.chrome == SidebarChrome::Desktop {
        inline_buttons(leaf, host, &key, cx)
    } else {
        Vec::new()
    };
    // A Tabs-view leaf of a remote host names it, at the end of its name
    // row before the inline buttons.
    let host_tag = ctx.host_chips.get(host).map(|label| {
        let name = format!("sidebar-host-{}-{id}", label.short);
        host_chip(crate::fonts::ui_text_size(cx), name, label.clone(), &t)
    });
    let fold = session_fold(leaf, host, cx);
    let issue = ctx.title_chips.chip(host, &leaf.label);
    match density {
        LeafDensity::Compact => {
            let pill = if leaf.kind == LeafKind::Session {
                ctx.pill(host, id)
            } else {
                None
            }
            .map(|pill| PillChip {
                pill,
                attachable: ctx.attachable(id),
                host,
            });
            let chips = leaf_chips(leaf, &key, pill, ChipSize::Row, cx);
            row.flex_row()
                .items_center()
                .gap(px(8.0))
                .h(ui_px(cx, COMPACT_LEAF_HEIGHT))
                .children(titled_head(leaf, &key, issue.as_ref(), cx))
                .children(fold)
                .children(host_tag)
                .children(inline)
                .children(chips)
        }
        LeafDensity::Comfortable => {
            let label_line = div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .children(titled_head(leaf, &key, issue.as_ref(), cx))
                .children(fold)
                .children(host_tag)
                .children(inline);
            let lower = comfortable_lower(leaf, host, &key, ctx, window, cx);
            row.flex_col().py(px(6.0)).child(label_line).children(lower)
        }
    }
}

impl RootView {
    /// The fill session `id`'s leaf draws with: see [`leaf_ground`].
    #[must_use]
    pub fn leaf_fill(&self, id: &str, cx: &App) -> Option<u32> {
        let selected = self.focused_session().as_deref() == Some(id);
        leaf_ground(selected, self.launched_highlight.contains(id), &theme(cx))
    }
}

/// A leaf's fill: the selection while `selected`, else the launched tint while
/// `highlighted` by Select launched; None leaves the ground, lit on hover.
fn leaf_ground(selected: bool, highlighted: bool, t: &UiTheme) -> Option<u32> {
    if selected {
        Some(t.selection)
    } else if highlighted {
        Some(t.launched_tint)
    } else {
        None
    }
}

/// The leaf's box: its fill `ground`, or the hover fill without one, its
/// hover text and the accent stripe. `key` is the leaf's [`leaf_key`].
fn leaf_frame(
    leaf: &Leaf,
    key: &str,
    ground: Option<u32>,
    accent: u32,
    density: LeafDensity,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let t = theme(cx);
    let name = format!("leaf-{key}");
    div()
        .id(SharedString::from(name.clone()))
        .driver_id(|| name)
        .relative()
        .flex()
        .flex_none()
        .my(px(ROW_GAP))
        .ml(px(LEAF_INSET + NEST_INDENT * f32::from(leaf.depth)))
        .pl(px(LEAF_PAD_LEFT))
        .pr(px(ROW_PADDING))
        .rounded(px(6.0))
        .cursor_pointer()
        .when_some(ground, |row, ground| row.bg(gpui::rgb(ground)))
        .when(ground.is_none(), |row| {
            row.bg(gpui::rgba(t.row_card))
                .hover(move |style| style.bg(gpui::rgb(t.row_hover)))
        })
        .tooltip(tooltip(leaf.hover(density)))
        .child(
            div()
                .absolute()
                .left(px(STRIPE_LEFT))
                .top(px(STRIPE_INSET_Y))
                .bottom(px(STRIPE_INSET_Y))
                .w(px(ACCENT_STRIPE_WIDTH))
                .rounded(px(2.0))
                .bg(gpui::rgb(accent)),
        )
}

/// `row` with the leaf's click, which selects `host`'s session or opens the
/// run or subagent the leaf follows.
fn leaf_click(
    row: Stateful<Div>,
    leaf: &Leaf,
    host: &HostKey,
    _chrome: SidebarChrome,
    cx: &mut Context<RootView>,
) -> Stateful<Div> {
    let id = leaf.id.clone();
    let host = host.clone();
    let host_session = leaf.host_session.clone();
    let run_id = leaf.run_id.clone();
    // A dispatch run's id names no session: its click opens the run.
    let kind = leaf.kind;
    row.on_click(
        cx.listener(move |this, _: &ClickEvent, window, cx| match kind {
            LeafKind::Session => this.select_session_on(&host, &id, window, cx),
            LeafKind::Dispatch => this.open_dispatch_run(&host, &id, window, cx),
            // A subagent's id is its agent id: a run's subagent names
            // its run beside it, and a session's the host session it
            // runs under, either of which opens what follows it.
            LeafKind::Subagent => {
                if let Some(run_id) = &run_id {
                    this.open_run_subagent(&host, run_id, &id, window, cx);
                } else if let Some(session_id) = &host_session {
                    this.open_subagent(&host, session_id, &id, window, cx);
                }
            }
        }),
    )
}

/// The chevron after the label of a session row with rows nested under it,
/// right while they are folded, down while open; none for any other row. It
/// folds them on a click of its own, which never reaches the row.
fn session_fold(leaf: &Leaf, host: &HostKey, cx: &mut Context<RootView>) -> Option<AnyElement> {
    if leaf.kind != LeafKind::Session || leaf.nested == 0 {
        return None;
    }
    let t = theme(cx);
    let selector = format!("sidebar-session-fold-{}", leaf.id);
    let path = if leaf.collapsed {
        SIDEBAR_CHEVRON_RIGHT_ICON
    } else {
        SIDEBAR_CHEVRON_DOWN_ICON
    };
    let tip = subagents::fold_tip(leaf.collapsed, leaf.nested, leaf.nested_subagents);
    let id = leaf.id.clone();
    let host = host.clone();
    Some(
        div()
            .id(SharedString::from(selector.clone()))
            .driver_id(|| selector)
            .flex_none()
            .child(icon(path, 13.0, t.subtle))
            .tooltip(tooltip(tip.to_owned()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_session_fold(&host, &id, cx);
            }))
            .into_any_element(),
    )
}

/// The label line's start as [`label_head`] draws it, a session label's
/// Linear chip `issue` leading the label, which then shows the rest.
fn titled_head(
    leaf: &Leaf,
    key: &str,
    issue: Option<&TitleChip>,
    cx: &mut Context<RootView>,
) -> Vec<AnyElement> {
    let offset = crate::fonts::ui_text_size(cx);
    let shift = crate::fonts::ui_weight_shift(cx);
    let t = theme(cx);
    let Some(issue) = issue else {
        return label_head(offset, shift, leaf, key, &t);
    };
    let rest = Leaf {
        label: issue.rest.clone(),
        ..leaf.clone()
    };
    let mut parts = label_head(offset, shift, &rest, key, &t);
    // After the status glyph, before the label.
    parts.insert(1.min(parts.len()), leaf_issue_chip(offset, key, issue, cx));
    parts
}

/// A session label's Linear chip, tagged `leaf-<key>-issue`, as
/// [`issue_chip`] draws it.
fn leaf_issue_chip(
    offset: i8,
    key: &str,
    issue: &TitleChip,
    cx: &mut Context<RootView>,
) -> AnyElement {
    issue_chip(offset, format!("leaf-{key}-issue"), issue, cx)
}

/// A sidebar Linear title chip, tagged `name`: the identifier behind a 6 px
/// dot in its state's colour, in the leaf chips' look. Hovering it shows
/// the issue's card; a left press opens the issue and goes no further, so
/// it neither selects, drags nor folds the row under it.
fn issue_chip(
    offset: i8,
    name: String,
    issue: &TitleChip,
    cx: &mut Context<RootView>,
) -> AnyElement {
    let t = theme(cx);
    let (selector, text_tag) = (name.clone(), format!("{name}={}", issue.identifier));
    let (url, host) = (issue.open_url().to_owned(), issue.host.clone());
    let root = cx.entity().downgrade();
    chip(
        offset,
        div().id(SharedString::from(name.clone())),
        ChipSize::Row,
        &t,
    )
    .driver_id(|| selector)
    .gap(px(5.0))
    .cursor_pointer()
    .on_hover(RootView::ask_on_chip_hover(issue, cx))
    .tooltip(card_tooltip(
        name,
        root,
        issue.clone(),
        ChipSize::Row.drawn_height(offset) + px(CARD_GAP),
    ))
    .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            this.on_any_mouse_down(event, window, cx);
            cx.stop_propagation();
            this.open_issue_link(&url, &host, window, cx);
        }),
    )
    .child(issue_dot(issue.dot, &t))
    .child(div().driver_id(|| text_tag).child(issue.identifier.clone()))
    .into_any_element()
}

/// Whether the leaf's label draws dimmed: the session is idle with no
/// background work running, and its turn has been seen.
fn seen_idle(leaf: &Leaf) -> bool {
    leaf.status == SessionStatus::Idle && !leaf.background && !leaf.unseen
}

/// The label line's start: the status glyph, the label (dimmed once an
/// idle session's turn has been seen), the `!` badge or, on a session that
/// does not count as busy, its marker, and the runtime tag. `key` is the
/// leaf's [`leaf_key`].
fn label_head(offset: i8, shift: i8, leaf: &Leaf, key: &str, t: &UiTheme) -> Vec<AnyElement> {
    let seen_idle = seen_idle(leaf);
    let mut parts = vec![
        glyph_view(
            glyph(
                leaf.status,
                leaf.background,
                marker_mode(leaf.mode, leaf.agent_up),
                leaf.unseen,
                t,
            ),
            GlyphSize::Leaf,
            &format!("leaf-glyph-{key}"),
            t,
        ),
        truncating(
            &format!("leaf-{key}-label"),
            StyledText::new(leaf.label.clone()),
        )
        .flex_1()
        .text_size(ui_px_at(offset, 11.0))
        .font_weight(crate::fonts::ui_weight_at(shift, FontWeight::MEDIUM))
        .text_color(gpui::rgb(if seen_idle { t.text_2 } else { t.text }))
        .into_any_element(),
    ];
    if leaf.shows_attention() {
        parts.push(
            container_badge(offset, shift, format!("leaf-badge-{key}"), t).into_any_element(),
        );
    }
    if leaf.busy_excluded {
        parts.push(busy_excluded_marker(key, t));
    }
    if let (Some(icon), Some((_, tip))) = (&leaf.icon, leaf.runtime_tag()) {
        let id = format!("leaf-runtime-{key}");
        parts.push(
            div()
                .id(SharedString::from(id.clone()))
                .flex_none()
                .child(runtime_icon_view(icon, ui_px_at(offset, 12.0), &id, t))
                .tooltip(tooltip(tip))
                .into_any_element(),
        );
    }
    if let Some(tip) = nested_tag_tip(leaf.kind)
        && let Some((text, _)) = leaf.runtime_tag()
    {
        let id = format!("leaf-runtime-{key}");
        parts.push(
            div()
                .id(SharedString::from(id.clone()))
                .driver_id(move || id)
                .flex_none()
                .font_family(DEFAULT_FAMILY)
                .font_weight(crate::fonts::mono_weight())
                .text_size(ui_px_at(offset, TAG_TEXT_SIZE))
                .text_color(gpui::rgb(t.subtle))
                .tooltip(tooltip(tip.to_owned()))
                .child(text)
                .into_any_element(),
        );
    }
    parts
}

/// The tooltip of a nested row's runtime tag (`DS`, `SA`), which names what
/// the row is; `None` for a session, whose tag draws as its runtime icon.
fn nested_tag_tip(kind: LeafKind) -> Option<&'static str> {
    match kind {
        LeafKind::Session => None,
        LeafKind::Dispatch => Some("Dispatch run"),
        LeafKind::Subagent => Some("Subagent"),
    }
}

/// The hover text of an excluded leaf's marker.
const BUSY_EXCLUDED_TIP: &str = "Not counted as busy";
/// The marker's box and stroke, in px.
const BUSY_EXCLUDED_SIZE: f32 = 12.0;
const BUSY_EXCLUDED_STROKE: f32 = 1.2;
/// The marker's strokes in its 12 px box: a pulse line, cut where the slash
/// crosses it so the slash reads on top, then the slash.
const BUSY_EXCLUDED_STROKES: [&[(f32, f32)]; 3] = [
    &[(0.8, 6.5), (3.0, 6.5), (4.5, 3.2), (5.04, 4.79)],
    &[(6.2, 8.21), (6.6, 9.4), (8.0, 6.5), (11.2, 6.5)],
    &[(2.2, 11.0), (9.8, 1.0)],
];

/// The muted crossed-out pulse an excluded leaf wears in the `!` badge's
/// slot; `key` is the leaf's [`leaf_key`].
fn busy_excluded_marker(key: &str, t: &UiTheme) -> AnyElement {
    let selector = format!("leaf-busy-excluded-{key}");
    let t = *t;
    div()
        .id(SharedString::from(selector.clone()))
        .driver_id(|| selector)
        .flex_none()
        .size(px(BUSY_EXCLUDED_SIZE))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| paint_busy_excluded(bounds, window, &t),
            )
            .size_full(),
        )
        .tooltip(tooltip(BUSY_EXCLUDED_TIP))
        .into_any_element()
}

fn paint_busy_excluded(bounds: Bounds<Pixels>, window: &mut Window, t: &UiTheme) {
    for stroke in BUSY_EXCLUDED_STROKES {
        let mut path = PathBuilder::stroke(px(BUSY_EXCLUDED_STROKE));
        for (i, &(x, y)) in stroke.iter().enumerate() {
            let at = bounds.origin + point(px(x), px(y));
            if i == 0 {
                path.move_to(at);
            } else {
                path.line_to(at);
            }
        }
        match path.build() {
            Ok(path) => window.paint_path(path, gpui::rgb(t.subtle)),
            Err(err) => tracing::warn!("the busy-excluded marker's stroke did not build: {err:?}"),
        }
        // gpui does not expose lyon's line caps and joins; a dot of the
        // stroke's width on every point draws them round.
        for &(x, y) in stroke {
            let dot = Bounds::centered_at(
                bounds.origin + point(px(x), px(y)),
                gpui::size(px(BUSY_EXCLUDED_STROKE), px(BUSY_EXCLUDED_STROKE)),
            );
            window.paint_quad(
                gpui::fill(dot, gpui::rgb(t.subtle))
                    .corner_radii(Corners::all(px(BUSY_EXCLUDED_STROKE / 2.0))),
            );
        }
    }
}

/// A Comfortable leaf's subline, with the chips at its end when they fit
/// beside its text, else the chip row under it, where an `unbound` pill is
/// left out.
fn comfortable_lower(
    leaf: &Leaf,
    host: &HostKey,
    key: &str,
    ctx: &LeafRows<'_>,
    window: &Window,
    cx: &mut Context<RootView>,
) -> Vec<AnyElement> {
    let t = theme(cx);
    let pill = if leaf.kind == LeafKind::Session {
        ctx.pill(host, &leaf.id)
    } else {
        None
    };
    let attachable = ctx.attachable(&leaf.id);
    let texts = chip_texts(leaf, pill.as_ref());
    let fits = chips_fit(
        window,
        leaf.subline.as_deref(),
        &texts,
        ctx.subline_room,
        cx,
    );
    let (inline, below) = if fits {
        (
            leaf_chips(
                leaf,
                key,
                pill.map(|pill| PillChip {
                    pill,
                    attachable,
                    host,
                }),
                ChipSize::Subline,
                cx,
            ),
            Vec::new(),
        )
    } else {
        let pill = pill.filter(|pill| *pill != TabPill::Unbound);
        (
            Vec::new(),
            leaf_chips(
                leaf,
                key,
                pill.map(|pill| PillChip {
                    pill,
                    attachable,
                    host,
                }),
                ChipSize::Row,
                cx,
            ),
        )
    };
    let mut lower = Vec::new();
    if leaf.subline.is_some() || !inline.is_empty() {
        let selector = format!("leaf-subline-{key}");
        let text_id = format!("{selector}-label");
        lower.push(
            div()
                .driver_id(|| selector)
                .flex()
                .items_center()
                .gap(px(SUBLINE_GAP))
                .mt(px(1.0))
                .pl(px(SUBLINE_INDENT))
                .text_size(ui_px(cx, SUBLINE_TEXT_SIZE))
                .text_color(gpui::rgb(t.subtle))
                .children(leaf.subline.clone().map(|text| {
                    ellipsized_box().children(ellipsized(
                        &text_id,
                        SharedString::from(text.clone()),
                        StyledText::new(text),
                    ))
                }))
                .children(inline)
                .into_any_element(),
        );
    }
    if !below.is_empty() {
        let selector = format!("leaf-chips-{key}");
        lower.push(
            div()
                .driver_id(|| selector)
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .mt(px(3.0))
                .pl(px(SUBLINE_INDENT))
                .children(below)
                .into_any_element(),
        );
    }
    lower
}

/// An inline action's 20 px chip, outlined in `t.line_strong`.
fn action_chip(offset: i8, element: Stateful<Div>, t: &UiTheme) -> Stateful<Div> {
    element
        .flex()
        .flex_none()
        .items_center()
        .h(ui_px_at(offset, 20.0))
        .px(px(7.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(gpui::rgb(t.line_strong))
        .text_size(ui_px_at(offset, 11.0))
        .text_color(gpui::rgb(t.text))
        .cursor_pointer()
        .hover(move |style| style.bg(gpui::rgb(t.hover)))
}

/// The leaf's Resume and Dismiss, acting on `host`'s session; `key` is the
/// leaf's [`leaf_key`]. They act on the press and keep it from the row, so
/// the row's click never shows the session.
fn inline_buttons(
    leaf: &Leaf,
    host: &HostKey,
    key: &str,
    cx: &mut Context<RootView>,
) -> Vec<AnyElement> {
    let t = theme(cx);
    inline_actions(&leaf.state)
        .into_iter()
        .map(|inline| {
            let selector = format!("leaf-{}-{key}", inline.key);
            let id = leaf.id.clone();
            let host = host.clone();
            action_chip(
                crate::fonts::ui_text_size(cx),
                div()
                    .id(SharedString::from(selector.clone()))
                    .driver_id(|| selector),
                &t,
            )
            .child(inline.action.label(false, false))
            .tooltip(tooltip(inline.tip))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.choose_action(&host, &id, inline.action, window, cx);
                }),
            )
            .into_any_element()
        })
        .collect()
}

impl RootView {
    fn listed_leaf(&self, id: &str) -> Option<Leaf> {
        self.listed_leaf_and_host(id).map(|(_, leaf)| leaf)
    }

    /// The first listed leaf of session `id`, with the host of its row.
    fn listed_leaf_and_host(&self, id: &str) -> Option<(HostKey, Leaf)> {
        self.sidebar.containers().into_iter().find_map(|container| {
            let host = container.host;
            container
                .leaves
                .into_iter()
                .find(|leaf| leaf.id == id)
                .map(|leaf| (host, leaf))
        })
    }

    /// Leaf `id`'s tags as text and hover text: its runtime, then its
    /// orphan, abandoned or parked state. Empty when it is not listed.
    #[must_use]
    pub fn leaf_tags(&self, id: &str) -> Vec<(String, String)> {
        self.listed_leaf(id).map_or_default(|leaf| leaf.tags())
    }

    /// Leaf `id`'s hover text at the chosen density. `None` when it is not
    /// listed.
    #[must_use]
    pub fn leaf_hover(&self, id: &str) -> Option<String> {
        self.listed_leaf(id).map(|leaf| {
            leaf.hover(crate::subagents::row_density(
                &leaf,
                self.sidebar.leaf_density(),
                self.sidebar.subagent_rows(),
            ))
        })
    }

    /// Leaf `id`'s inline buttons: selector and hover text.
    #[must_use]
    pub fn leaf_buttons(&self, id: &str) -> Vec<(String, String)> {
        self.listed_leaf_and_host(id)
            .map_or_else(Vec::new, |(host, _)| self.leaf_buttons_on(&host, id))
    }

    /// As [`Self::leaf_buttons`], for the leaf of `host`'s session `id`.
    #[must_use]
    pub fn leaf_buttons_on(&self, host: &HostKey, id: &str) -> Vec<(String, String)> {
        let leaf = self
            .sidebar
            .containers()
            .into_iter()
            .filter(|container| &container.host == host)
            .find_map(|container| container.leaves.into_iter().find(|leaf| leaf.id == id));
        leaf.map_or_else(Vec::new, |leaf| {
            let key = leaf_key(host, id);
            inline_actions(&leaf.state)
                .into_iter()
                .map(|inline| (format!("leaf-{}-{key}", inline.key), inline.tip.to_owned()))
                .collect()
        })
    }

    /// The Detached banner's Stop all chip was clicked: the first click arms
    /// it, the second stops each leaf in `live` and disarms.
    fn click_detached_stop_all(&mut self, live: &[String], cx: &mut Context<Self>) {
        if self.detached_stop_all.click() {
            for session_id in live {
                self.send_to(
                    &self.host_of_session(session_id),
                    ClientMessage::StopSession {
                        session_id: session_id.clone(),
                        cleanup: Vec::new(),
                    },
                );
            }
        }
        cx.notify();
    }

    /// The Detached banner's Stop all label, while its chip is shown — an
    /// unfolded sidebar on the sessions panel with a live leaf: the armed
    /// text after the first click.
    #[must_use]
    pub fn detached_stop_all_label(&self) -> Option<&'static str> {
        let visible = !self.sidebar.is_collapsed()
            && self.shown_activity() == Activity::Sessions
            && detached_stop_all_shown(&self.sidebar_containers());
        visible.then_some(if self.detached_stop_all.armed() {
            DETACHED_STOP_ALL_ARMED
        } else {
            DETACHED_STOP_ALL
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ADD_HOST_REPO_TIP, AddRepoGate, BodyChild, BodyNotes, STRIPE_SLICE_GAP, body_children,
        body_rows, chip_texts, leaf_accent, row_child_index, seen_idle, shown_leaves,
        stripe_layout, tab_slices,
    };
    use crate::grid_view::ADD_REPO_TIP;
    use crate::remote_mode::Capabilities;
    use crate::sidebar::{Container, ContainerKind, HostGroup, SessionsUnderRepos};
    use crate::sidebar::{Leaf, LeafKind, LeafState};
    use crate::tabs::TabPill;
    use crate::target::HostKey;
    use crate::target::Target;
    use protocol::{AgentId, SessionChip, SessionMode, SessionStatus};
    use std::collections::HashMap;

    #[test]
    fn add_repo_is_offered_on_every_host() {
        assert_eq!(
            AddRepoGate::for_caps(Capabilities::for_target(&Target::Local)),
            AddRepoGate {
                enabled: true,
                tip: ADD_REPO_TIP,
            }
        );
        let remote = Target::tailnet("box.tail1234.ts.net", None);
        assert_eq!(
            AddRepoGate::for_caps(Capabilities::for_target(&remote)),
            AddRepoGate {
                enabled: true,
                tip: ADD_HOST_REPO_TIP,
            },
            "a remote host takes a typed path"
        );
    }

    /// A Claude leaf in `main`, tagged `orphan`, showing `chip`.
    fn leaf(chip: Option<&str>) -> Leaf {
        Leaf {
            id: "s1".to_owned(),
            kind: LeafKind::Session,
            host: HostKey::Local,
            status: SessionStatus::Idle,
            mode: SessionMode::Interactive,
            agent: Some(AgentId("claude".to_owned())),
            label: "s1".to_owned(),
            account_login: false,
            agent_up: true,
            subline: Some("main".to_owned()),
            runtime: Some("claude".to_owned()),
            icon: None,
            chips: chip
                .map(|text| SessionChip {
                    text: text.to_owned(),
                    tip: None,
                })
                .into_iter()
                .collect(),
            attention: false,
            busy_excluded: false,
            unseen: false,
            background: false,
            state: LeafState::Orphan,
            tooltip: "s1".to_owned(),
            depth: 0,
            host_session: None,
            run_id: None,
            run_status: None,
            nested: 0,
            nested_subagents: 0,
            collapsed: false,
        }
    }

    #[test]
    fn a_background_leaf_is_not_drawn_as_seen_idle() {
        let settled = leaf(None);
        assert!(seen_idle(&settled), "a seen idle leaf dims its label");
        let running = Leaf {
            background: true,
            ..leaf(None)
        };
        assert!(
            !seen_idle(&running),
            "background work is still running, so the label stays bright"
        );
        let unseen = Leaf {
            unseen: true,
            ..leaf(None)
        };
        assert!(!seen_idle(&unseen), "an unseen turn stays bright");
    }

    #[test]
    fn the_subline_measures_the_provider_chip_among_the_others() {
        assert_eq!(
            chip_texts(&leaf(Some("DeepSeek")), Some(&TabPill::Unbound)),
            ["unbound", "DeepSeek", "orphan"]
        );
        assert_eq!(
            chip_texts(&leaf(None), Some(&TabPill::Unbound)),
            ["unbound", "orphan"],
            "an Anthropic leaf has one chip less to fit"
        );
    }

    fn repo_container(host: &HostKey, id: &str) -> Container {
        Container {
            key: format!("repo:{id}"),
            id: id.to_owned(),
            kind: ContainerKind::Repo,
            plain: false,
            name: id.to_owned(),
            summary: None,
            hover: None,
            path: None,
            leaves: Vec::new(),
            attention: false,
            collapsed: false,
            host: host.clone(),
        }
    }

    fn group(host: &HostKey, collapsed: bool, ids: &[&str]) -> HostGroup {
        HostGroup {
            host: host.clone(),
            label: format!("{host:?}"),
            collapsed,
            containers: ids.iter().map(|id| repo_container(host, id)).collect(),
        }
    }

    #[test]
    fn row_child_index_matches_the_rows_sidebar_rows_builds() {
        let boxed = HostKey::Remote("box".to_owned());
        let lab = HostKey::Remote("lab".to_owned());
        let groups = [
            group(&HostKey::Local, false, &["a"]),
            group(&boxed, true, &["b"]),
            group(&lab, false, &["c", "d"]),
        ];
        let notes = BodyNotes {
            no_repos: true,
            filter_empty: true,
        };
        let host_note = |host: &HostKey| *host == lab;
        let children = body_children(notes, &[], &groups, &host_note);
        assert_eq!(
            children,
            [
                BodyChild::Note,
                BodyChild::HostHeader(0),
                BodyChild::LocalNoRepos,
                BodyChild::Container(&groups[0].containers[0]),
                BodyChild::HostHeader(1),
                BodyChild::HostHeader(2),
                BodyChild::HostNoRepos(&lab),
                BodyChild::Container(&groups[2].containers[0]),
                BodyChild::Container(&groups[2].containers[1]),
            ],
            "the filter note leads; a folded host draws only its header"
        );
        assert_eq!(
            children[1..],
            body_rows(true, &[], &groups, &host_note)[..],
            "the rows sidebar_rows draws follow the lead notes"
        );
        assert_eq!(
            row_child_index(&children, "repo:d").map(|(i, _)| i),
            Some(8)
        );
        assert_eq!(
            row_child_index(&children, "repo:b"),
            None,
            "under a folded host"
        );

        let flat = [
            repo_container(&HostKey::Local, "a"),
            repo_container(&HostKey::Local, "b"),
        ];
        let notes = BodyNotes {
            no_repos: true,
            filter_empty: false,
        };
        let children = body_children(notes, &flat, &[], &|_| false);
        assert_eq!(children.len(), 3);
        assert_eq!(
            row_child_index(&children, "repo:b").map(|(i, _)| i),
            Some(2)
        );
        let none = body_children(
            BodyNotes {
                no_repos: false,
                filter_empty: false,
            },
            &[],
            &[],
            &|_| false,
        );
        assert_eq!(none, [BodyChild::Note], "No sessions");
    }

    /// Session `s1` with run `d1` nested under it, `s1` folded when `folded`.
    fn host_and_run(folded: bool) -> Vec<Leaf> {
        let host = Leaf {
            nested: 1,
            collapsed: folded,
            ..leaf(None)
        };
        let run = Leaf {
            id: "d1".to_owned(),
            kind: LeafKind::Dispatch,
            depth: 1,
            host_session: Some("s1".to_owned()),
            ..leaf(None)
        };
        vec![host, run]
    }

    fn ids(leaves: Vec<&Leaf>) -> Vec<&str> {
        leaves.into_iter().map(|leaf| leaf.id.as_str()).collect()
    }

    /// The app accent the accent tests fall back to.
    const APP_ACCENT: u32 = 0x0000_00ff;

    /// Sessions `s1` and `s2`'s accents, and one for subagent `a1` that no
    /// row may draw.
    fn accents() -> HashMap<&'static str, u32> {
        HashMap::from([
            ("s1", 0x0011_2233),
            ("s2", 0x0044_5566),
            ("a1", 0x0099_9999),
        ])
    }

    /// Leaf `id` of `kind`, nested one level under `host` when given.
    fn nested(id: &str, kind: LeafKind, host: Option<&str>) -> Leaf {
        Leaf {
            id: id.to_owned(),
            kind,
            depth: u8::from(host.is_some()),
            host_session: host.map(str::to_owned),
            ..leaf(None)
        }
    }

    #[test]
    fn a_subagent_leaf_takes_its_parent_sessions_accent() {
        let subagent = nested("a1", LeafKind::Subagent, Some("s1"));
        assert_eq!(leaf_accent(&subagent, &accents(), APP_ACCENT), 0x0011_2233);
        let run = nested("d1", LeafKind::Dispatch, Some("s2"));
        assert_eq!(
            leaf_accent(&run, &accents(), APP_ACCENT),
            0x0044_5566,
            "a run with a parent takes its accent too"
        );
    }

    #[test]
    fn a_dispatch_run_without_a_parent_takes_the_app_accent() {
        let run = nested("d1", LeafKind::Dispatch, None);
        assert_eq!(leaf_accent(&run, &accents(), APP_ACCENT), APP_ACCENT);
        let orphan = nested("a1", LeafKind::Subagent, Some("gone"));
        assert_eq!(
            leaf_accent(&orphan, &accents(), APP_ACCENT),
            APP_ACCENT,
            "a parent with no accent falls back to the app's"
        );
    }

    #[test]
    fn a_session_leaf_keeps_its_own_accent() {
        assert_eq!(
            leaf_accent(&leaf(None), &accents(), APP_ACCENT),
            0x0011_2233
        );
    }

    #[test]
    fn a_tab_stripe_has_one_slice_per_top_level_session_in_row_order() {
        let leaves = [
            nested("s2", LeafKind::Session, None),
            nested("a1", LeafKind::Subagent, Some("s2")),
            nested("d1", LeafKind::Dispatch, Some("s2")),
            nested("d2", LeafKind::Dispatch, None),
            nested("s1", LeafKind::Session, None),
        ];
        assert_eq!(
            tab_slices(&leaves, &accents(), APP_ACCENT),
            [0x0044_5566, 0x0011_2233]
        );
    }

    #[test]
    fn an_empty_tab_has_no_slices() {
        assert_eq!(tab_slices(&[], &accents(), APP_ACCENT), Vec::<u32>::new());
    }

    #[test]
    fn a_tab_stripe_keeps_its_gap_while_every_slice_stays_three_px() {
        assert_eq!(stripe_layout(5, 24.0), (5, STRIPE_SLICE_GAP));
        assert_eq!(stripe_layout(1, 24.0), (1, STRIPE_SLICE_GAP));
        assert_eq!(
            stripe_layout(8, 40.0),
            (8, STRIPE_SLICE_GAP),
            "a two-line header's stripe is taller"
        );
        assert_eq!(stripe_layout(0, 24.0), (0, STRIPE_SLICE_GAP), "no slices");
    }

    #[test]
    fn a_tab_stripe_drops_its_gap_before_a_slice_goes_under_two_px() {
        assert_eq!(stripe_layout(6, 24.0), (6, 0.0));
        assert_eq!(stripe_layout(12, 24.0), (12, 0.0));
    }

    #[test]
    fn a_tab_stripe_draws_only_the_first_slices_that_fit_two_px() {
        assert_eq!(stripe_layout(13, 24.0), (12, 0.0));
        assert_eq!(
            stripe_layout(24, 24.0),
            (12, 0.0),
            "more slices change nothing"
        );
    }

    #[test]
    fn a_nested_run_shows_with_its_host() {
        let leaves = host_and_run(false);
        assert_eq!(ids(shown_leaves(&leaves, |_| true)), ["s1", "d1"]);
    }

    #[test]
    fn a_nested_run_hides_when_its_host_is_folded() {
        let leaves = host_and_run(true);
        assert_eq!(ids(shown_leaves(&leaves, |_| true)), ["s1"]);
    }

    #[test]
    fn a_nested_run_hides_when_the_filter_hides_its_host() {
        let leaves = host_and_run(false);
        assert_eq!(
            ids(shown_leaves(&leaves, |leaf| leaf.id != "s1")),
            Vec::<&str>::new(),
            "the run's own answer does not keep it"
        );
    }

    /// A dispatch run's leaf `id`, drawing the status `status` maps to.
    fn run_row(id: &str, status: protocol::DispatchRunStatus) -> Leaf {
        Leaf {
            id: id.to_owned(),
            kind: LeafKind::Dispatch,
            status: crate::dispatch_runs::leaf_status(status),
            ..leaf(None)
        }
    }

    /// Subagent `id`'s leaf, one of run `run_id`'s, drawing `status`.
    fn run_subagent_row(id: &str, run_id: &str, status: SessionStatus) -> Leaf {
        Leaf {
            id: id.to_owned(),
            kind: LeafKind::Subagent,
            status,
            depth: 1,
            run_id: Some(run_id.to_owned()),
            ..leaf(None)
        }
    }

    #[test]
    fn an_unhosted_runs_subagents_hide_with_their_run() {
        let leaves = [
            run_row("d1", protocol::DispatchRunStatus::Stopping),
            run_subagent_row("r1", "d1", SessionStatus::Working),
        ];
        let busy = |leaf: &Leaf| SessionsUnderRepos::Busy.shows(leaf);
        assert_eq!(
            ids(shown_leaves(&leaves, busy)),
            Vec::<&str>::new(),
            "the run's row is hidden, so its running subagent does not show alone"
        );
    }

    #[test]
    fn an_unhosted_runs_subagents_show_with_their_run() {
        let leaves = [
            run_row("d1", protocol::DispatchRunStatus::Working),
            run_subagent_row("r1", "d1", SessionStatus::Idle),
        ];
        let busy = |leaf: &Leaf| SessionsUnderRepos::Busy.shows(leaf);
        assert_eq!(
            ids(shown_leaves(&leaves, busy)),
            ["d1", "r1"],
            "the working run shows, so its finished subagent shows with it"
        );
    }

    #[test]
    fn a_nested_run_of_the_focused_session_shows_when_the_filter_hides_idle_sessions() {
        let leaves = host_and_run(false);
        // The focused session always shows; the filter alone would hide its
        // ended run.
        assert_eq!(
            ids(shown_leaves(&leaves, |leaf| leaf.id == "s1")),
            ["s1", "d1"]
        );
    }

    #[test]
    fn an_unnested_run_keeps_the_filters_answer() {
        let mut leaves = host_and_run(false);
        leaves[0].nested = 0;
        leaves[1].depth = 0;
        leaves[1].host_session = None;
        assert_eq!(ids(shown_leaves(&leaves, |leaf| leaf.id == "s1")), ["s1"]);
        assert_eq!(ids(shown_leaves(&leaves, |_| true)), ["s1", "d1"]);
    }
}
