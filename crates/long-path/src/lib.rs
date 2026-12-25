//! A Windows path's long form: a path reached through an 8.3 short name
//! (`C:\Users\EASLAN~1\AppData`, as `TEMP` often reads) spelled the way
//! git, `canonicalize` and the shell's own listing spell it
//! (`C:\Users\easlanoglou\AppData`). Paths are compared as text keys across
//! the daemon and the client, and the two spellings of one folder never match
//! as text, so every key and containment check expands a path here first.

use std::borrow::Cow;
use std::path::Path;

/// `path` with its 8.3 short names expanded to their long form.
///
/// On Windows, a path holding a `~` anywhere has its longest existing
/// ancestor expanded with `GetLongPathNameW`, and the part below it that does
/// not exist (yet) appended unchanged. A path with no `~` is returned as it
/// is without a system call, and so is a path none of whose ancestors exists.
/// Elsewhere it is always returned as it is.
#[must_use]
pub fn long_path(path: &Path) -> Cow<'_, Path> {
    imp::long_path(path)
}

#[cfg(not(windows))]
mod imp {
    use std::borrow::Cow;
    use std::path::Path;

    pub(super) fn long_path(path: &Path) -> Cow<'_, Path> {
        Cow::Borrowed(path)
    }
}

#[cfg(windows)]
mod imp {
    use std::borrow::Cow;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
    use std::path::{Path, PathBuf};

    use windows::Win32::Storage::FileSystem::GetLongPathNameW;
    use windows::core::PCWSTR;

    pub(super) fn long_path(path: &Path) -> Cow<'_, Path> {
        if !path
            .as_os_str()
            .encode_wide()
            .any(|unit| unit == u16::from(b'~'))
        {
            return Cow::Borrowed(path);
        }
        for ancestor in path.ancestors() {
            if ancestor.as_os_str().is_empty() {
                break;
            }
            let Some(long) = long_name(ancestor) else {
                continue;
            };
            return match path.strip_prefix(ancestor) {
                Ok(rest) if rest.as_os_str().is_empty() => Cow::Owned(long),
                Ok(rest) => Cow::Owned(long.join(rest)),
                Err(_) => Cow::Borrowed(path),
            };
        }
        Cow::Borrowed(path)
    }

    /// `path`'s long form, or `None` when it does not exist or cannot be read.
    fn long_name(path: &Path) -> Option<PathBuf> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut buffer: Vec<u16> = vec![0; wide.len().max(260)];
        // The path can grow between calls (a short name expands); retry a few
        // times with the size the last call asked for.
        for _ in 0..4 {
            // SAFETY: `wide` is NUL-terminated and outlives the call; the
            // output slice is a live, writable buffer whose length the wrapper
            // passes as its capacity.
            let written = unsafe { GetLongPathNameW(PCWSTR(wide.as_ptr()), Some(&mut buffer)) };
            let written = usize::try_from(written).ok()?;
            if written == 0 {
                return None;
            }
            if written < buffer.len() {
                buffer.truncate(written);
                return Some(PathBuf::from(OsString::from_wide(&buffer)));
            }
            // Too small: `written` is the size needed, NUL included.
            buffer = vec![0; written];
        }
        None
    }
}

#[cfg(test)]
#[cfg_attr(
    windows,
    expect(
        clippy::expect_used,
        reason = "a test fails with the message of the precondition it lost"
    )
)]
mod tests {
    use super::long_path;
    use std::borrow::Cow;
    use std::path::Path;
    #[cfg(windows)]
    use std::path::PathBuf;

    #[test]
    fn a_path_without_a_tilde_is_returned_untouched() {
        let path = Path::new(r"C:\no\such\folder\anywhere");
        assert!(matches!(long_path(path), Cow::Borrowed(p) if p == path));
    }

    #[test]
    fn a_missing_path_with_a_tilde_is_returned_as_given() {
        let path = Path::new(r"Q:\NO-SUC~1\THING~2");
        assert_eq!(long_path(path), path);
    }

    /// A fresh folder with a name too long for 8.3 under the temp dir, removed on drop.
    #[cfg(windows)]
    struct LongDir(PathBuf);

    #[cfg(windows)]
    impl LongDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "rt-long-path-{tag}-{}-a-folder-name-longer-than-eight",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create the long-named folder");
            Self(dir)
        }
    }

    #[cfg(windows)]
    impl Drop for LongDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// `path`'s 8.3 short form, `None` when the volume has none (8.3 names off).
    #[cfg(windows)]
    fn short_form(path: &Path) -> Option<PathBuf> {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
        use windows::Win32::Storage::FileSystem::GetShortPathNameW;
        use windows::core::PCWSTR;

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut buffer = vec![0u16; 1024];
        // SAFETY: `wide` is NUL-terminated and outlives the call; `buffer`
        // is a live, writable slice whose length is passed as its capacity.
        let written = unsafe { GetShortPathNameW(PCWSTR(wide.as_ptr()), Some(&mut buffer)) };
        let written = usize::try_from(written).expect("u32 fits usize");
        assert!(
            written > 0 && written < buffer.len(),
            "GetShortPathNameW failed"
        );
        buffer.truncate(written);
        let short = PathBuf::from(OsString::from_wide(&buffer));
        let has_short_name = short.to_string_lossy().contains('~');
        has_short_name.then_some(short)
    }

    /// The long form as the test compares it: the long-named folder itself,
    /// canonicalised, so a short temp dir above it compares too.
    #[cfg(windows)]
    fn canonical(path: &Path) -> PathBuf {
        std::fs::canonicalize(path).expect("canonicalize")
    }

    #[cfg(windows)]
    #[test]
    fn a_short_path_expands_to_its_long_form() {
        let dir = LongDir::new("expand");
        let Some(short) = short_form(&dir.0) else {
            // 8.3 names are off on this volume: nothing to expand.
            return;
        };
        let long = long_path(&short);
        assert!(
            !long.to_string_lossy().contains('~'),
            "expanded: {}",
            long.display()
        );
        assert_eq!(canonical(&long), canonical(&dir.0));
        assert!(
            long.to_string_lossy()
                .ends_with("-a-folder-name-longer-than-eight"),
            "the long name: {}",
            long.display()
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_missing_child_of_a_short_folder_keeps_its_tail() {
        let dir = LongDir::new("tail");
        let Some(short) = short_form(&dir.0) else {
            return;
        };
        let missing = short.join("not-yet").join("THING~1.TXT");
        let long = long_path(&missing);
        assert!(
            long.ends_with(Path::new("not-yet").join("THING~1.TXT")),
            "the tail: {}",
            long.display()
        );
        let parent = long
            .parent()
            .and_then(Path::parent)
            .expect("the long folder");
        assert!(
            !parent.to_string_lossy().contains('~'),
            "expanded: {}",
            parent.display()
        );
        assert_eq!(canonical(parent), canonical(&dir.0));
    }
}
