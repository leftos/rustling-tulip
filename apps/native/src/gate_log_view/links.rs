//! What a gate log tab's lines link and how a click opens it: the paths and
//! web addresses a tool card's Result links, a path read from the folder the
//! run was started in and the ones above it, on the run's host.

use std::ops::Range;
use std::path::Path;

use gpui::{Context, Div, HighlightStyle, StyledText, Window, div, prelude::*, px};
use protocol::GateLogLine;

use crate::RootView;
use crate::ellipsis::truncating;
use crate::gate_log::{
    WordTone, copy_folders, copy_name, copy_reads, folders, opened_path, status_word,
};
use crate::gates::RunKey;
use crate::link_menu::LinkMenu;
use crate::link_menu_view::{ChatFileLink, chat_link_terminal};
use crate::links::TerminalLink;
use crate::md_blocks::LinkTarget;
use crate::open::LinkAction;
use crate::open_view::{LinkFolders, LinkSource};
use crate::session_menu::MENU_MAX_SHARE;
use crate::target::HostKey;
use crate::tool_links::{SourceKind, ToolLinks};
use crate::ui_theme::UiTheme;
use crate::viewer_find::{Tint, merge_segments};
use crate::viewer_md_view::{LinkRoute, clickable_links, link_highlight};

/// The links of a line: the bytes each covers, and what it opens.
pub(super) type LineLinks = Vec<(Range<usize>, LinkTarget)>;

/// A stretch of a line, and how it is drawn.
type Mark = (Range<usize>, HighlightStyle);

/// What a line shows besides its text and its status word.
pub(super) struct LineMarks {
    pub(super) links: LineLinks,
    /// The places find tints, in order, and the tint.
    pub(super) places: Vec<Range<usize>>,
    pub(super) tint: u32,
}

/// Whether `target` is a link in a log of a run whose folder is known or not,
/// as `foldered` says. A file's path stays as printed, which says the folders a
/// click reads it from.
fn is_link(target: &LinkTarget, foldered: bool) -> bool {
    match target {
        LinkTarget::File { path, .. } => opened_path(&path.to_string_lossy(), foldered).is_some(),
        _ => LinkRoute::GateLog.follows(target),
    }
}

/// The links of `line`, read once through `found`; `foldered` says whether the
/// run's folder is known.
pub(super) fn line_links(found: &ToolLinks, line: &GateLogLine, foldered: bool) -> LineLinks {
    found
        .find(&line.text, SourceKind::Plain)
        .iter()
        .filter(|(_, target)| is_link(target, foldered))
        .cloned()
        .collect()
}

/// The stretches of `line` drawn apart, in order: its links, and its status
/// word where no link covers any of it.
fn highlights(line: &GateLogLine, links: &LineLinks, t: &UiTheme) -> Vec<Mark> {
    let free = |word: &Range<usize>| {
        !links
            .iter()
            .any(|(link, _)| link.start < word.end && word.start < link.end)
    };
    let word = status_word(line).filter(|(at, _)| free(at));
    let word = word.map(|(at, tone)| {
        let color = match tone {
            WordTone::Good => t.waiting,
            WordTone::Bad => t.danger,
            WordTone::Warning => t.ochre,
        };
        (at, HighlightStyle::color(gpui::rgb(color).into()))
    });
    let linked = links.iter().map(|(at, target)| {
        let style = link_highlight(target, LinkRoute::GateLog, t);
        (at.clone(), style)
    });
    let mut marks: Vec<_> = word.into_iter().chain(linked).collect();
    marks.sort_by_key(|(at, _)| at.start);
    marks
}

/// `marks`, in order along a line of `len` bytes, with the background `tint`
/// over `places`: a stretch of both keeps its own colours on it.
fn tinted(len: usize, marks: Vec<Mark>, places: &[Range<usize>], tint: u32) -> Vec<Mark> {
    if places.is_empty() {
        return marks;
    }
    let spans: Vec<(Range<usize>, usize)> = marks
        .iter()
        .enumerate()
        .map(|(index, (at, _))| (at.clone(), index))
        .collect();
    let apart = merge_segments(len, &spans, places, None).into_iter();
    apart
        .filter(|part| part.syntax.is_some() || part.tint != Tint::None)
        .map(|part| {
            let mark = part.syntax.and_then(|index| marks.get(index));
            let mut style = mark.map_or_default(|(_, style)| *style);
            if part.tint != Tint::None {
                style.background_color = Some(gpui::rgba(tint).into());
            }
            (part.range, style)
        })
        .collect()
}

/// `line`'s text on one line that ends in `…` where its parent is narrower,
/// its status word in its own colour, its links opening on a click and the
/// places find tints on their tint, as `marks` has them; drawn as `name`, in
/// tab `tab_id`.
pub(super) fn line_text(
    name: &str,
    tab_id: &str,
    line: &GateLogLine,
    marks: LineMarks,
    t: &UiTheme,
) -> Div {
    let links = marks.links;
    let apart = highlights(line, &links, t);
    let apart = tinted(line.text.len(), apart, &marks.places, marks.tint);
    let styled = StyledText::new(line.text.clone()).with_highlights(apart);
    if links.is_empty() {
        return truncating(name, styled);
    }
    // The box [`truncating`] makes, which takes a text alone.
    div()
        .min_w(px(0.0))
        .overflow_hidden()
        .text_ellipsis()
        .line_clamp(1)
        .child(clickable_links(
            styled,
            links,
            tab_id,
            LinkRoute::GateLog,
            None,
        ))
}

impl RootView {
    /// The folders a relative path in the log of gate run `key` of `host` is
    /// read from, nearest first; none while nothing says where it was started.
    /// A builder's path, whose top folder is `copy`, is read from fewer
    /// ([`copy_folders`]).
    pub(super) fn gate_run_folders(
        &self,
        host: &HostKey,
        key: RunKey,
        copy: Option<&str>,
    ) -> Vec<String> {
        let cwd = self.gate_run_says(host, key, |claim| claim.cwd.clone(), |run| run.cwd.clone());
        cwd.map_or_default(|cwd| match copy {
            Some(name) => copy_folders(&cwd, name),
            None => folders(&cwd),
        })
    }

    /// Whether gate log tab `tab_id` has a folder to read relative paths from.
    pub(super) fn gate_log_foldered(&self, tab_id: &str) -> bool {
        self.gate_run_of(tab_id)
            .is_some_and(|(host, key)| !self.gate_run_folders(&host, key, None).is_empty())
    }

    /// The stretches gate log tab `tab_id` draws apart in line `number`, in
    /// order: its status word and its links.
    #[must_use]
    pub fn gate_log_marks(&self, tab_id: &str, number: u64) -> Vec<String> {
        let line = self
            .gate_logs
            .tab(tab_id)
            .and_then(|view| view.line(number));
        let Some(line) = line else {
            return Vec::new();
        };
        let foldered = self.gate_log_foldered(tab_id);
        let links = line_links(&self.chat.tool_links, line, foldered);
        highlights(line, &links, &UiTheme::CONTRAST)
            .into_iter()
            .filter_map(|(at, _)| line.text.get(at).map(str::to_owned))
            .collect()
    }

    /// Opens file link `link`, clicked in gate log tab `tab_id`, on the run's
    /// host as a dispatch run's is, from the run's folders: its link menu at
    /// the mouse when `link.menu` asks for it, else the file in its default
    /// app, fetched first from another computer.
    pub(crate) fn gate_log_file_link(
        &mut self,
        tab_id: &str,
        link: ChatFileLink<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((host, key)) = self.gate_run_of(tab_id) else {
            tracing::debug!(%tab_id, "a file link of a gone gate log tab; not opened");
            return;
        };
        let printed = link.path.to_string_lossy();
        let copy = copy_name(&printed);
        let base_dirs = self.gate_run_folders(&host, key, copy.as_deref());
        let Some(opened) = opened_path(&printed, !base_dirs.is_empty()) else {
            tracing::debug!(%tab_id, %printed, "a gate log link with no folder to read it from; not opened");
            return;
        };
        let base_dirs = if copy.is_some() {
            copy_reads(base_dirs, &opened)
        } else {
            base_dirs
        };
        let terminal = chat_link_terminal(&ChatFileLink {
            path: Path::new(&opened),
            ..link
        });
        if link.menu {
            let menu = self.gate_log_link_menu(host, terminal, base_dirs, window);
            self.open_link_menu(menu, window, cx);
            return;
        }
        let dirs = base_dirs.clone();
        let source = LinkSource {
            host: &host,
            session: None,
            action: LinkAction::DefaultApp,
            folders: LinkFolders::of(true, &dirs),
            at: None,
        };
        if !self.follow_clicked_log(&terminal, &source, None, cx) {
            self.open_link(&terminal, base_dirs, &source, window, cx);
        }
    }

    /// The link menu of `link` in a log of a run on `host` with the folders
    /// `base_dirs`, at the mouse in `window`.
    fn gate_log_link_menu(
        &self,
        host: HostKey,
        link: TerminalLink,
        base_dirs: Vec<String>,
        window: &Window,
    ) -> LinkMenu {
        LinkMenu {
            link,
            base_dirs,
            session: None,
            run_folders: true,
            follow: self.link_menu_follows(&host, None),
            sync: self.link_menu_syncs(&host),
            host,
            choices: Vec::new(),
            action: LinkAction::DefaultApp,
            at: window.mouse_position(),
            selected: 0,
            max_height: window.viewport_size().height * MENU_MAX_SHARE,
        }
    }
}
