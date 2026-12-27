//! The link menu in the window: a Ctrl+Shift+click or a Ctrl+right-click on a
//! path opens it at the click, its rows open the path in the default app, in
//! the viewer, in a follow tab, in its folder or from its synced folder, and
//! Up, Down, Enter, Esc and a click outside drive it.

use std::path::Path;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, Keystroke, MouseButton, MouseDownEvent, ScrollEvent, SharedString,
    Stateful, Window, WindowId, anchored, deferred, div, prelude::*,
};
use protocol::FEATURE_FILE_TAIL;

use crate::fetch_link;
use crate::file_fetch::FollowClick;
use crate::link_menu::{self, LinkMenu, RowPick};
use crate::links::{self, FollowFacts};
use crate::open::{self, LinkAction};
use crate::open_view::{LinkFolders, LinkSource, Opening, Origin, with_spaced_first};
use crate::overlay_owner::Overlay;
use crate::remote_mode::Capabilities;
use crate::session_menu::{MENU_MAX_SHARE, menu_frame, menu_item};
use crate::tabs::SessionRef;
use crate::target::HostKey;
use crate::ui_theme::theme;
use crate::{RootShape, RootView, fonts};

/// The link menu's selector.
const LINK_MENU: &str = "link-menu";

/// The absolute host path a dispatch run's `link` on `host` names: its
/// first reading joined to the first of the run's folders `dirs` that gives
/// one (itself when absolute); `None` when none does.
fn run_follow_path(host: &HostKey, link: &links::TerminalLink, dirs: &[String]) -> Option<String> {
    dirs.iter()
        .find_map(|dir| {
            fetch_link::host_readings(host, &link.candidates, Some(dir))
                .into_iter()
                .next()
        })
        .map(|reading| reading.rel_path)
}

/// A click on a file link in a chat answer: the path the link names (relative
/// paths resolve against the session's folders), its `#fragment`, and
/// whether the click asks for the link menu rather than the default app.
#[derive(Debug, Clone, Copy)]
pub struct ChatFileLink<'a> {
    pub path: &'a Path,
    pub anchor: Option<&'a str>,
    pub menu: bool,
}

/// The terminal link chat file link `link` names: its path, at the line
/// its `#L<n>` anchor names, else at its `:line:column` suffix's.
pub(crate) fn chat_link_terminal(link: &ChatFileLink<'_>) -> links::TerminalLink {
    let path = link.path.to_string_lossy();
    let (path, suffix_line, column) = links::split_line_suffix(&path);
    // An `#L<n>` anchor's line wins over a `:line:column` suffix, and
    // takes no column from it.
    let (line, column) = match link.anchor.and_then(links::anchor_line) {
        Some(line) => (Some(line), None),
        None => (suffix_line, column),
    };
    links::path_link(path, line, column)
}

impl RootView {
    /// Opens a file link clicked in session `session_id`'s chat: the link
    /// menu at the mouse when `link.menu` asks for it, else the file in its
    /// default app (VS Code at the line an `#L<n>` anchor names), as a
    /// terminal Ctrl+click opens it, so a remote host's file is fetched, or
    /// followed in a tab when it is a log.
    pub fn chat_file_link(
        &mut self,
        session_id: &str,
        link: ChatFileLink<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The chat's own host: a session id another host also lists must
        // never resolve the path against that host's folders.
        let host = self.chat.host_of(session_id);
        let Some(snapshot) = self
            .sidebar
            .sessions_of(&host)
            .iter()
            .find(|s| s.id == session_id)
        else {
            tracing::debug!(%session_id, "a chat file link of a session its host does not list; not opened");
            return;
        };
        let base_dirs = open::base_dirs(snapshot);
        let terminal = chat_link_terminal(&link);
        if link.menu {
            let follow = self.link_menu_follows(&host, Some(session_id));
            let sync = self.link_menu_syncs(&host);
            let menu = LinkMenu {
                link: terminal,
                base_dirs,
                session: Some(session_id.to_owned()),
                run_folders: false,
                host,
                follow,
                sync,
                choices: Vec::new(),
                action: LinkAction::DefaultApp,
                at: window.mouse_position(),
                selected: 0,
                max_height: window.viewport_size().height * MENU_MAX_SHARE,
            };
            self.open_link_menu(menu, window, cx);
            return;
        }
        let source = LinkSource {
            host: &host,
            session: Some(session_id),
            action: LinkAction::DefaultApp,
            folders: LinkFolders::Session,
            at: None,
        };
        if self.follow_clicked_log(&terminal, &source, None, cx) {
            return;
        }
        self.open_link(&terminal, base_dirs, &source, window, cx);
    }

    /// Whether the link menu is open, in any window.
    #[must_use]
    pub fn link_menu_open(&self) -> bool {
        self.link_menu.is_some()
    }

    /// The text of the open link menu's row tagged `id` (`link-menu-default`,
    /// `link-menu-viewer`, `link-menu-follow`, `link-menu-folder` or
    /// `link-menu-sync-open`); `None` while the menu is closed, for a row it
    /// does not offer, or for any other id.
    #[must_use]
    pub fn link_menu_row_label(&self, id: &str) -> Option<SharedString> {
        let menu = self.link_menu.as_ref()?;
        menu.rows()
            .into_iter()
            .find(|row| row.id.as_ref() == id)
            .map(|row| row.label)
    }

    /// Opens `menu` in the window the click was in, its first row
    /// highlighted and the keyboard its own; every other menu closes.
    pub(crate) fn open_link_menu(
        &mut self,
        menu: LinkMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_session_menu(window, cx);
        self.close_tab_menu(window, cx);
        self.close_more_menu(window, cx);
        self.close_empty_pane_menu(window, cx);
        self.close_pane_overflow_menu(window, cx);
        self.close_viewer_menu(window, cx);
        self.close_shell_menu(window, cx);
        self.overlays
            .opened(Overlay::LinkMenu, window.window_handle().window_id());
        self.link_menu = Some(menu);
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    /// Closes the link menu and hands the keyboard back to the terminal of
    /// the window it was open in.
    pub(crate) fn close_link_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.take_link_menu(window, cx);
    }

    /// Closes the link menu as [`Self::close_link_menu`] does and returns
    /// it, `None` when it was not open.
    fn take_link_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<LinkMenu> {
        let menu = self.link_menu.take()?;
        let owner = self.overlays.owner(Overlay::LinkMenu);
        self.hand_back_focus(owner, window, cx);
        cx.notify();
        Some(menu)
    }

    /// Closes the menu and opens what its row `index` asks: the action menu's
    /// link as that row's action says, a follow tab, or the file a pick row
    /// names.
    fn pick_link_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.take_link_menu(window, cx) else {
            return;
        };
        let Some(row) = menu.rows().get(index).cloned() else {
            return;
        };
        match row.pick {
            RowPick::Open(action) => self.open_menu_action(menu, action, window, cx),
            RowPick::Follow => self.follow_link(menu, window, cx),
            RowPick::Choice(choice) => self.open_chosen(&menu, choice, window, cx),
        }
    }

    /// Opens `menu`'s link as its row's action `action` asks, resolving the
    /// path afresh as a single click does.
    fn open_menu_action(
        &mut self,
        menu: LinkMenu,
        action: LinkAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let LinkMenu {
            link,
            base_dirs,
            session,
            run_folders,
            host,
            ..
        } = menu;
        let dirs = base_dirs.clone();
        let source = LinkSource {
            host: &host,
            session: session.as_deref(),
            action,
            folders: LinkFolders::of(run_folders, &dirs),
            at: None,
        };
        self.open_link(&link, base_dirs, &source, window, cx);
    }

    /// Opens the choice at `index` of `menu`'s files as the click that found
    /// them asked: in the viewer for a viewer click, else externally, and
    /// never outside the folder for fetched files.
    fn open_chosen(
        &mut self,
        menu: &LinkMenu,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(action) = menu.choices.get(index).cloned() else {
            return;
        };
        let opening = Opening {
            origin: Origin::Link,
            action: menu.action,
            at: None,
        };
        if self.refuses_outside_the_download_folder(&action, opening, cx) {
            return;
        }
        self.open_text_or_external(action, opening, window, cx);
    }

    /// Whether a link menu on a pane of `host` showing `session` offers
    /// "Follow in tab": the pane has a session, on a host whose daemon
    /// follows files.
    pub(crate) fn link_menu_follows(&self, host: &HostKey, session: Option<&str>) -> bool {
        session.is_some() && self.host_follows_files(host)
    }

    /// Whether `host`'s daemon follows files.
    fn host_follows_files(&self, host: &HostKey) -> bool {
        self.conn_of(host)
            .is_some_and(|conn| conn.supports(FEATURE_FILE_TAIL))
    }

    /// Whether a Ctrl+click on `link` in session `session` of `host` follows
    /// its file in a tab rather than opening it.
    pub(crate) fn link_click_follows(
        &self,
        host: &HostKey,
        session: Option<&str>,
        link: &links::TerminalLink,
    ) -> bool {
        links::click_follows(&FollowFacts {
            link,
            remote: !self.link_is_here(host),
            followable: self.logs_followable(host, session),
            desktop: self.shape == RootShape::Desktop,
        })
    }

    /// Whether `host` can follow a clicked log for `session`: it follows
    /// files, says where a link's file is, and still lists the session.
    pub(crate) fn logs_followable(&self, host: &HostKey, session: Option<&str>) -> bool {
        self.host_finds_and_follows(host)
            && session.is_some_and(|id| self.sidebar.session_on(host, id).is_some())
    }

    /// Whether `host`'s daemon follows files and answers what a path names,
    /// which a click on a log asks before it follows.
    fn host_finds_and_follows(&self, host: &HostKey) -> bool {
        self.host_follows_files(host) && self.host_sends_folders(host)
    }

    /// Whether a Ctrl+click on a log in a listed session's terminal on
    /// `host` follows it, as the terminals of that host are told for their
    /// tips.
    pub(crate) fn host_follows_logs(&self, host: &HostKey) -> bool {
        self.shape == RootShape::Desktop
            && !self.link_is_here(host)
            && self.host_finds_and_follows(host)
    }

    /// Tells `host`'s terminals whether a Ctrl+click on a log follows it, as
    /// its connection and its session list now stand.
    pub(crate) fn refresh_follows_logs(&self, host: &HostKey, cx: &mut Context<Self>) {
        let follows = self.host_follows_logs(host);
        for view in self.pane_views_on(host) {
            let listed = view
                .read(cx)
                .session_id()
                .is_some_and(|id| self.sidebar.session_on(host, id).is_some());
            view.update(cx, |pane, cx| pane.set_follows_logs(follows && listed, cx));
        }
    }

    /// Follows `link`, clicked in pane `pane` (`None` in its session's
    /// chat), in a tab when it is a log its host can follow: the host is
    /// asked for the readings a fetch would try, in its order, and the first
    /// that is a file is followed; with none, the link is fetched. A link
    /// already being looked up is asked for once. Returns whether the click
    /// was taken, leaving any other link to be opened.
    pub(crate) fn follow_clicked_log(
        &mut self,
        link: &links::TerminalLink,
        source: &LinkSource<'_>,
        pane: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.link_click_follows(source.host, source.session, link) {
            return false;
        }
        let Some(session) = source.session else {
            return false;
        };
        let click = FollowClick {
            pane: pane.map(str::to_owned),
            session: session.to_owned(),
            link: link.candidates.clone(),
        };
        if self.fetches.looks_up(source.host, &click) {
            tracing::debug!(target = %link.target, "the clicked log is already being looked up");
            return true;
        }
        self.fetch_path_link(&with_spaced_first(link), source, Some(click), cx);
        true
    }

    /// Whether the pane `click` was made in on `host` is still open: for a
    /// chat's link, any pane showing its session.
    pub(crate) fn follow_click_shown(&self, host: &HostKey, click: &FollowClick) -> bool {
        if let Some(pane) = &click.pane {
            return self.panes.contains_key(pane);
        }
        let session = SessionRef::new(host.clone(), click.session.clone());
        !self.pane_views_of(&session).is_empty()
    }

    /// Opens a follow tab of `link` in session `session` of the remote host
    /// `host`: its first reading as it stands, which that host's daemon
    /// resolves from the session's folder, or for a dispatch run's link the
    /// absolute path that reading has under the run's folders `run_dirs`.
    fn follow_remote_link(
        &mut self,
        host: &HostKey,
        session: &str,
        link: &links::TerminalLink,
        run_dirs: Option<&[String]>,
    ) {
        let Some(first) = link.candidates.first() else {
            tracing::debug!("a link without a reading follows nothing");
            return;
        };
        let resolved = run_dirs.and_then(|dirs| run_follow_path(host, link, dirs));
        self.open_follow_tab(host, session, resolved.as_deref().unwrap_or(&first.path));
    }

    /// Whether a link menu on a pane of `host` offers "Sync containing folder
    /// and open file": its links name files of another computer, whose
    /// daemon sends folders.
    pub(crate) fn link_menu_syncs(&self, host: &HostKey) -> bool {
        !self.link_is_here(host) && self.host_sends_folders(host)
    }

    /// Whether a link in a pane of `host` names a file of This PC.
    fn link_is_here(&self, host: &HostKey) -> bool {
        match self.conn_of(host) {
            Some(conn) => Capabilities::for_target(conn.target()).opens_local_files(),
            None => *host == HostKey::Local,
        }
    }

    /// Opens a follow tab of `menu`'s link, through its session's host,
    /// never by a fetch. On This PC it follows the first of the link's
    /// readings that exists, checked on a background thread, as built (a
    /// session folder joined with the link's path) and never canonicalized,
    /// so a folder reached through a link or a mapped drive keeps that
    /// spelling for the daemon's check; else the
    /// first as it stands (a follow of a missing file waits for it); on a
    /// remote host as [`Self::follow_remote_link`] does.
    fn follow_link(&mut self, menu: LinkMenu, window: &mut Window, cx: &mut Context<Self>) {
        let LinkMenu {
            link,
            base_dirs,
            session,
            run_folders,
            host,
            ..
        } = menu;
        let Some(session) = session else {
            tracing::debug!("a link menu without a session follows nothing");
            return;
        };
        if !self.link_is_here(&host) {
            let run_dirs = run_folders.then_some(base_dirs.as_slice());
            self.follow_remote_link(&host, &session, &link, run_dirs);
            return;
        }
        let Some(first) = link.candidates.first().map(|reading| reading.path.clone()) else {
            tracing::debug!("a link without a reading follows nothing");
            return;
        };
        let candidates = link.candidates;
        let ui_dir = self.ui_dir.clone();
        let opener = Arc::clone(&self.opener);
        let resolve = cx.background_executor().spawn(async move {
            open::first_existing_reading(
                &candidates,
                &base_dirs,
                ui_dir.as_deref(),
                opener.as_ref(),
            )
            .map(|reading| reading.to_string_lossy().into_owned())
        });
        cx.spawn_in(window, async move |this, cx| {
            let path = resolve.await.unwrap_or(first);
            // Fails only when the view or the main window is gone, leaving
            // no layout to open the tab in.
            RootView::update_in_main_window(&this, cx, |root, _, _| {
                root.open_follow_tab(&host, &session, &path);
            })
            .ok();
        })
        .detach();
    }

    /// The keys an open link menu takes while it holds the keyboard: Up and
    /// Down move the highlight, held to the rows, and Enter picks the
    /// highlighted row. `false` for any other key, with no link menu open,
    /// while the menu does not hold the keyboard, or while it draws in
    /// another window than the one the key arrived in.
    pub(crate) fn on_link_menu_key(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.menu_focus.is_focused(window)
            || !self
                .overlays
                .shows(Overlay::LinkMenu, window.window_handle().window_id())
        {
            return false;
        }
        let Some(menu) = self.link_menu.as_mut() else {
            return false;
        };
        let delta = match ks.key.as_str() {
            "up" => -1,
            "down" => 1,
            "enter" => {
                let index = menu.selected;
                self.pick_link_row(index, window, cx);
                return true;
            }
            _ => return false,
        };
        menu.selected = link_menu::moved(menu.selected, delta, menu.rows().len());
        cx.notify();
        true
    }

    /// The open link menu over a layer that keeps a click outside it from
    /// reaching what lies beneath. The layer takes the wheel too, so a
    /// scroll anywhere, which would move the menu's link, closes it. Only
    /// window `here`, the one it opened in, draws it.
    pub(crate) fn link_menu_layer(
        &self,
        here: WindowId,
        cx: &mut Context<Self>,
    ) -> Option<[AnyElement; 2]> {
        if !self.overlays.shows(Overlay::LinkMenu, here) {
            return None;
        }
        let menu = self.link_menu.as_ref()?;
        let backdrop = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_scroll(cx.listener(|this, _: &ScrollEvent, window, cx| {
                this.close_link_menu(window, cx);
            }));
        let panel = anchored()
            .position(menu.at)
            .snap_to_window()
            .child(self.link_menu_panel(menu, cx));
        Some([
            backdrop.into_any_element(),
            deferred(panel).with_priority(1).into_any_element(),
        ])
    }

    /// The menu's card: its rows, the highlighted one drawn as hovered; a
    /// press on a row picks it.
    fn link_menu_panel(&self, menu: &LinkMenu, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = theme(cx);
        let frame = menu_frame(
            fonts::ui_text_size(cx),
            LINK_MENU,
            &self.menu_focus,
            menu.max_height,
            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                this.close_link_menu(window, cx);
                cx.stop_propagation();
            }),
            &t,
        );
        let rows: Vec<AnyElement> = menu
            .rows()
            .into_iter()
            .enumerate()
            .map(|(index, row)| {
                menu_item(row.id.as_ref(), row.label.clone(), false, &t)
                    .when(index == menu.selected, |item| {
                        item.bg(gpui::rgb(t.popover_hover))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.pick_link_row(index, window, cx);
                        }),
                    )
                    .into_any_element()
            })
            .collect();
        frame.children(rows)
    }
}
