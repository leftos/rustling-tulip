//! Terminal links on the root: the link a pane's Ctrl+click picked, checked
//! and opened through the [`Opener`](crate::open::Opener) on a background
//! thread, the confirm before a file that runs code, and the toasts that say
//! what did not open.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, Keystroke, Pixels, Point, Window, div, prelude::*,
    px,
};

use crate::file_fetch_view::OUTSIDE_FETCH_FOLDER;
use crate::link_menu::LinkMenu;
use crate::links::{LinkKind, TerminalLink, TerminalLinkCandidate};
use crate::notice_view::modal_panel;
use crate::notices::{ToastKind, ToastSpec};
use crate::open::{self, JobOutcome, LinkAction, OpenAction, OpenFailure, OpenJob, Resolution};
use crate::remote_mode::Capabilities;
use crate::run_confirm::{RunButton, RunConfirm};
use crate::session_menu::{MENU_MAX_SHARE, backdrop, dialog_button, dialog_look};
use crate::target::HostKey;
use crate::term_view::SpacedCheck;
use crate::ui_theme::theme;
use crate::viewer_text::{self, NotText, Verdict};
use crate::{RootView, file_fetch};

/// The title of every toast about a link that did not open.
pub(crate) const COULD_NOT_OPEN: &str = "Couldn't open";

/// The terminal a link was Ctrl+clicked in: the host its slot sends to,
/// and the session it shows; what the click asked a path to do; the
/// folders a path fetched from a remote host is searched in; and where the
/// click landed.
pub(crate) struct LinkSource<'a> {
    pub(crate) host: &'a HostKey,
    pub(crate) session: Option<&'a str>,
    pub(crate) action: LinkAction,
    pub(crate) folders: LinkFolders<'a>,
    /// Where a plain Ctrl+click landed, in window coordinates: a path found
    /// in several of the session's folders opens the menu that picks among
    /// them there. `None` for a click from anywhere else, which opens the
    /// first file it finds.
    pub(crate) at: Option<Point<Pixels>>,
}

/// The folders a remote host's path link is searched in: its session's
/// repos and worktrees, or a dispatch run's own folders (its worktree,
/// then its main checkout), whatever session dispatched the run.
#[derive(Debug, Clone, Copy)]
pub(crate) enum LinkFolders<'a> {
    Session,
    Run(&'a [String]),
}

impl<'a> LinkFolders<'a> {
    /// `dirs` as a run's folders when `run` and the run has any, else the
    /// session's: a run that left its host's list has no folders, and
    /// the session's route still fetches an absolute path by itself.
    pub(crate) fn of(run: bool, dirs: &'a [String]) -> Self {
        if run && !dirs.is_empty() {
            Self::Run(dirs)
        } else {
            Self::Session
        }
    }

    /// Whether these are a dispatch run's own folders.
    pub(crate) fn is_a_run(&self) -> bool {
        matches!(self, Self::Run(_))
    }
}

/// How a file opens: by `origin`'s route, and as `action` asks: in the
/// viewer when the viewer can show it, else in the external app; or
/// revealed in its folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Opening {
    pub(crate) origin: Origin,
    pub(crate) action: LinkAction,
    /// Where the click that asked landed, when it came from a terminal
    /// pane: a path found in several of the session's folders then offers
    /// the menu that picks among them.
    pub(crate) at: Option<Point<Pixels>>,
}

/// A path link on its way to the file system: the candidates to check, the
/// folders they resolve against, how it opens, and the menu a click at a
/// point opens when several files are found.
pub(crate) struct PathLink {
    pub(crate) candidates: Vec<TerminalLinkCandidate>,
    pub(crate) base_dirs: Vec<String>,
    pub(crate) opening: Opening,
    pub(crate) menu: Option<LinkMenu>,
    /// The link is a Markdown `[label](target)`, whose file may be looked up
    /// by its path's ending.
    pub(crate) markdown: bool,
}

/// What is left of a path link once its readings were checked: the path it
/// was clicked as, how it opens, and the menu a click at a point opens when
/// several files were found.
struct Checked {
    first: String,
    opening: Opening,
    menu: Option<LinkMenu>,
}

/// The toast of a file over the viewer's size cap, sent out instead.
const TOO_LARGE_FOR_VIEWER: &str = "Too large for the viewer, opened externally";

/// Where `action`'s file goes, checked off the UI thread: the probe's
/// decision, and for a file the probe sends to the viewer (so within its
/// cap) a decode of the whole file, so bytes past the probe's head that are
/// not text send it out too.
fn viewer_verdict(action: &OpenAction) -> std::io::Result<Verdict> {
    let path = action_path(action);
    let probe = viewer_text::probe_file(path)?;
    let verdict = viewer_text::decide(action, &probe);
    if !matches!(verdict, Verdict::Viewer { .. }) {
        return Ok(verdict);
    }
    let bytes = std::fs::read(path)?;
    Ok(match viewer_text::decode(&bytes) {
        Ok(_) => verdict,
        Err(not_text) => Verdict::External(Some(not_text)),
    })
}

/// `link` with the first reading of each of its spaced readings, in their
/// order, then each one's `?query`/`#fragment` cut, around its own
/// candidates: a remote pane cannot check them before the click, so the
/// host's probe tries those [`spaced_goes_first`] picks first and the rest
/// after the link's own, each group in that same order.
pub(crate) fn with_spaced_first(link: &TerminalLink) -> TerminalLink {
    let mut link = link.clone();
    let (first, after): (Vec<_>, Vec<_>) = crate::links::spaced_candidates(&link.spaced)
        .into_iter()
        .partition(|(index, _)| {
            link.spaced
                .get(*index)
                .is_some_and(|reading| spaced_goes_first(&reading.target))
        });
    let unpaired = |pairs: Vec<(usize, TerminalLinkCandidate)>| {
        pairs.into_iter().map(|(_, candidate)| candidate)
    };
    link.candidates.splice(0..0, unpaired(first));
    link.candidates.extend(unpaired(after));
    link
}

/// Whether a spaced reading whose target is `target` goes ahead of the
/// link's own candidates on a remote pane: it holds no space, or its last
/// word holds a `\` or `/`. A reading ending on a plain word may be prose,
/// so the host tries it only after the link as written.
fn spaced_goes_first(target: &str) -> bool {
    target
        .rsplit(' ')
        .next()
        .is_none_or(|word| word == target || word.contains(['\\', '/']))
}

/// The file `action` opens.
pub(crate) fn action_path(action: &OpenAction) -> &Path {
    match action {
        OpenAction::VsCode { path, .. }
        | OpenAction::DefaultApp(path)
        | OpenAction::Page { path, .. }
        | OpenAction::Heading { path, .. } => path,
    }
}

/// What happens once an open went through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Then {
    Nothing,
    /// The link asked for VS Code, which is not installed, so its file went
    /// to its default app instead: say so.
    SayVsCodeMissing,
}

/// Where an open came from, which decides the route it and its follow-ups
/// (the run confirm, the VS Code-missing fallback) take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// A link, a menu or a button: refused on a remote host unless a URL.
    Link,
    /// A file fetched from the remote host onto this PC.
    Fetched,
}

/// How an open goes: what follows it and where it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Route {
    pub(crate) then: Then,
    pub(crate) origin: Origin,
}

impl Route {
    const LINK: Self = Self {
        then: Then::Nothing,
        origin: Origin::Link,
    };
}

impl RootView {
    /// The run confirm's title and detail while it is open.
    #[must_use]
    pub fn run_confirm_text(&self) -> Option<(String, String)> {
        let confirm = self.run_confirm.as_ref()?;
        Some((confirm.title(), confirm.detail()))
    }

    /// The selector of the run confirm's focused button while it is open.
    #[must_use]
    pub fn run_confirm_focus(&self) -> Option<String> {
        let confirm = self.run_confirm.as_ref()?;
        Some(confirm.focused().selector().to_owned())
    }

    /// A pane's Ctrl+click picked `link`; a path in it resolves against
    /// `base_dirs`, the folders of the pane's session, and opens as the
    /// source's action asks: in the external app, in the viewer, or
    /// revealed in its folder. A path in a
    /// pane of a remote host is fetched from the source's folders instead
    /// (its session's repos, or a run's own folders), never opened on This
    /// PC, whether or not the window holds that host's connection.
    pub(crate) fn open_link(
        &mut self,
        link: &TerminalLink,
        base_dirs: Vec<String>,
        source: &LinkSource<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = source.host.clone();
        let opens_here = self.opens_here(&host);
        match link.kind {
            LinkKind::Url => self.open_web_link(&link.target, &host, window, cx),
            LinkKind::Issue => self.open_issue_link(&link.target, &host, window, cx),
            // A host path is not on this PC; resolving it here could open
            // a local file of the same name, so it is fetched instead.
            // The host's probe skips a spaced reading it does not find, so
            // they go first, unchecked.
            LinkKind::Path if !opens_here => {
                let link = with_spaced_first(link);
                self.fetch_path_link(&link, source, None, cx);
            }
            LinkKind::Path => {
                let candidates = link.candidates.clone();
                let opening = Opening {
                    origin: Origin::Link,
                    action: source.action,
                    at: source.at,
                };
                let menu = source
                    .at
                    .map(|at| self.pick_menu(link, &base_dirs, source, at, window));
                let path = PathLink {
                    candidates,
                    base_dirs,
                    opening,
                    menu,
                    markdown: link.markdown,
                };
                self.resolve_path(path, window, cx);
            }
        }
    }

    /// Opens web address `url` in the browser on This PC, whichever host's
    /// pane it is in; anything but an http or https address is refused with
    /// a toast.
    fn open_web_link(
        &mut self,
        url: &str,
        host: &HostKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match open::validate_http_url(url) {
            Ok(url) => {
                let job = OpenJob::Url(url.to_owned());
                self.dispatch_open(host, job, Then::Nothing, window, cx);
            }
            Err(err) => {
                tracing::warn!("refusing terminal link {url}: {err}");
                self.push_toast(
                    ToastKind::Error,
                    COULD_NOT_OPEN,
                    Some("Only http and https links open from the terminal.".to_owned()),
                    cx,
                );
            }
        }
    }

    /// Opens the Linear issue at web address `web_url`, the
    /// `https://linear.app/{workspace}/issue/{ID}` it was detected with or
    /// the issue URL as written, on This PC whichever host's pane it is in:
    /// in the Linear desktop app when its URL scheme is registered, else in
    /// the browser. An address that is no `linear.app` issue address opens in
    /// the browser as any other URL does.
    pub(crate) fn open_issue_link(
        &mut self,
        web_url: &str,
        host: &HostKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(app_url) = open::linear_app_url(web_url) else {
            self.open_web_link(web_url, host, window, cx);
            return;
        };
        let job = OpenJob::LinearIssue {
            app_url,
            web_url: web_url.to_owned(),
        };
        self.dispatch_open(host, job, Then::Nothing, window, cx);
    }

    /// Whether a link in a pane of `host` opens on This PC.
    fn opens_here(&self, host: &HostKey) -> bool {
        match self.conn_of(host) {
            Some(conn) => Capabilities::for_target(conn.target()).opens_local_files(),
            None => *host == HostKey::Local,
        }
    }

    /// Pane `slot_id` of `host` hovered a path with spaced readings: in a
    /// pane that opens files here, checks them on a background thread, as
    /// [`Self::resolve_path`] does, and widens the pane's link to the first
    /// that exists. A remote pane's readings go to its click instead.
    pub(crate) fn check_spaced_link(
        &mut self,
        slot_id: &str,
        host: &HostKey,
        check: SpacedCheck,
        cx: &mut Context<Self>,
    ) {
        if !self.opens_here(host) {
            return;
        }
        let Some(pane) = self.panes.get(slot_id).map(|slot| slot.view().downgrade()) else {
            return;
        };
        let SpacedCheck {
            key,
            origin,
            spaced,
            base_dirs,
        } = check;
        let (owners, candidates): (Vec<usize>, Vec<TerminalLinkCandidate>) =
            crate::links::spaced_candidates(&spaced).into_iter().unzip();
        let ui_dir = self.ui_dir.clone();
        let opener = Arc::clone(&self.opener);
        let found = cx.background_executor().spawn(async move {
            open::first_existing_candidate(
                &candidates,
                &base_dirs,
                ui_dir.as_deref(),
                opener.as_ref(),
            )
        });
        cx.spawn(async move |_, cx| {
            let owner = found.await.and_then(|index| owners.get(index).copied());
            let Some(widened) = owner.and_then(|index| spaced.into_iter().nth(index)) else {
                return;
            };
            // Fails only when the pane is gone, leaving no link to widen.
            pane.update(cx, |pane, cx| pane.widen_link(key, origin, widened, cx))
                .ok();
        })
        .detach();
    }

    /// The menu a click at `at` opens when the path link `link`, clicked as
    /// `source` asks, is found in several of the session's folders: its
    /// choices are filled in once the readings are checked.
    fn pick_menu(
        &self,
        link: &TerminalLink,
        base_dirs: &[String],
        source: &LinkSource<'_>,
        at: Point<Pixels>,
        window: &Window,
    ) -> LinkMenu {
        LinkMenu {
            link: link.clone(),
            base_dirs: base_dirs.to_vec(),
            session: source.session.map(str::to_owned),
            run_folders: source.folders.is_a_run(),
            host: source.host.clone(),
            follow: self.link_menu_follows(source.host, source.session),
            sync: false,
            choices: Vec::new(),
            action: source.action,
            at,
            selected: 0,
            max_height: window.viewport_size().height * MENU_MAX_SHARE,
        }
    }

    /// Checks the path's readings on a background thread, then opens the
    /// first that exists as `path` says, or the menu that picks among
    /// several when the click came with a point.
    pub(crate) fn resolve_path(
        &mut self,
        path: PathLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let PathLink {
            candidates,
            base_dirs,
            opening,
            menu,
            markdown,
        } = path;
        let first = candidates
            .first()
            .map_or_default(|candidate| candidate.path.clone());
        let choices = opening.at.is_some();
        let ui_dir = self.ui_dir.clone();
        let opener = Arc::clone(&self.opener);
        let ask = open::ResolveAs { choices, markdown };
        let resolve = cx.background_executor().spawn(async move {
            open::resolve_path_link(
                &candidates,
                &base_dirs,
                ui_dir.as_deref(),
                opener.as_ref(),
                ask,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let resolution = resolve.await;
            let checked = Checked {
                first,
                opening,
                menu,
            };
            // The menu that picks among several files sits at the click,
            // whose point is in the coordinates of the window the click was
            // in: a pop-out's draws there, not in the main window.
            if matches!(resolution, Resolution::Several(_)) && checked.menu.is_some() {
                RootView::update_in_task_window(&this, cx, |root, window, cx| {
                    root.after_resolve(resolution, checked, window, cx);
                })
                .ok();
                return;
            }
            // Fails only when the view or the main window is gone,
            // leaving nowhere to report.
            RootView::update_in_main_window(&this, cx, |root, window, cx| {
                root.after_resolve(resolution, checked, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Opens the file a link resolved to as `checked` says, or the menu that
    /// picks among several; a link from a fetched file opens only a file in
    /// the folder for fetched files.
    fn after_resolve(
        &mut self,
        resolution: Resolution,
        checked: Checked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Checked {
            first,
            opening,
            menu,
        } = checked;
        match resolution {
            Resolution::Open(action) => {
                if self.refuses_outside_the_download_folder(&action, opening, cx) {
                    return;
                }
                self.open_text_or_external(action, opening, window, cx);
            }
            Resolution::Several(actions) => {
                self.after_several(actions, opening, menu, window, cx);
            }
            Resolution::NotFound(err) => {
                tracing::warn!("no file found for link {first}: {err}");
                self.push_toast(
                    ToastKind::Error,
                    COULD_NOT_OPEN,
                    Some(format!("No file found for {first}")),
                    cx,
                );
            }
            Resolution::Refused { host } => {
                tracing::warn!(
                    "link {first} is on network host {host}, which is neither mapped nor listed"
                );
                self.push_toast_spec(
                    ToastSpec {
                        kind: ToastKind::Warning,
                        title: format!("Not opening a network path on {host}"),
                        detail: Some(
                            "Add it to unc_hosts in native-ui.json to allow it.".to_owned(),
                        ),
                        key: Some(format!("unc-refused:{}", host.to_lowercase())),
                        sticky: false,
                        actions: Vec::new(),
                    },
                    cx,
                );
            }
        }
    }

    /// `actions` open through `menu`, the pick menu the click at a point
    /// opens; without one the first file opens as a single reading does.
    fn after_several(
        &mut self,
        actions: Vec<OpenAction>,
        opening: Opening,
        menu: Option<LinkMenu>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut menu) = menu else {
            if let Some(action) = actions.into_iter().next()
                && !self.refuses_outside_the_download_folder(&action, opening, cx)
            {
                self.open_text_or_external(action, opening, window, cx);
            }
            return;
        };
        menu.choices = actions;
        menu.selected = 0;
        self.open_link_menu(menu, window, cx);
    }

    /// Whether `action`, opened as `opening` says, is refused because a
    /// fetched file's link names a file outside the download folder; says
    /// so in a toast.
    pub(crate) fn refuses_outside_the_download_folder(
        &mut self,
        action: &OpenAction,
        opening: Opening,
        cx: &mut Context<Self>,
    ) -> bool {
        if opening.origin != Origin::Fetched || self.is_fetched_copy(action_path(action)) {
            return false;
        }
        tracing::warn!(
            ?action,
            "refusing a fetched file's link outside the download folder"
        );
        self.push_toast(
            ToastKind::Error,
            COULD_NOT_OPEN,
            Some(OUTSIDE_FETCH_FOLDER.to_owned()),
            cx,
        );
        true
    }

    /// Opens `action`'s file as `opening` says: for the viewer, a text file
    /// in the viewer, checked on a background thread, and anything else by
    /// the external route; for its folder, revealed there, with no run
    /// confirm; for the default app, or from its synced folder, every file
    /// by the external route, unchecked.
    pub(crate) fn open_text_or_external(
        &mut self,
        action: OpenAction,
        opening: Opening,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let origin = opening.origin;
        match opening.action {
            LinkAction::DefaultApp | LinkAction::SyncFolderAndOpen => {
                self.open_external(action, origin, window, cx);
                return;
            }
            LinkAction::Folder => {
                let job = OpenJob::Reveal(action_path(&action).to_path_buf());
                let route = Route {
                    then: Then::Nothing,
                    origin,
                };
                self.open_by(job, route, window, cx);
                return;
            }
            LinkAction::Viewer => {}
        }
        let probed = action.clone();
        let verdict = cx
            .background_executor()
            .spawn(async move { viewer_verdict(&probed) });
        cx.spawn_in(window, async move |this, cx| {
            let verdict = verdict.await;
            // Fails only when the view or the main window is gone,
            // leaving nowhere to open.
            RootView::update_in_main_window(&this, cx, |root, window, cx| {
                root.after_probe(action, origin, verdict, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn after_probe(
        &mut self,
        action: OpenAction,
        origin: Origin,
        verdict: std::io::Result<Verdict>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let verdict = match verdict {
            Ok(verdict) => verdict,
            Err(err) => {
                tracing::warn!(?action, "could not check the file for the viewer: {err}");
                self.open_external(action, origin, window, cx);
                return;
            }
        };
        match verdict {
            Verdict::Viewer { path, target } => {
                self.open_viewer_at(&path.to_string_lossy(), target);
            }
            Verdict::External(reason) => {
                tracing::debug!(?action, ?reason, "the file opens outside the viewer");
                if reason == Some(NotText::TooLarge) {
                    self.push_toast(ToastKind::Info, TOO_LARGE_FOR_VIEWER, None, cx);
                }
                self.open_external(action, origin, window, cx);
            }
        }
    }

    /// Opens `action` the way a file from `origin` opened before the
    /// viewer: a line in VS Code, otherwise the default app.
    fn open_external(
        &mut self,
        action: OpenAction,
        origin: Origin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (origin, action) {
            (Origin::Link, OpenAction::VsCode { path, line, column }) => {
                let job = OpenJob::VsCode {
                    path,
                    line,
                    column: column.unwrap_or(1),
                };
                self.dispatch_open(&HostKey::Local, job, Then::Nothing, window, cx);
            }
            (Origin::Link, OpenAction::DefaultApp(path) | OpenAction::Heading { path, .. }) => {
                self.open_in_default_app(path, Route::LINK, window, cx);
            }
            (Origin::Link, OpenAction::Page { path, suffix }) => {
                self.open_by(OpenJob::Page { path, suffix }, Route::LINK, window, cx);
            }
            (Origin::Fetched, OpenAction::VsCode { path, line, column }) => {
                let job = file_fetch::open_job(path, Some(line), column);
                self.open_fetched_job(job, Then::Nothing, window, cx);
            }
            (Origin::Fetched, OpenAction::DefaultApp(path) | OpenAction::Heading { path, .. }) => {
                let job = file_fetch::open_job(path, None, None);
                self.open_fetched_job(job, Then::Nothing, window, cx);
            }
            (Origin::Fetched, OpenAction::Page { path, suffix }) => {
                let job = OpenJob::Page { path, suffix };
                self.open_fetched_job(job, Then::Nothing, window, cx);
            }
        }
    }

    /// Sends `path` to its default app; a file that runs code comes back
    /// from the background check unopened, and the user is asked first.
    fn open_in_default_app(
        &mut self,
        path: PathBuf,
        route: Route,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let job = OpenJob::DefaultApp {
            path,
            confirmed: false,
        };
        self.open_by(job, route, window, cx);
    }

    /// Opens `job` by the route its origin takes: a link's through the
    /// remote host's refusal, a fetched file's through the check that it
    /// is one.
    pub(crate) fn open_by(
        &mut self,
        job: OpenJob,
        route: Route,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match route.origin {
            Origin::Link => self.dispatch_open(&HostKey::Local, job, route.then, window, cx),
            Origin::Fetched => self.open_fetched_job(job, route.then, window, cx),
        }
    }

    /// A background check found that the link's file `path` runs code:
    /// opens the run confirm for it, unless the confirm or another dialog is
    /// already up, when the request is dropped and a toast says why.
    pub fn ask_to_run(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_to_run_from(path, Origin::Link, window, cx);
    }

    /// [`Self::ask_to_run`] for an open from `origin`, which the confirm's
    /// answer keeps.
    fn ask_to_run_from(
        &mut self,
        path: PathBuf,
        origin: Origin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.run_confirm.is_some() || self.modal_open() {
            tracing::info!(
                path = %path.display(),
                "terminal link runs code, but a dialog is open; not asking"
            );
            self.push_toast(
                ToastKind::Error,
                COULD_NOT_OPEN,
                Some("Another dialog is open.".to_owned()),
                cx,
            );
            return;
        }
        tracing::info!(path = %path.display(), "terminal link runs code; asking first");
        self.run_confirm = Some(RunConfirm::new(path));
        self.run_confirm_origin = origin;
        self.run_focus.focus(window, cx);
        cx.notify();
    }

    /// The exit, delete-worktree, spawn, Shell…, appearance, Settings,
    /// checkout or discard dialog, the source-control file menu, or an
    /// action-failed notice, is open.
    fn modal_open(&self) -> bool {
        self.exit.is_some()
            || self.delete_dialog.is_some()
            || self.spawn_dialog.is_some()
            || self.shell_dialog.is_some()
            || self.fetch_dialog.is_some()
            || self.appearance_editor.is_some()
            || self.changes.discard.is_some()
            || self.stash.drop.is_some()
            || self.changes.file_menu.is_some()
            || self.notices.has_modal()
    }

    /// Hands `job`, from an item on `host`, to the opener on a background
    /// thread and reports how it went. On a remote host only a URL or a
    /// Linear issue opens; any other job would open a host path on this PC,
    /// so it is refused with a toast. A terminal link's file reaches here
    /// only from a host whose files are this PC's, so it comes as This PC's.
    pub(crate) fn dispatch_open(
        &mut self,
        host: &HostKey,
        job: OpenJob,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(job, OpenJob::Url(_) | OpenJob::LinearIssue { .. })
            && let Some(reason) = self.capabilities_of(host).local_files_refusal()
        {
            tracing::warn!(?job, "refusing a local open on a remote host");
            self.push_toast(
                ToastKind::Warning,
                COULD_NOT_OPEN,
                Some(reason.to_owned()),
                cx,
            );
            return;
        }
        let route = Route {
            then,
            origin: Origin::Link,
        };
        self.run_open(job, route, window, cx);
    }

    /// Hands `job` to the opener on a background thread and reports how it
    /// went, with no check of where the connection is; its follow-ups keep
    /// `route`'s origin.
    pub(crate) fn run_open(
        &mut self,
        job: OpenJob,
        route: Route,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opener = Arc::clone(&self.opener);
        let run = {
            let job = job.clone();
            cx.background_executor()
                .spawn(async move { job.run(opener.as_ref()) })
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = run.await;
            // Fails only when the view or the main window is gone,
            // leaving nowhere to report.
            RootView::update_in_main_window(&this, cx, |root, window, cx| {
                root.after_open(job, route, result, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn after_open(
        &mut self,
        job: OpenJob,
        route: Route,
        result: Result<JobOutcome, OpenFailure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fallback = Route {
            then: Then::SayVsCodeMissing,
            origin: route.origin,
        };
        match (result, job) {
            (Ok(JobOutcome::AskFirst(path)), _) => {
                self.ask_to_run_from(path, route.origin, window, cx);
            }
            (Ok(JobOutcome::Opened), OpenJob::DefaultApp { .. })
                if route.then == Then::SayVsCodeMissing =>
            {
                self.push_toast_spec(
                    ToastSpec {
                        kind: ToastKind::Warning,
                        title: "VS Code not found".to_owned(),
                        detail: None,
                        key: None,
                        sticky: false,
                        actions: Vec::new(),
                    },
                    cx,
                );
            }
            (Ok(JobOutcome::Opened), _) => {}
            (Err(OpenFailure::VsCodeNotFound), OpenJob::VsCode { path, .. }) => {
                tracing::warn!(path = %path.display(), "VS Code not found; opening the file in its default app");
                self.open_in_default_app(path, fallback, window, cx);
            }
            (Err(OpenFailure::VsCodeNotFound), OpenJob::VsCodeFolder(paths)) => {
                let Some(first) = paths.first().cloned() else {
                    tracing::warn!("VS Code not found and the job names no folder");
                    return;
                };
                let opener = Arc::clone(&self.opener);
                let probe = cx
                    .background_executor()
                    .spawn(async move { paths.into_iter().find(|path| opener.path_exists(path)) });
                cx.spawn_in(window, async move |this, cx| {
                    let present = probe.await;
                    // Fails only when the view or the main window is gone,
                    // leaving nowhere to report.
                    RootView::update_in_main_window(&this, cx, |root, window, cx| {
                        if let Some(path) = present {
                            tracing::warn!(path = %path.display(), "VS Code not found; opening the folder in the file manager");
                            root.open_in_default_app(path, fallback, window, cx);
                        } else {
                            tracing::warn!(path = %first.display(), "VS Code not found and no folder of the job still exists");
                            root.push_toast(
                                ToastKind::Error,
                                COULD_NOT_OPEN,
                                Some(format!("{} no longer exists", first.display())),
                                cx,
                            );
                        }
                    })
                    .ok();
                })
                .detach();
            }
            (Err(OpenFailure::VsCodeNotFound), OpenJob::VsCodeWorkspace(path)) => {
                tracing::warn!(path = %path.display(), "VS Code not found; opening the workspace file in its default app");
                self.open_in_default_app(path, fallback, window, cx);
            }
            (Err(OpenFailure::VsCodeNotFound), job) => {
                tracing::warn!(?job, "VS Code not found for a job that does not use it");
            }
            (Err(OpenFailure::Failed(err)), job) => {
                tracing::warn!(?job, "opening a terminal link failed: {err}");
                self.push_toast(ToastKind::Error, COULD_NOT_OPEN, Some(err), cx);
            }
        }
    }

    fn press_run_button(&mut self, button: RunButton, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.run_confirm.take() else {
            return;
        };
        let path = confirm.path().to_path_buf();
        tracing::info!(?button, path = %path.display(), "run confirm answered");
        let route = Route {
            then: Then::Nothing,
            origin: self.run_confirm_origin,
        };
        match button {
            RunButton::Cancel => {}
            RunButton::Reveal => self.open_by(OpenJob::Reveal(path), route, window, cx),
            RunButton::Run => {
                let job = OpenJob::DefaultApp {
                    path,
                    confirmed: true,
                };
                self.open_by(job, route, window, cx);
            }
        }
        self.after_notice_closed(window, cx);
    }

    /// A key while the run confirm is open; returns whether it was.
    pub(crate) fn on_run_confirm_key(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(confirm) = &mut self.run_confirm else {
            return false;
        };
        match confirm.key(keystroke.key.as_str(), keystroke.modifiers.shift) {
            Some(button) => self.press_run_button(button, window, cx),
            None => cx.notify(),
        }
        true
    }

    /// The run confirm over a backdrop that takes every click beneath it.
    pub(crate) fn run_confirm_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = theme(cx);
        let confirm = self.run_confirm.as_ref()?;
        let buttons: Vec<AnyElement> = RunButton::ALL
            .into_iter()
            .map(|button| {
                dialog_button(
                    button.selector(),
                    button.label().to_owned(),
                    dialog_look(
                        crate::fonts::ui_text_size(cx),
                        crate::fonts::ui_weight_shift(cx),
                        button == RunButton::Run,
                        true,
                        &theme(cx),
                    ),
                    confirm.focused() == button,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.press_run_button(button, window, cx);
                }))
                .into_any_element()
            })
            .collect();
        let panel = modal_panel(
            crate::fonts::ui_text_size(cx),
            "run-confirm-panel",
            &theme(cx),
        )
        .track_focus(&self.run_focus)
        .child(
            div()
                .font_weight(crate::fonts::ui_weight(cx, FontWeight::SEMIBOLD))
                .child(confirm.title()),
        )
        .child(div().text_color(gpui::rgb(t.muted)).child(confirm.detail()))
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(6.0))
                .children(buttons),
        );
        Some(backdrop("run-confirm-dialog", panel, &theme(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::spaced_goes_first;

    #[test]
    fn a_reading_ending_on_a_path_word_goes_first() {
        assert!(spaced_goes_first(r"C:\Program Files\x.txt"));
    }

    #[test]
    fn a_reading_without_a_space_goes_first() {
        assert!(spaced_goes_first(r"C:\a\b.txt"));
    }

    #[test]
    fn a_file_name_with_spaces_goes_after() {
        assert!(!spaced_goes_first(
            r"C:\Users\lefto\Videos\SFO LCL Fam Video Draft 1 (levelled).mp4"
        ));
    }

    #[test]
    fn a_reading_ending_on_prose_goes_after() {
        assert!(!spaced_goes_first("src/main.rs:12:3 here"));
    }
}
