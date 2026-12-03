//! The repo of a working folder, for the costs report: the registered repo
//! whose folder holds it, else the git repo holding it, named as registered
//! or by its main checkout folder, else [`RepoName::Unmatched`].

use std::path::{Path, PathBuf};

use super::report::RepoName;
use crate::git::{FolderRepo, folder_repo};
use crate::paths::normalize_path_key;

/// The registered repos' folders, keyed as [`normalize_path_key`] gives them,
/// with each repo's name.
#[derive(Debug, Clone, Default)]
pub(crate) struct RegisteredRepos {
    folders: Vec<(String, String)>,
}

impl RegisteredRepos {
    /// The repos of the given `(folder, name)` pairs.
    pub(crate) fn new<F: AsRef<str>, N: AsRef<str>>(
        repos: impl IntoIterator<Item = (F, N)>,
    ) -> Self {
        Self {
            folders: repos
                .into_iter()
                .map(|(folder, name)| {
                    (
                        normalize_path_key(folder.as_ref()),
                        name.as_ref().to_owned(),
                    )
                })
                .filter(|(folder, _)| !folder.is_empty())
                .collect(),
        }
    }

    /// The repo `cwd` belongs to: the registered repo whose folder is the
    /// longest one holding it; else the git repo holding it, its root found
    /// through a linked worktree to the main checkout, named as registered or
    /// by that root's folder name; else unmatched. An empty `cwd` is unmatched.
    pub(crate) fn repo_of(&self, cwd: &str) -> RepoName {
        if cwd.trim().is_empty() {
            return RepoName::Unmatched;
        }
        if let Some(name) = self.holding(&normalize_path_key(cwd)) {
            return RepoName::Matched(name.to_owned());
        }
        git_root(Path::new(cwd)).map_or(RepoName::Unmatched, |root| self.named(&root))
    }

    /// The name of the registered repo whose folder is the longest holding `key`.
    fn holding(&self, key: &str) -> Option<&str> {
        self.folders
            .iter()
            .filter(|(folder, _)| {
                key.strip_prefix(folder.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\']))
            })
            .max_by_key(|(folder, _)| folder.len())
            .map(|(_, name)| name.as_str())
    }

    /// The registered repo at `root`, else `root`'s folder name.
    fn named(&self, root: &Path) -> RepoName {
        let key = normalize_path_key(&root.to_string_lossy());
        if let Some((_, name)) = self.folders.iter().find(|(folder, _)| *folder == key) {
            return RepoName::Matched(name.clone());
        }
        root.file_name().map_or(RepoName::Unmatched, |name| {
            RepoName::Matched(name.to_string_lossy().into_owned())
        })
    }
}

/// The main checkout root of the git repo holding `folder`: a linked
/// worktree's main root, the nearest enclosing root resolved the same way
/// (it holds a `.git`, so this never recurses twice), or `folder` itself
/// when it holds a `.git` folder; `None` otherwise.
fn git_root(folder: &Path) -> Option<PathBuf> {
    match folder_repo(folder) {
        FolderRepo::LinkedWorktree(root) => Some(root),
        FolderRepo::Inside(root) => git_root(&root),
        FolderRepo::Other => folder.join(".git").is_dir().then(|| folder.to_path_buf()),
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::*;
    use std::process::Command;

    /// An empty scratch folder for `test`, outside any git repo.
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rt-costs-{test}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("the scratch folder can be made");
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=costs",
                "-c",
                "user.email=costs@example.invalid",
            ])
            .args(args)
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?} failed in {}", dir.display());
    }

    /// A git repo at `dir` with one commit.
    fn repo(dir: &Path) {
        std::fs::create_dir_all(dir).expect("the repo folder can be made");
        git(dir, &["init", "-q"]);
        git(dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
    }

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    fn matched(name: &str) -> RepoName {
        RepoName::Matched(name.to_owned())
    }

    #[test]
    fn a_registered_repo_folder_maps_by_longest_prefix() {
        let root = scratch("prefix");
        let outer = root.join("outer");
        let inner = outer.join("inner");
        let repos = RegisteredRepos::new([(text(&outer), "Outer"), (text(&inner), "Inner")]);

        assert_eq!(repos.repo_of(&text(&inner.join("src"))), matched("Inner"));
        assert_eq!(repos.repo_of(&text(&inner)), matched("Inner"));
        assert_eq!(repos.repo_of(&text(&outer.join("other"))), matched("Outer"));
        assert_eq!(
            repos.repo_of(&format!("{}x", text(&outer))),
            RepoName::Unmatched,
            "a sibling whose name starts with the repo's is not in it"
        );
    }

    #[test]
    fn a_linked_worktree_maps_to_its_registered_main_repo() {
        let root = scratch("linked");
        let main = root.join("main");
        repo(&main);
        let worktree = root.join("wt.feature").join("main");
        git(
            &main,
            &["worktree", "add", "-q", "-b", "feature", &text(&worktree)],
        );
        let sub = worktree.join("src");
        std::fs::create_dir_all(&sub).expect("the worktree's subfolder can be made");
        let repos = RegisteredRepos::new([(text(&main), "Main Repo")]);

        assert_eq!(repos.repo_of(&text(&worktree)), matched("Main Repo"));
        assert_eq!(repos.repo_of(&text(&sub)), matched("Main Repo"));
    }

    #[test]
    fn an_unregistered_git_folder_maps_to_its_root_name() {
        let root = scratch("unregistered");
        let project = root.join("project");
        repo(&project);
        let sub = project.join("src");
        std::fs::create_dir_all(&sub).expect("the subfolder can be made");
        let worktree = root.join("wt.side").join("project");
        git(
            &project,
            &["worktree", "add", "-q", "-b", "side", &text(&worktree)],
        );
        let repos = RegisteredRepos::default();

        assert_eq!(repos.repo_of(&text(&sub)), matched("project"));
        assert_eq!(repos.repo_of(&text(&project)), matched("project"));
        assert_eq!(repos.repo_of(&text(&worktree)), matched("project"));
    }

    #[test]
    fn a_folder_and_its_subfolder_map_alike() {
        let folder = scratch("alike").join("checkout");
        let sub = folder.join("src");
        std::fs::create_dir_all(&sub).expect("the folders can be made");
        std::fs::write(folder.join(".git"), "gitdir: ../nowhere\n")
            .expect("the gitfile is written");
        let repos = RegisteredRepos::default();

        assert_eq!(repos.repo_of(&text(&folder)), RepoName::Unmatched);
        assert_eq!(repos.repo_of(&text(&sub)), RepoName::Unmatched);
    }

    #[test]
    fn a_non_git_folder_is_unmatched() {
        let plain = scratch("plain").join("folder");
        std::fs::create_dir_all(&plain).expect("the folder can be made");
        let repos = RegisteredRepos::new([(text(&scratch("elsewhere")), "Elsewhere")]);

        assert_eq!(repos.repo_of(&text(&plain)), RepoName::Unmatched);
    }

    #[test]
    fn an_empty_cwd_is_unmatched() {
        let repos = RegisteredRepos::new([(text(&scratch("empty")), "Somewhere")]);

        assert_eq!(repos.repo_of(""), RepoName::Unmatched);
    }
}
