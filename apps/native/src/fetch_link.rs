//! A terminal path link on a remote host as the files to fetch: each reading
//! of the link's path, relative to a repo or worktree of the pane's session,
//! in the order to try them. Host paths are compared as text, since the host
//! may run another OS than this PC.

use protocol::{RepoEntry, SessionFolder, SessionMember, SessionSnapshot};

use crate::file_fetch::FetchRequest;
use crate::links::TerminalLinkCandidate;
use crate::open::LinkAction;
use crate::target::HostKey;

/// A folder on the host a fetch may name: a repo or one of its worktrees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub repo_id: String,
    pub repo_name: String,
    /// The folder as the host reports it.
    pub path: String,
}

impl From<&SessionFolder> for Root {
    fn from(folder: &SessionFolder) -> Self {
        Self {
            repo_id: folder.repo_id.clone(),
            repo_name: folder.repo_name.clone(),
            path: folder.path.clone(),
        }
    }
}

/// The folders a session's link paths may lie in: its members' worktrees in
/// member order, blanks left out; for a session with no members, the
/// registered repo holding `cwd`, the deepest one when repos nest.
#[must_use]
pub fn roots(members: &[SessionMember], cwd: Option<&str>, repos: &[RepoEntry]) -> Vec<Root> {
    if !members.is_empty() {
        return members
            .iter()
            .filter(|member| !member.worktree_path.is_empty())
            .map(|member| Root {
                repo_id: member.repo_id.clone(),
                repo_name: member.repo_name.clone(),
                path: member.worktree_path.clone(),
            })
            .collect();
    }
    let Some(cwd) = cwd.and_then(HostPath::parse) else {
        return Vec::new();
    };
    repos
        .iter()
        .filter_map(|repo| {
            let path = HostPath::parse(&repo.path)?;
            path.holds(&cwd).then_some((path.segments.len(), repo))
        })
        .max_by_key(|(depth, _)| *depth)
        .map(|(_, repo)| Root {
            repo_id: repo.id.clone(),
            repo_name: repo.name.clone(),
            path: repo.path.clone(),
        })
        .into_iter()
        .collect()
}

/// The index of the root in `roots` holding `cwd`, the deepest one when
/// roots nest; `None` when no root holds it or there is no `cwd`.
#[must_use]
pub(crate) fn root_holding(roots: &[Root], cwd: Option<&str>) -> Option<usize> {
    let cwd = HostPath::parse(cwd?)?;
    roots
        .iter()
        .enumerate()
        .filter_map(|(index, root)| {
            let path = HostPath::parse(&root.path)?;
            path.holds(&cwd).then_some((path.segments.len(), index))
        })
        .max_by_key(|(depth, index)| (*depth, std::cmp::Reverse(*index)))
        .map(|(_, index)| index)
}

/// What a typed path is against a root on the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RootStrip {
    /// A relative path, left as typed.
    NotAbsolute,
    /// An absolute path strictly below the root: the rest of it, `/`
    /// separated, with `.` and `..` resolved.
    Inside(String),
    /// An absolute path that is the root itself or not below it.
    Outside,
}

/// `text` against `root_path`: an absolute host path below the root loses
/// the root; see [`RootStrip`].
#[must_use]
pub(crate) fn strip_root(root_path: &str, text: &str) -> RootStrip {
    if split_anchor(&unify(text)).is_none() {
        return RootStrip::NotAbsolute;
    }
    let inside = HostPath::parse(root_path)
        .zip(HostPath::parse(text))
        .and_then(|(root, path)| root.relative(&path));
    match inside {
        Some(rel) => RootStrip::Inside(rel),
        None => RootStrip::Outside,
    }
}

/// The fetches from `host` to try for a link's `candidates` (longest
/// first): each candidate in turn, read with `places` and matched against
/// each of `roots`. A relative candidate is joined to `cwd` and to each of
/// `join_roots`, never to a root it may not start from; `.` and `..` are
/// resolved as text, and a path outside every root gives no reading.
#[must_use]
pub fn readings(
    host: &HostKey,
    candidates: &[TerminalLinkCandidate],
    cwd: Option<&str>,
    roots: &[Root],
    join_roots: &[Root],
) -> Vec<FetchRequest> {
    readings_with(host, candidates, cwd, (roots, join_roots), false)
}

/// [`readings`] on a host that serves any absolute path: a place no root
/// holds is read too, as its host path, in its turn among the places, so
/// the cwd's reading outside every root comes before a root-joined one.
/// A place some root holds is never read by its host path.
#[must_use]
pub fn host_path_readings(
    host: &HostKey,
    candidates: &[TerminalLinkCandidate],
    cwd: Option<&str>,
    roots: &[Root],
    join_roots: &[Root],
) -> Vec<FetchRequest> {
    readings_with(host, candidates, cwd, (roots, join_roots), true)
}

/// [`readings`], and with `serving` [`host_path_readings`]; `roots` is
/// the roots matched and the roots joined.
fn readings_with(
    host: &HostKey,
    candidates: &[TerminalLinkCandidate],
    cwd: Option<&str>,
    roots: (&[Root], &[Root]),
    serving: bool,
) -> Vec<FetchRequest> {
    let parsed = parse_roots(roots.0);
    let joining = parse_roots(roots.1);
    let cwd = cwd.and_then(HostPath::parse);
    let mut found: Vec<FetchRequest> = Vec::new();
    for candidate in candidates {
        for place in places(&candidate.path, cwd.as_ref(), &joining) {
            let mut held = false;
            for (root, root_path) in &parsed {
                let Some(rel) = root_path.relative_or_root(&place) else {
                    continue;
                };
                held = true;
                push_new(&mut found, root_reading(host, candidate, root, rel));
            }
            if serving && !held && !place.segments.is_empty() {
                push_new(&mut found, host_reading(host, candidate, place.render()));
            }
        }
    }
    found
}

/// Each of `roots` with its path parsed; a root whose path is not an
/// absolute host path is left out.
fn parse_roots(roots: &[Root]) -> Vec<(&Root, HostPath)> {
    roots
        .iter()
        .filter_map(|root| HostPath::parse(&root.path).map(|path| (root, path)))
        .collect()
}

/// The reading of `rel` under `root` for `candidate`'s line.
fn root_reading(
    host: &HostKey,
    candidate: &TerminalLinkCandidate,
    root: &Root,
    rel: String,
) -> FetchRequest {
    FetchRequest {
        host: host.clone(),
        repo_id: root.repo_id.clone(),
        repo_name: root.repo_name.clone(),
        worktree_path: Some(root.path.clone()),
        rel_path: rel,
        host_path: false,
        line: candidate.line,
        column: candidate.column,
        open_when_done: true,
        action: LinkAction::Viewer,
    }
}

/// The reading of the absolute host path `path` for `candidate`'s line.
fn host_reading(host: &HostKey, candidate: &TerminalLinkCandidate, path: String) -> FetchRequest {
    FetchRequest {
        host: host.clone(),
        repo_id: String::new(),
        repo_name: String::new(),
        worktree_path: None,
        rel_path: path,
        host_path: true,
        line: candidate.line,
        column: candidate.column,
        open_when_done: true,
        action: LinkAction::Viewer,
    }
}

/// Appends `request` to `found` unless a reading of the same path is
/// already there.
fn push_new(found: &mut Vec<FetchRequest>, request: FetchRequest) {
    let key = |r: &FetchRequest| {
        (
            r.host_path,
            r.repo_id.clone(),
            r.worktree_path.clone(),
            r.rel_path.clone(),
        )
    };
    if !found.iter().any(|other| key(other) == key(&request)) {
        found.push(request);
    }
}

/// The host-path fetches from `host` to try for a link's `candidates`
/// (longest first) that lie outside every session folder: each candidate
/// as an absolute host path, itself when absolute, else joined to `cwd`
/// (never to a root); `.` and `..` are resolved as text. A relative
/// candidate with no `cwd` gives no reading.
#[must_use]
pub fn host_readings(
    host: &HostKey,
    candidates: &[TerminalLinkCandidate],
    cwd: Option<&str>,
) -> Vec<FetchRequest> {
    let cwd = cwd.and_then(HostPath::parse);
    let mut found: Vec<FetchRequest> = Vec::new();
    for candidate in candidates {
        let place = if split_anchor(&unify(&candidate.path)).is_some() {
            HostPath::parse(&candidate.path)
        } else {
            cwd.as_ref().and_then(|cwd| cwd.join(&candidate.path))
        };
        let Some(place) = place.filter(|place| !place.segments.is_empty()) else {
            continue;
        };
        push_new(&mut found, host_reading(host, candidate, place.render()));
    }
    found
}

/// The absolute host path `text` names, `.` and `..` resolved and written
/// in its host's own separators; `None` for a relative path or one that
/// climbs above its anchor.
#[must_use]
pub(crate) fn absolute_host_path(text: &str) -> Option<String> {
    HostPath::parse(text).map(|path| path.render())
}

/// The folder holding the absolute host path `path`, in its host's own
/// separators; `None` for a relative path or a filesystem root itself.
#[must_use]
pub(crate) fn host_parent(path: &str) -> Option<String> {
    let mut parsed = HostPath::parse(path)?;
    parsed.segments.pop()?;
    Some(parsed.render())
}

/// Where the link path `path` may be on the host: itself when absolute,
/// else joined to `cwd`, then to each root.
fn places(path: &str, cwd: Option<&HostPath>, roots: &[(&Root, HostPath)]) -> Vec<HostPath> {
    if split_anchor(&unify(path)).is_some() {
        return HostPath::parse(path).into_iter().collect();
    }
    cwd.into_iter()
        .chain(roots.iter().map(|(_, root)| root))
        .filter_map(|base| base.join(path))
        .collect()
}

/// Whether the link may lie outside `roots`: the first place of some
/// candidate is held by none of them. A link inside every root it names
/// needs no question to the host.
#[must_use]
pub(crate) fn link_leaves_roots(
    candidates: &[TerminalLinkCandidate],
    cwd: Option<&str>,
    roots: &[Root],
) -> bool {
    let parsed: Vec<(&Root, HostPath)> = roots
        .iter()
        .filter_map(|root| HostPath::parse(&root.path).map(|path| (root, path)))
        .collect();
    let cwd = cwd.and_then(HostPath::parse);
    candidates.iter().any(|candidate| {
        places(&candidate.path, cwd.as_ref(), &parsed)
            .first()
            .is_some_and(|place| !parsed.iter().any(|(_, root)| root.holds(place)))
    })
}

/// An absolute host path as text: what it starts from (`C:`, `//` for a
/// network path, `/` on Unix) and its segments, `.` and `..` resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostPath {
    pub(crate) anchor: String,
    /// A Windows path, whose names compare without case.
    pub(crate) windows: bool,
    pub(crate) segments: Vec<String>,
}

impl HostPath {
    /// `text` as an absolute host path, Windows' verbatim prefix stripped
    /// and `\` read as `/`; `None` when it is relative or climbs above its
    /// anchor.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let unified = unify(text);
        let (anchor, rest) = split_anchor(&unified)?;
        let path = Self {
            anchor: anchor.to_owned(),
            windows: anchor != "/",
            segments: Vec::new(),
        };
        path.join(rest)
    }

    /// This path with the relative path `rel` appended, `.` and `..`
    /// resolved; `None` when `rel` climbs above the anchor.
    fn join(&self, rel: &str) -> Option<Self> {
        let mut segments = self.segments.clone();
        for segment in rel.split(['/', '\\']) {
            match segment {
                "" | "." => {}
                ".." => {
                    segments.pop()?;
                }
                name => segments.push(name.to_owned()),
            }
        }
        Some(Self {
            anchor: self.anchor.clone(),
            windows: self.windows,
            segments,
        })
    }

    fn same_name(&self, a: &str, b: &str) -> bool {
        if self.windows {
            a.to_lowercase() == b.to_lowercase()
        } else {
            a == b
        }
    }

    /// Whether `path` is this folder or lies below it.
    fn holds(&self, path: &Self) -> bool {
        self.windows == path.windows
            && self.same_name(&self.anchor, &path.anchor)
            && path.segments.len() >= self.segments.len()
            && self
                .segments
                .iter()
                .zip(&path.segments)
                .all(|(mine, theirs)| self.same_name(mine, theirs))
    }

    /// This path as its host writes it: `C:\a\b` for a drive, `\\srv\share\a`
    /// for a network path, `/a/b` on Unix.
    pub(crate) fn render(&self) -> String {
        match self.anchor.as_str() {
            "/" => format!("/{}", self.segments.join("/")),
            "//" => format!(r"\\{}", self.segments.join(r"\")),
            drive => format!(r"{drive}\{}", self.segments.join(r"\")),
        }
    }

    /// `path` relative to this folder, `/` separated; `None` unless it lies
    /// strictly below it.
    fn relative(&self, path: &Self) -> Option<String> {
        if !self.holds(path) {
            return None;
        }
        let below = path.segments.get(self.segments.len()..)?;
        (!below.is_empty()).then(|| below.join("/"))
    }

    /// [`Self::relative`], but `path` equal to this folder is the empty
    /// path, which names the folder itself.
    fn relative_or_root(&self, path: &Self) -> Option<String> {
        if self.holds(path) && path.segments.len() == self.segments.len() {
            return Some(String::new());
        }
        self.relative(path)
    }
}

/// `text` without Windows' verbatim prefix, `\` read as `/`.
pub(crate) fn unify(text: &str) -> String {
    crate::file_fetch::display_host_path(text).replace('\\', "/")
}

/// An absolute path's anchor (`//` for a network path, `C:` for a drive,
/// `/` on Unix) and the rest of it; `None` for a relative path.
pub(crate) fn split_anchor(unified: &str) -> Option<(&str, &str)> {
    if let Some(rest) = unified.strip_prefix("//") {
        return Some(("//", rest));
    }
    let mut chars = unified.chars();
    if chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.next() == Some(':') {
        let rest = chars.as_str();
        return (rest.is_empty() || rest.starts_with('/'))
            .then(|| unified.split_at(unified.len() - rest.len()));
    }
    unified.strip_prefix('/').map(|rest| ("/", rest))
}

/// [`readings`] for a link in a pane of `host`'s `session`.
#[must_use]
pub fn session_readings(
    host: &HostKey,
    candidates: &[TerminalLinkCandidate],
    session: &SessionSnapshot,
    repos: &[RepoEntry],
) -> Vec<FetchRequest> {
    let cwd = session.current_cwd.as_deref();
    let roots = roots(&session.members, cwd, repos);
    readings(host, candidates, cwd, &roots, &roots)
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use protocol::{RepoEntry, SessionMember};
    use serde_json::json;

    use super::{
        Root, RootStrip, host_parent, host_path_readings, host_readings, link_leaves_roots,
        readings as all_readings, root_holding, roots, strip_root,
    };
    use crate::file_fetch::FetchRequest;
    use crate::links::TerminalLinkCandidate;
    use crate::open::LinkAction;
    use crate::target::HostKey;

    /// [`all_readings`] with one list joining and matching, as a session's
    /// own folders do.
    fn readings(
        host: &HostKey,
        candidates: &[TerminalLinkCandidate],
        cwd: Option<&str>,
        roots: &[Root],
    ) -> Vec<FetchRequest> {
        all_readings(host, candidates, cwd, roots, roots)
    }

    fn candidate(path: &str, line: Option<u32>, column: Option<u32>) -> TerminalLinkCandidate {
        TerminalLinkCandidate {
            path: path.to_owned(),
            line,
            column,
            suffix: None,
        }
    }

    fn plain(path: &str) -> TerminalLinkCandidate {
        candidate(path, None, None)
    }

    fn root(repo_id: &str, path: &str) -> Root {
        Root {
            repo_id: repo_id.to_owned(),
            repo_name: format!("{repo_id}-name"),
            path: path.to_owned(),
        }
    }

    fn member(repo_id: &str, worktree_path: &str) -> SessionMember {
        SessionMember {
            repo_id: repo_id.to_owned(),
            repo_name: format!("{repo_id}-name"),
            branch: "main".to_owned(),
            worktree_path: worktree_path.to_owned(),
            start_sha: None,
        }
    }

    fn repo(id: &str, path: &str) -> RepoEntry {
        serde_json::from_value(json!({ "id": id, "name": format!("{id}-name"), "path": path }))
            .expect("a repo entry")
    }

    /// The reading of `rel` under `root`, with no line.
    fn reading(root: &Root, rel: &str) -> FetchRequest {
        FetchRequest {
            host: HostKey::Local,
            repo_id: root.repo_id.clone(),
            repo_name: root.repo_name.clone(),
            worktree_path: Some(root.path.clone()),
            rel_path: rel.to_owned(),
            host_path: false,
            line: None,
            column: None,
            open_when_done: true,
            action: LinkAction::Viewer,
        }
    }

    /// Each reading as `(repo id, worktree, rel path)`.
    fn places(readings: &[FetchRequest]) -> Vec<(String, String, String)> {
        readings
            .iter()
            .map(|r| {
                (
                    r.repo_id.clone(),
                    r.worktree_path.clone().unwrap_or_default(),
                    r.rel_path.clone(),
                )
            })
            .collect()
    }

    fn place(repo_id: &str, worktree: &str, rel: &str) -> (String, String, String) {
        (repo_id.to_owned(), worktree.to_owned(), rel.to_owned())
    }

    #[test]
    fn absolute_host_path_under_a_member_becomes_a_relative_reading() {
        let x = root("r1", "C:/wt/x");
        let found = readings(
            &HostKey::Local,
            &[candidate(r"C:\wt\x\src\a.rs", Some(12), Some(3))],
            None,
            std::slice::from_ref(&x),
        );
        let mut expected = reading(&x, "src/a.rs");
        expected.line = Some(12);
        expected.column = Some(3);
        assert_eq!(found, [expected]);
    }

    #[test]
    fn verbatim_and_case_variants_match_the_root() {
        let x = root("r1", "C:/wt/x");
        let share = root("r2", r"\\server\share\repo");
        let all = [x.clone(), share.clone()];
        assert_eq!(
            readings(&HostKey::Local, &[plain(r"\\?\c:\WT\x\a.rs")], None, &all),
            [reading(&x, "a.rs")]
        );
        assert_eq!(
            readings(
                &HostKey::Local,
                &[plain(r"\\?\UNC\SERVER\share\Repo\sub\b.rs")],
                None,
                &all
            ),
            [reading(&share, "sub/b.rs")]
        );
        assert_eq!(
            readings(
                &HostKey::Local,
                &[plain("//server/SHARE/repo/c.rs")],
                None,
                &all
            ),
            [reading(&share, "c.rs")]
        );
    }

    #[test]
    fn unix_paths_use_slashes_and_are_case_sensitive() {
        let home = root("r1", "/home/me/repo");
        let all = [home.clone()];
        assert_eq!(
            readings(
                &HostKey::Local,
                &[plain("/home/me/repo/src/a.rs")],
                None,
                &all
            ),
            [reading(&home, "src/a.rs")]
        );
        assert_eq!(
            readings(
                &HostKey::Local,
                &[plain("/Home/me/repo/src/a.rs")],
                None,
                &all
            ),
            [],
            "a Unix host path differs by case"
        );
        assert_eq!(
            readings(&HostKey::Local, &[plain("/home/me/repo")], None, &all),
            [reading(&home, "")],
            "the root itself reads as the root"
        );
        assert_eq!(
            readings(&HostKey::Local, &[plain("/home/me/repo2/a.rs")], None, &all),
            [],
            "a sibling sharing the root's prefix is not under it"
        );
    }

    #[test]
    fn a_link_to_the_root_itself_reads_as_the_root() {
        let x = root("r1", "C:/wt/x");
        let all = [x.clone()];
        let found = readings(&HostKey::Local, &[plain(r"C:\wt\x")], None, &all);
        assert_eq!(found, [reading(&x, "")], "an empty path names the root");
        assert_eq!(found[0].worktree_path.as_deref(), Some("C:/wt/x"));
        assert_eq!(
            readings(&HostKey::Local, &[plain(r"\\?\c:\WT\x\")], None, &all),
            [reading(&x, "")],
            "a verbatim, trailing-separator spelling of the root reads the same"
        );
        assert_eq!(
            strip_root("C:/wt/x", "C:/wt/x"),
            RootStrip::Outside,
            "strip_root keeps the root itself outside"
        );
    }

    #[test]
    fn relative_path_joins_cwd_then_members_in_base_dir_order() {
        let a = root("ra", "C:/wt/a");
        let b = root("rb", "C:/wt/b");
        let found = readings(
            &HostKey::Local,
            &[candidate("x.rs", Some(4), None)],
            Some(r"C:\wt\b\sub"),
            &[a, b],
        );
        assert_eq!(
            places(&found),
            [
                place("rb", "C:/wt/b", "sub/x.rs"),
                place("ra", "C:/wt/a", "x.rs"),
                place("rb", "C:/wt/b", "x.rs"),
            ]
        );
        assert!(
            found
                .iter()
                .all(|r| r.line == Some(4) && r.column.is_none()),
            "every reading keeps the candidate's line: {found:?}"
        );
    }

    #[test]
    fn a_relative_path_joins_only_the_given_roots() {
        let x = root("r1", "C:/wt/x");
        let main = root("r1", "C:/repo");
        let found = all_readings(
            &HostKey::Local,
            &[plain("src/gone.rs")],
            Some("D:/logs"),
            &[x.clone(), main],
            std::slice::from_ref(&x),
        );
        assert_eq!(
            places(&found),
            [place("r1", "C:/wt/x", "src/gone.rs")],
            "the cwd is outside both, so only the joining root is read"
        );
    }

    #[test]
    fn dot_and_parent_segments_are_normalised_and_an_escape_yields_no_reading() {
        let x = root("r1", "C:/wt/x");
        let all = [x.clone()];
        let cwd = Some("C:/wt/x");
        assert_eq!(
            readings(&HostKey::Local, &[plain("./a.rs")], cwd, &all),
            [reading(&x, "a.rs")]
        );
        assert_eq!(
            readings(&HostKey::Local, &[plain(r"sub\..\a.rs")], cwd, &all),
            [reading(&x, "a.rs")]
        );
        assert_eq!(
            readings(
                &HostKey::Local,
                &[plain("../x/b.rs")],
                Some("C:/wt/x/sub"),
                &all
            ),
            [reading(&x, "x/b.rs"), reading(&x, "b.rs")],
            "a parent segment that stays inside the root reads under it, from the cwd then the root"
        );
        assert_eq!(
            readings(&HostKey::Local, &[plain("../../outside.rs")], cwd, &all),
            []
        );
        assert_eq!(
            readings(&HostKey::Local, &[plain("C:/wt/x/../y/a.rs")], cwd, &all),
            []
        );
    }

    #[test]
    fn longest_candidate_comes_first_and_duplicates_are_dropped() {
        let x = root("r1", "C:/wt/x");
        let found = readings(
            &HostKey::Local,
            &[plain("docs/long name.md"), plain("docs/long")],
            Some("C:/wt/x"),
            &[x],
        );
        assert_eq!(
            places(&found),
            [
                place("r1", "C:/wt/x", "docs/long name.md"),
                place("r1", "C:/wt/x", "docs/long"),
            ],
            "the cwd and the member are one folder, so each candidate reads once"
        );
    }

    #[test]
    fn a_standalone_shell_falls_back_to_the_registered_repo_containing_its_cwd() {
        let repos = [
            repo("outer", "C:/repos"),
            repo("app", r"C:\repos\app"),
            repo("other", "C:/repos/other"),
        ];
        let cwd = Some("C:/repos/app/src");
        let found = roots(&[], cwd, &repos);
        assert_eq!(found, [root("app", r"C:\repos\app")], "the deepest repo");
        assert_eq!(
            places(&readings(&HostKey::Local, &[plain("main.rs")], cwd, &found)),
            [
                place("app", r"C:\repos\app", "src/main.rs"),
                place("app", r"C:\repos\app", "main.rs"),
            ]
        );
        assert_eq!(
            roots(&[], Some("C:/repos/app"), &repos),
            [root("app", r"C:\repos\app")],
            "a cwd at the repo's own folder is in it"
        );
        let members = [
            member("ra", "C:/wt/a"),
            member("rx", ""),
            member("rb", "C:/wt/b"),
        ];
        assert_eq!(
            roots(&members, cwd, &repos),
            [root("ra", "C:/wt/a"), root("rb", "C:/wt/b")],
            "a session with members reads against them, blanks left out"
        );
    }

    #[test]
    fn a_link_inside_the_roots_stays() {
        let x = root("r1", "C:/wt/x");
        let y = root("r2", "C:/wt/y");
        assert!(
            !link_leaves_roots(
                &[plain(r"C:\wt\y\docs\a.rs"), plain("b.md")],
                Some("C:/wt/x/sub"),
                &[x, y],
            ),
            "an absolute path in a root and a name under the cwd's root stay"
        );
    }

    #[test]
    fn an_absolute_path_outside_the_roots_leaves() {
        let x = root("r1", "C:/wt/x");
        assert!(link_leaves_roots(
            &[plain(r"C:\wt\s\r1\docs\a.rs")],
            None,
            std::slice::from_ref(&x),
        ));
    }

    #[test]
    fn a_relative_path_from_a_cwd_outside_the_roots_leaves() {
        let x = root("r1", "C:/wt/x");
        assert!(
            link_leaves_roots(&[plain("a.rs")], Some("C:/wt/s"), std::slice::from_ref(&x)),
            "the cwd's reading comes first and no root holds it"
        );
    }

    #[test]
    fn a_path_with_no_cwd_and_no_roots_does_not_leave() {
        assert!(
            !link_leaves_roots(&[plain("a.rs")], None, &[]),
            "a relative path with no cwd reads no place at all"
        );
    }

    #[test]
    fn no_root_gives_no_readings() {
        let repos = [repo("app", "C:/repos/app")];
        assert_eq!(roots(&[], Some("C:/elsewhere"), &repos), []);
        assert_eq!(roots(&[], None, &repos), []);
        assert_eq!(
            readings(&HostKey::Local, &[plain("C:/repos/app/a.rs")], None, &[]),
            []
        );
        assert_eq!(
            readings(&HostKey::Local, &[plain("a.rs")], Some("C:/repos/app"), &[]),
            []
        );
    }

    #[test]
    fn root_holding_picks_the_deepest_root_containing_the_cwd() {
        let all = [
            root("outer", "C:/repos"),
            root("app", r"C:\repos\app"),
            root("other", "C:/repos/other"),
        ];
        assert_eq!(root_holding(&all, Some("c:/REPOS/app/src")), Some(1));
        assert_eq!(root_holding(&all, Some("C:/repos/third")), Some(0));
        assert_eq!(
            root_holding(&all, Some(r"\\?\C:\repos\other")),
            Some(2),
            "a cwd at the root's own folder is in it"
        );
    }

    #[test]
    fn root_holding_is_none_when_no_root_holds_the_cwd() {
        let all = [root("a", "C:/wt/a"), root("home", "/home/me/repo")];
        assert_eq!(root_holding(&all, Some("C:/elsewhere")), None);
        assert_eq!(root_holding(&all, Some("/Home/me/repo")), None);
        assert_eq!(root_holding(&all, Some("relative/dir")), None);
        assert_eq!(root_holding(&all, None), None);
        assert_eq!(root_holding(&[], Some("C:/wt/a")), None);
    }

    #[test]
    fn strip_root_reports_inside_outside_and_relative() {
        assert_eq!(
            strip_root("C:/wt/x", r"\\?\c:\WT\x\src\.\a.rs"),
            RootStrip::Inside("src/a.rs".to_owned())
        );
        assert_eq!(
            strip_root("/home/me/repo", "/home/me/repo/sub/../b.rs"),
            RootStrip::Inside("b.rs".to_owned())
        );
        assert_eq!(strip_root("C:/wt/x", "C:/wt/x"), RootStrip::Outside);
        assert_eq!(strip_root("C:/wt/x", "C:/wt/y/a.rs"), RootStrip::Outside);
        assert_eq!(
            strip_root("C:/wt/x", "C:/wt/x/../y/a.rs"),
            RootStrip::Outside
        );
        assert_eq!(
            strip_root("/home/me/repo", "/Home/me/repo/a.rs"),
            RootStrip::Outside
        );
        assert_eq!(strip_root("C:/wt/x", "src/a.rs"), RootStrip::NotAbsolute);
        assert_eq!(strip_root("C:/wt/x", r"src\a.rs"), RootStrip::NotAbsolute);
    }

    /// The host paths `host_readings` gives for `candidates` from `cwd`.
    fn host_paths(candidates: &[TerminalLinkCandidate], cwd: Option<&str>) -> Vec<String> {
        host_readings(&HostKey::Local, candidates, cwd)
            .into_iter()
            .map(|request| {
                assert!(request.host_path, "every host reading is a host path");
                assert!(request.repo_id.is_empty() && request.worktree_path.is_none());
                request.rel_path
            })
            .collect()
    }

    #[test]
    fn an_absolute_link_is_its_own_host_reading() {
        assert_eq!(
            host_paths(&[candidate(r"D:\elsewhere\a.rs", Some(3), None)], None),
            [r"D:\elsewhere\a.rs"]
        );
        assert_eq!(
            host_paths(&[plain("/etc/./x/../hosts")], None),
            ["/etc/hosts"]
        );
        assert_eq!(
            host_paths(&[plain(r"\\?\UNC\srv\share\a.txt")], None),
            [r"\\srv\share\a.txt"]
        );
        let line = host_readings(
            &HostKey::Local,
            &[candidate("/a/b", Some(4), Some(2))],
            None,
        );
        assert_eq!((line[0].line, line[0].column), (Some(4), Some(2)));
    }

    #[test]
    fn a_relative_link_joins_only_the_cwd_as_a_host_reading() {
        assert_eq!(
            host_paths(&[plain("logs/run.log")], Some("D:/work")),
            [r"D:\work\logs\run.log"]
        );
        assert!(
            host_paths(&[plain("logs/run.log")], None).is_empty(),
            "no cwd, no reading"
        );
        assert!(
            host_paths(&[plain("/")], None).is_empty(),
            "a filesystem root is no file"
        );
    }

    /// Each reading [`host_path_readings`] (`serving`) or [`all_readings`]
    /// gives for `link` from `cwd`, matched against `roots` and joined to
    /// `own`, as `"repo:rel"` or `"host:path"`.
    fn sequence(
        serving: bool,
        link: &str,
        cwd: Option<&str>,
        roots: &[Root],
        own: &[Root],
    ) -> Vec<String> {
        let read = if serving {
            host_path_readings
        } else {
            all_readings
        };
        read(&HostKey::Local, &[plain(link)], cwd, roots, own)
            .into_iter()
            .map(|request| {
                if request.host_path {
                    format!("host:{}", request.rel_path)
                } else {
                    format!("{}:{}", request.repo_id, request.rel_path)
                }
            })
            .collect()
    }

    /// One row of [`host_path_readings_case_table`]: its name, whether the
    /// host serves any path, the link, the cwd, the roots matched, and the
    /// expected sequence.
    type CaseRow<'a> = (
        &'a str,
        bool,
        &'a str,
        Option<&'a str>,
        &'a [Root],
        &'a [&'a str],
    );

    #[test]
    fn host_path_readings_case_table() {
        let own = [root("r1", "C:/wt/x")];
        let listed = [root("r1", "C:/wt/x"), root("r2", "C:/wt/s/r2")];
        let rows: [CaseRow<'_>; 8] = [
            (
                "cwd outside, host_paths",
                true,
                "run.log",
                Some("D:/logs"),
                &own,
                &[r"host:D:\logs\run.log", "r1:run.log"],
            ),
            (
                "cwd outside, no host_paths",
                false,
                "run.log",
                Some("D:/logs"),
                &own,
                &["r1:run.log"],
            ),
            (
                "cwd inside, host_paths",
                true,
                "run.log",
                Some("C:/wt/x/sub"),
                &own,
                &["r1:sub/run.log", "r1:run.log"],
            ),
            (
                "cwd inside, no host_paths",
                false,
                "run.log",
                Some("C:/wt/x/sub"),
                &own,
                &["r1:sub/run.log", "r1:run.log"],
            ),
            (
                "own root, host_paths",
                true,
                "C:/wt/x/a.rs",
                None,
                &own,
                &["r1:a.rs"],
            ),
            (
                "sibling worktree, host_paths",
                true,
                r"C:\wt\s\r2\docs\n.md",
                None,
                &listed,
                &["r2:docs/n.md"],
            ),
            (
                "sibling worktree, no host_paths",
                false,
                r"C:\wt\s\r2\docs\n.md",
                None,
                &listed,
                &["r2:docs/n.md"],
            ),
            (
                "absolute outside, no host_paths",
                false,
                r"D:\elsewhere\a.rs",
                None,
                &listed,
                &[],
            ),
        ];
        for (row, serving, link, cwd, roots, expected) in rows {
            assert_eq!(sequence(serving, link, cwd, roots, &own), expected, "{row}");
        }
        assert_eq!(
            sequence(true, r"D:\elsewhere\a.rs", None, &listed, &own),
            [r"host:D:\elsewhere\a.rs"],
            "absolute outside, host_paths"
        );
    }

    #[test]
    fn host_parent_drops_the_last_segment() {
        assert_eq!(host_parent(r"D:\x\a.rs").as_deref(), Some(r"D:\x"));
        assert_eq!(host_parent(r"D:\a.rs").as_deref(), Some(r"D:\"));
        assert_eq!(host_parent("/etc/hosts").as_deref(), Some("/etc"));
        assert_eq!(host_parent("/").as_deref(), None);
        assert_eq!(host_parent("a/b").as_deref(), None);
    }
}
