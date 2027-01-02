//! Where the paths a gate log prints lie on the run's host: the folders a
//! relative one is read from, and a path of a builder's copy of the repo read
//! as the repo's own.

use crate::fetch_link::{HostPath, split_anchor, unify};
use crate::links;

/// How many digits end the name of a builder's copy of a folder.
const HASH_DIGITS: usize = 8;

/// The folders a relative path in a run's log is read from: `cwd`, the folder
/// the run was started in, then each one above it, nearest first. A drive's
/// root, a share's and `/` are left out.
pub(crate) fn folders(cwd: &str) -> Vec<String> {
    let Some(mut folder) = HostPath::parse(cwd) else {
        return Vec::new();
    };
    // A network path's server and share are its first two names.
    let root = if folder.anchor == "//" { 2 } else { 0 };
    let mut found = Vec::new();
    while folder.segments.len() > root {
        found.push(folder.render());
        folder.segments.pop();
    }
    found
}

/// The folder's name a builder's copy stands for in `path`, as a log prints
/// it; none for a path outside one.
pub(crate) fn copy_name(path: &str) -> Option<String> {
    printed_in_copy(path).map(|(name, _)| name)
}

/// A folder's name as the gate names its copy of it, in lower case: without
/// the dots it opens with, and a dash for each character that is no ASCII
/// letter, digit, dash or underscore.
fn as_copied(name: &str) -> String {
    name.trim_start_matches('.')
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => c.to_ascii_lowercase(),
            _ => '-',
        })
        .collect()
}

/// The folders a builder's path in the log of a run started in `cwd` is read
/// from, its top folder being `name`: the nearest of [`folders`] of that name,
/// any letter case, then the one holding it, as a run over two repositories
/// prints the repository first and they lie side by side. With none of that
/// name: `cwd` alone.
pub(crate) fn copy_folders(cwd: &str, name: &str) -> Vec<String> {
    let mut found = folders(cwd);
    let name = as_copied(name);
    let named = found.iter().position(|folder| {
        HostPath::parse(folder)
            .and_then(|folder| folder.segments.last().map(|last| as_copied(last)))
            .is_some_and(|last| last == name)
    });
    if let Some(at) = named {
        found.into_iter().skip(at).take(2).collect()
    } else {
        found.truncate(1);
        found
    }
}

/// The ones of `folders`, as [`copy_folders`] gives them, that `rest`, a
/// builder's path inside its copy, is read from: a file at the top is no
/// repository of two, so the folder holding the top one has nothing of it.
pub(crate) fn copy_reads(mut folders: Vec<String>, rest: &str) -> Vec<String> {
    if !rest.contains('/') {
        folders.truncate(1);
    }
    folders
}

/// Whether `name` is a builder's copy of a folder: the folder's name, a dash
/// and a hash.
fn is_copy(name: &str) -> bool {
    name.rsplit_once('-').is_some_and(|(folder, hash)| {
        !folder.is_empty()
            && hash.len() == HASH_DIGITS
            && hash.bytes().all(|digit| digit.is_ascii_hexdigit())
    })
}

/// The folder's name the builder's copy holding the absolute path `path`
/// stands for, and what `path` names inside it, relative to it; none for a
/// path outside one.
fn in_copy(path: &str) -> Option<(String, String)> {
    let unified = unify(path);
    let (_, rest) = split_anchor(&unified)?;
    let names: Vec<&str> = rest.split('/').filter(|name| !name.is_empty()).collect();
    let copy = names.windows(4).position(|run| {
        matches!(run, [gate, work, copy, _]
            if *gate == "gate-remote" && *work == "work" && is_copy(copy))
    })?;
    let (name, _) = names.get(copy + 2)?.rsplit_once('-')?;
    Some((name.to_owned(), names.get(copy + 3..)?.join("/")))
}

/// [`in_copy`] of `path` as a log prints it, a `file:` address included.
fn printed_in_copy(path: &str) -> Option<(String, String)> {
    if links::is_file_uri(path) {
        in_copy(&links::file_uri_path(path))
    } else {
        in_copy(path)
    }
}

/// The path a click on `path`, as a log prints it, opens: a builder's path
/// reads as the relative one it stands for, any other as it is. None for one
/// only a folder of the run would place, when `foldered` says none is known.
pub(crate) fn opened_path(path: &str, foldered: bool) -> Option<String> {
    let absolute = links::is_file_uri(path) || split_anchor(&unify(path)).is_some();
    let copied = printed_in_copy(path).map(|(_, rest)| rest);
    if !foldered && (copied.is_some() || !absolute) {
        return None;
    }
    Some(copied.unwrap_or_else(|| path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_and_each_above_it_are_read_nearest_first() {
        let windows = [r"X:\dev\garden\beds", r"X:\dev\garden", r"X:\dev"];
        assert_eq!(folders(r"X:\dev\garden\beds"), windows);
        assert_eq!(folders(r"X:\dev\garden\beds\"), windows);
        let posix = ["/home/me/garden", "/home/me", "/home"];
        assert_eq!(folders("/home/me/garden"), posix);
        assert_eq!(folders("/home/me/garden/"), posix);
        assert_eq!(
            folders(r"\\shed\share\garden"),
            [r"\\shed\share\garden"],
            "a share is a root"
        );
    }

    #[test]
    fn a_root_and_no_absolute_folder_give_none() {
        for cwd in [r"X:\", "X:", "/", r"\\shed\share", "garden/beds", ""] {
            assert_eq!(folders(cwd), [""; 0], "{cwd}");
        }
    }

    #[test]
    fn a_builders_copy_names_its_top_folder() {
        for (printed, name) in [
            (
                r"D:\gate-remote\work\rose-garden-1a2b3c4d\src\beds.rs:12",
                Some("rose-garden"),
            ),
            (
                "file:///D:/gate-remote/work/garden-1a2b3c4d/src/beds.rs",
                Some("garden"),
            ),
            ("/home/me/garden/src/beds.rs", None),
            ("src/beds.rs", None),
        ] {
            assert_eq!(copy_name(printed).as_deref(), name, "{printed}");
        }
    }

    #[test]
    fn a_builders_path_is_read_from_its_top_folder_and_the_one_holding_it() {
        let tree = [r"X:\dev\garden.wt\fix-a\garden", r"X:\dev\garden.wt\fix-a"];
        assert_eq!(copy_folders(tree[0], "garden"), tree);
        for (cwd, name, want) in [
            (
                r"X:\dev\garden\beds",
                "garden",
                &[r"X:\dev\garden", r"X:\dev"][..],
            ),
            (r"X:\dev\Garden", "garden", &[r"X:\dev\Garden", r"X:\dev"]),
            (r"X:\dev\garden", "rose", &[r"X:\dev\garden"]),
            (
                r"X:\dev\.My.Rose Bed\src",
                "My-Rose-Bed",
                &[r"X:\dev\.My.Rose Bed", r"X:\dev"],
            ),
            (r"X:\dev\garden\beds", "rose", &[r"X:\dev\garden\beds"]),
            (r"X:\garden", "garden", &[r"X:\garden"]),
            (
                "/home/me/garden/beds",
                "garden",
                &["/home/me/garden", "/home/me"],
            ),
            (r"X:\", "garden", &[]),
        ] {
            assert_eq!(copy_folders(cwd, name), want, "{cwd} {name}");
        }
    }

    #[test]
    fn a_file_at_the_top_is_not_read_from_the_folder_above() {
        let folders = || vec![r"X:\dev\garden".to_owned(), r"X:\dev".to_owned()];
        assert_eq!(copy_reads(folders(), "src/beds.rs:3"), folders());
        assert_eq!(copy_reads(folders(), "build.rs:3"), folders()[..1]);
    }

    #[test]
    fn a_builders_path_is_read_as_the_repos() {
        for (printed, read) in [
            (
                r"D:\gate-remote\work\garden-1a2b3c4d\src\beds.rs:12",
                "src/beds.rs:12",
            ),
            (
                "/Users/x/gate-remote/work/garden-1a2b3c4d/src/beds.rs",
                "src/beds.rs",
            ),
            (
                "/Users/x/gate-remote/work/rose-garden-1a2b3c4d/beds.rs:12:5",
                "beds.rs:12:5",
            ),
            (
                "file:///D:/gate-remote/work/garden-1a2b3c4d/src/beds.rs",
                "src/beds.rs",
            ),
        ] {
            assert_eq!(opened_path(printed, true).as_deref(), Some(read));
            assert_eq!(opened_path(printed, false), None, "no folder: {printed}");
        }
    }

    #[test]
    fn any_other_path_is_no_builders() {
        for printed in [
            r"D:\gate-remote\work\garden\src\beds.rs",
            r"D:\gate-remote\work\garden-1a2b3c4\src\beds.rs",
            r"D:\gate-remote\work\garden-1a2b3c4g\src\beds.rs",
            r"D:\gate-remote\work\-1a2b3c4d\src\beds.rs",
            r"D:\gate-remote\work\garden-1a2b3c4d",
            r"D:\gate-remote\work\garden-1a2b3c4d\",
            r"D:\gate-remote\logs\garden-1a2b3c4d\beds.rs",
            "/home/me/garden/src/beds.rs:12:5",
            "file:///D:/garden/src/beds.rs",
        ] {
            for foldered in [true, false] {
                assert_eq!(opened_path(printed, foldered).as_deref(), Some(printed));
            }
        }
    }

    #[test]
    fn a_relative_path_needs_a_folder() {
        let printed = "gate-remote/work/garden-1a2b3c4d/beds.rs:3";
        assert_eq!(opened_path(printed, true).as_deref(), Some(printed));
        assert_eq!(opened_path(printed, false), None);
        assert_eq!(opened_path(r"src\beds.rs", false), None);
    }
}
