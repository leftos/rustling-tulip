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

/// Whether `name` is a builder's copy of a folder: the folder's name, a dash
/// and a hash.
fn is_copy(name: &str) -> bool {
    name.rsplit_once('-').is_some_and(|(folder, hash)| {
        !folder.is_empty()
            && hash.len() == HASH_DIGITS
            && hash.bytes().all(|digit| digit.is_ascii_hexdigit())
    })
}

/// What the absolute path `path` names inside a builder's copy of a folder,
/// relative to it; none for a path outside one.
fn in_copy(path: &str) -> Option<String> {
    let unified = unify(path);
    let (_, rest) = split_anchor(&unified)?;
    let names: Vec<&str> = rest.split('/').filter(|name| !name.is_empty()).collect();
    let copy = names.windows(4).position(|run| {
        matches!(run, [gate, work, copy, _]
            if *gate == "gate-remote" && *work == "work" && is_copy(copy))
    })?;
    Some(names.get(copy + 3..)?.join("/"))
}

/// The path a click on `path`, as a log prints it, opens: a builder's path
/// reads as the relative one it stands for, any other as it is. None for one
/// only a folder of the run would place, when `foldered` says none is known.
pub(crate) fn opened_path(path: &str, foldered: bool) -> Option<String> {
    let (absolute, copied) = if links::is_file_uri(path) {
        (true, in_copy(&links::file_uri_path(path)))
    } else {
        (split_anchor(&unify(path)).is_some(), in_copy(path))
    };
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
