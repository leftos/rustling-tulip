//! The lookup of a Markdown link's target by the ending of its path, among
//! the files of the git repos the session's folders sit in: the target is
//! relative to the Markdown file's own folder, which a pane does not know.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{Opener, Resolution, no_window, open_action, page_only_for_a_file, unc_host};
use crate::links::TerminalLinkCandidate;

/// The most files a click offers to pick among.
const CHOICE_LIMIT: usize = 20;

/// The files of the first of `base_dirs`' repos that holds a path ending as
/// one of `candidates` does, each opened as that candidate says: several of
/// them are offered to pick among when `choices` is set, else the shortest
/// path opens. `None` when no candidate has an ending or no repo holds one.
/// Network folders are passed over.
pub(super) fn by_ending(
    candidates: &[TerminalLinkCandidate],
    base_dirs: &[String],
    opener: &dyn Opener,
    choices: bool,
) -> Option<Resolution> {
    let endings: Vec<(&TerminalLinkCandidate, String)> = candidates
        .iter()
        .filter_map(|candidate| Some((candidate, ending(&candidate.path)?)))
        .collect();
    if endings.is_empty() {
        return None;
    }
    let local = base_dirs
        .iter()
        .filter(|dir| !dir.is_empty() && unc_host(dir).is_none());
    for dir in local {
        let Some((top, files)) = opener.repo_files(Path::new(dir)) else {
            continue;
        };
        for (candidate, ending) in &endings {
            let paths = ending_in(&top, &files, ending, opener);
            if !paths.is_empty() {
                return Some(settle(candidate, paths, opener, choices));
            }
        }
    }
    None
}

/// What `path` ends a repo file's path with: its parts after any leading
/// `./` and `../`, joined with `/`. `None` for an absolute path, one holding
/// another `..`, and one with nothing left.
fn ending(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    if path.starts_with('/') || path.as_bytes().get(1) == Some(&b':') {
        return None;
    }
    let parts: Vec<&str> = path
        .split('/')
        .skip_while(|part| matches!(*part, "." | ".."))
        .filter(|part| !matches!(*part, "" | "."))
        .collect();
    if parts.is_empty() || parts.contains(&"..") {
        return None;
    }
    Some(parts.join("/"))
}

/// The files under `top` among `files` that are `ending` or end in `/` plus
/// it and still exist, shortest path first, at most [`CHOICE_LIMIT`].
fn ending_in(top: &Path, files: &[String], ending: &str, opener: &dyn Opener) -> Vec<PathBuf> {
    let fold = |text: &str| {
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text.to_owned()
        }
    };
    let wanted = fold(ending);
    let below = format!("/{wanted}");
    let mut matched: Vec<&String> = files
        .iter()
        .filter(|file| {
            let file = fold(file);
            file == wanted || file.ends_with(&below)
        })
        .collect();
    matched.sort_by_key(|file| (file.chars().count(), file.as_str()));
    let mut paths: Vec<PathBuf> = Vec::new();
    for file in matched {
        match opener.existing(&top.join(file)) {
            Some(Ok(path)) if !paths.contains(&path) => paths.push(path),
            Some(Err(err)) => tracing::warn!("markdown link: {file} could not be read: {err}"),
            _ => {}
        }
        if paths.len() == CHOICE_LIMIT {
            break;
        }
    }
    paths
}

/// How the files at `paths`, at least one, open as `candidate` says.
fn settle(
    candidate: &TerminalLinkCandidate,
    paths: Vec<PathBuf>,
    opener: &dyn Opener,
    choices: bool,
) -> Resolution {
    let mut actions: Vec<_> = paths
        .into_iter()
        .map(|path| open_action(candidate, path))
        .collect();
    let resolution = if choices && actions.len() > 1 {
        Resolution::Several(actions)
    } else {
        Resolution::Open(actions.swap_remove(0))
    };
    page_only_for_a_file(resolution, |path| opener.is_file(path))
}

/// The top folder of the repo `dir` sits in and that repo's files, tracked
/// and untracked but not ignored, relative to the top.
pub(super) fn repo_files(dir: &Path) -> Option<(PathBuf, Vec<String>)> {
    let top = git(dir, &["rev-parse", "--show-toplevel"])?;
    let top = String::from_utf8_lossy(&top);
    let top = PathBuf::from(top.trim_end_matches(['\r', '\n']));
    let listed = git(
        dir,
        &[
            "ls-files",
            "-co",
            "--exclude-standard",
            "-z",
            "--full-name",
            ":/",
        ],
    )?;
    let files = listed
        .split(|&byte| byte == 0)
        .filter(|file| !file.is_empty())
        .map(|file| String::from_utf8_lossy(file).into_owned())
        .collect();
    Some((top, files))
}

/// What `git -C dir args` prints, or `None` when it failed. It takes no
/// optional lock, so a lookup never gets in the way of the session's own git.
fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::null());
    no_window(&mut command);
    match command.output() {
        Ok(output) if output.status.success() => Some(output.stdout),
        Ok(output) => {
            tracing::debug!(
                "git {args:?} in {} failed: {}",
                dir.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            );
            None
        }
        Err(err) => {
            tracing::warn!("could not run git in {}: {err}", dir.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::expect_used,
        reason = "a test fails with the message of the precondition it lost"
    )]

    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::repo_files;
    use crate::links::{TerminalLinkCandidate, detect_links};
    use crate::open::{OpenAction, OpenFailure, Opener, Resolution, ResolveAs, resolve_path_link};
    use crate::temp_dir::TempDir;

    /// An opener over one repo at [`root`] holding `files`, which alone
    /// exist, counting the times the repo was listed.
    struct Repo {
        files: Vec<String>,
        listed: AtomicUsize,
        /// The one file that exists but cannot be read.
        unreadable: Option<String>,
    }

    impl Repo {
        fn holding(files: &[&str]) -> Self {
            Self {
                files: files.iter().map(|&file| file.to_owned()).collect(),
                listed: AtomicUsize::new(0),
                unreadable: None,
            }
        }
    }

    fn root() -> PathBuf {
        PathBuf::from(if cfg!(windows) { "C:/repo" } else { "/repo" })
    }

    impl Opener for Repo {
        fn url(&self, _: &str) -> Result<(), String> {
            Err("not in these tests".to_owned())
        }

        fn scheme_registered(&self, _: &str) -> bool {
            false
        }

        fn linear_app(&self, _: &str) -> Result<(), String> {
            Err("not in these tests".to_owned())
        }

        fn vscode(&self, _: &Path, _: u32, _: u32) -> Result<(), OpenFailure> {
            Err(OpenFailure::VsCodeNotFound)
        }

        fn vscode_folder(&self, _: &[PathBuf]) -> Result<(), OpenFailure> {
            Err(OpenFailure::VsCodeNotFound)
        }

        fn vscode_workspace(&self, _: &Path) -> Result<(), OpenFailure> {
            Err(OpenFailure::VsCodeNotFound)
        }

        fn default_app(&self, _: &Path) -> Result<(), String> {
            Err("not in these tests".to_owned())
        }

        fn page(&self, _: &Path, _: &str) -> Result<(), String> {
            Err("not in these tests".to_owned())
        }

        fn reveal(&self, _: &Path) -> Result<(), String> {
            Err("not in these tests".to_owned())
        }

        fn mapped_unc_hosts(&self) -> Vec<String> {
            Vec::new()
        }

        fn is_dangerous_type(&self, _: &str) -> bool {
            false
        }

        fn existing(&self, reading: &Path) -> Option<Result<PathBuf, String>> {
            let unreadable = |file: &String| root().join(file) == reading;
            if self.unreadable.as_ref().is_some_and(unreadable) {
                return Some(Err("access is denied".to_owned()));
            }
            self.files
                .iter()
                .any(|file| root().join(file) == reading)
                .then(|| Ok(reading.to_path_buf()))
        }

        fn path_exists(&self, _: &Path) -> bool {
            true
        }

        fn is_file(&self, _: &Path) -> bool {
            true
        }

        fn repo_files(&self, _: &Path) -> Option<(PathBuf, Vec<String>)> {
            self.listed.fetch_add(1, Ordering::SeqCst);
            Some((root(), self.files.clone()))
        }
    }

    fn resolve(repo: &Repo, path: &str, markdown: bool) -> Resolution {
        let candidate = TerminalLinkCandidate {
            path: path.to_owned(),
            line: None,
            column: None,
            suffix: None,
        };
        let ask = ResolveAs {
            choices: true,
            markdown,
        };
        let dirs = [root().to_string_lossy().into_owned()];
        resolve_path_link(&[candidate], &dirs, None, repo, ask)
    }

    fn opens(file: &str) -> OpenAction {
        OpenAction::DefaultApp(root().join(file))
    }

    fn missing(path: &str) -> Resolution {
        Resolution::NotFound(format!("path does not exist: {path}"))
    }

    #[test]
    fn a_file_in_the_sessions_folder_opens_without_a_lookup() {
        let repo = Repo::holding(&["design/a.md", "docs/design/a.md"]);
        assert_eq!(
            resolve(&repo, "design/a.md", true),
            Resolution::Open(opens("design/a.md"))
        );
        assert_eq!(repo.listed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_file_is_found_by_the_ending_of_its_path() {
        let repo = Repo::holding(&["docs/design/a.md", "docs/design/ba.md", "docs/xdesign/a.md"]);
        assert_eq!(
            resolve(&repo, "design/a.md", true),
            Resolution::Open(opens("docs/design/a.md"))
        );
    }

    #[test]
    fn several_files_of_one_ending_are_offered_shortest_first() {
        let repo = Repo::holding(&["longer/design/a.md", "docs/design/a.md"]);
        assert_eq!(
            resolve(&repo, "design/a.md", true),
            Resolution::Several(vec![opens("docs/design/a.md"), opens("longer/design/a.md")])
        );
    }

    #[test]
    fn no_file_of_the_ending_is_a_missing_path() {
        let repo = Repo::holding(&["docs/design/b.md"]);
        assert_eq!(resolve(&repo, "design/a.md", true), missing("design/a.md"));
    }

    #[test]
    fn leading_parent_folders_are_dropped_from_the_ending() {
        let repo = Repo::holding(&["docs/design/a.md"]);
        assert_eq!(
            resolve(&repo, "./../../design/a.md", true),
            Resolution::Open(opens("docs/design/a.md"))
        );
    }

    #[test]
    fn a_parent_folder_inside_the_path_is_no_lookup() {
        let repo = Repo::holding(&["docs/b.md"]);
        assert_eq!(
            resolve(&repo, "a/../../b.md", true),
            missing("a/../../b.md")
        );
        assert_eq!(repo.listed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_path_that_is_no_markdown_link_is_no_lookup() {
        let repo = Repo::holding(&["docs/design/a.md"]);
        assert_eq!(resolve(&repo, "design/a.md", false), missing("design/a.md"));
        assert_eq!(repo.listed.load(Ordering::SeqCst), 0);
    }

    /// Resolves the one link of `text` as a click does.
    fn click(repo: &Repo, text: &str) -> Resolution {
        let link = detect_links(text).into_iter().next().expect("a link");
        let ask = ResolveAs {
            choices: true,
            markdown: link.markdown,
        };
        let dirs = [root().to_string_lossy().into_owned()];
        resolve_path_link(&link.candidates, &dirs, None, repo, ask)
    }

    #[test]
    fn a_hash_in_a_folder_or_file_name_is_part_of_the_name() {
        for file in ["docs/C#/notes.md", "docs/issue#12.md"] {
            let repo = Repo::holding(&[file]);
            assert_eq!(
                click(&repo, &format!("[x]({file})")),
                Resolution::Open(opens(file))
            );
        }
    }

    #[test]
    fn a_fragment_opens_the_file_without_it_with_its_suffix() {
        for (files, target) in [
            (["docs/plan.md"], "docs/plan.md#steps"),
            (["docs/design/plan.md"], "design/plan.md#steps"),
        ] {
            let repo = Repo::holding(&files);
            assert_eq!(
                click(&repo, &format!("[x]({target})")),
                Resolution::Open(OpenAction::Heading {
                    path: root().join(files[0]),
                    anchor: "steps".to_owned(),
                })
            );
        }
    }

    #[test]
    fn an_unreadable_reading_keeps_its_error_and_opens_no_other_file() {
        for target in ["design/a.md", "design/my%20a.md"] {
            let mut repo = Repo::holding(&["docs/design/a.md", "docs/design/my a.md"]);
            repo.unreadable = Some(target.to_owned());
            assert_eq!(
                click(&repo, &format!("[x]({target})")),
                Resolution::NotFound("access is denied".to_owned()),
                "{target}"
            );
            assert_eq!(repo.listed.load(Ordering::SeqCst), 0, "{target}");
        }
    }

    /// Runs `git` in `dir`.
    fn run_git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn a_repo_lists_its_files_but_the_ignored_ones_from_any_folder() {
        let dir = TempDir::new("tracked");
        let top = &dir.0;
        run_git(top, &["init", "-q"]);
        for (file, text) in [
            (".gitignore", "ignored.md\n"),
            ("docs/tracked.md", "x\n"),
            ("untracked.md", "x\n"),
            ("ignored.md", "x\n"),
        ] {
            let path = top.join(file);
            fs::create_dir_all(path.parent().expect("a parent")).expect("create the folder");
            fs::write(path, text).expect("write the file");
        }
        run_git(top, &["add", ".gitignore", "docs/tracked.md"]);
        let (found_top, mut files) =
            repo_files(&top.join("docs")).expect("the folder is in a repo");
        files.sort();
        assert_eq!(files, [".gitignore", "docs/tracked.md", "untracked.md"]);
        assert_eq!(
            found_top
                .canonicalize()
                .expect("canonicalize the listed top"),
            top.canonicalize().expect("canonicalize the repo")
        );
    }
}
