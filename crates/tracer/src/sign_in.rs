//! The tracer executable as an agent CLI's browser: the daemon names it in the
//! variable the CLI reads its browser program from, and the CLI runs it with
//! one argument, the sign-in address. It hands the address to the daemon
//! through the file `RUSTLING_TULIP_SIGN_IN_FILE` names, and does nothing else:
//! the daemon checks the address and starts the browser.
//!
//! The address is a secret-bearing value, so nothing here prints or logs it.

use std::ffi::{OsStr, OsString};
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// The file a sign-in address is written to; set by the daemon for an account
/// login's process tree.
pub(crate) const SIGN_IN_FILE_VAR: &str = "RUSTLING_TULIP_SIGN_IN_FILE";

/// Handles a run as a login's browser: `args` are the arguments after the
/// program's name, `file` is [`SIGN_IN_FILE_VAR`]'s value. The process's exit
/// code, or `None` when this is no such run and the tracer goes on as usual,
/// since a login's own tracer inherits the variable too.
pub(crate) fn handle(
    args: impl IntoIterator<Item = OsString>,
    file: Option<OsString>,
) -> Option<i32> {
    let file = file.filter(|file| !file.is_empty())?;
    let mut args = args.into_iter();
    let arg = args.next()?;
    if args.next().is_some() {
        return None;
    }
    let address = sign_in_address(&arg)?;
    Some(i32::from(write_whole(Path::new(&file), address).is_err()))
}

/// `arg` without one pair of surrounding double quotes, when that is an
/// `https://` address.
fn sign_in_address(arg: &OsStr) -> Option<&str> {
    let arg = arg.to_str()?;
    let bare = arg
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(arg);
    bare.starts_with("https://").then_some(bare)
}

/// Writes `address` to a temp file beside `file` and renames it into place,
/// so the daemon never reads part of it.
fn write_whole(file: &Path, address: &str) -> std::io::Result<()> {
    let mut temp = file.as_os_str().to_owned();
    temp.push(format!(".{}.tmp", std::process::id()));
    let temp = PathBuf::from(temp);
    let written = std::fs::File::create_new(&temp)
        .and_then(|mut out| out.write_all(address.as_bytes()))
        .and_then(|()| std::fs::rename(&temp, file));
    if written.is_err() {
        // The write's own failure is what the exit code reports; the scratch
        // folder goes with the run, a temp file left in it included.
        let _ = std::fs::remove_file(&temp);
    }
    written
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use super::*;

    const ADDRESS: &str = "https://claude.ai/oauth/authorize?state=a%20b&code=true";

    /// A new folder of the test `name`'s own under the system temp dir.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("rt-tracer-sign-in-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("the scratch folder can be made");
            Self(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join("sign-in-address")
        }

        fn names(&self) -> Vec<OsString> {
            std::fs::read_dir(&self.0)
                .expect("the scratch folder reads")
                .map(|entry| entry.expect("the entry reads").file_name())
                .collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn run(args: &[&str], file: Option<&Path>) -> Option<i32> {
        handle(
            args.iter().map(OsString::from),
            file.map(|file| file.as_os_str().to_owned()),
        )
    }

    #[test]
    fn one_address_is_written_with_or_without_quotes() {
        for (name, arg) in [
            ("plain", ADDRESS.to_owned()),
            ("quoted", format!("\"{ADDRESS}\"")),
        ] {
            let folder = Folder::new(name);

            assert_eq!(run(&[&arg], Some(&folder.file())), Some(0), "{name}");

            assert_eq!(
                std::fs::read_to_string(folder.file()).expect("the address was written"),
                ADDRESS,
                "{name}"
            );
            assert_eq!(
                folder.names(),
                ["sign-in-address"],
                "{name}: no temp file is left"
            );
        }
    }

    #[test]
    fn any_other_run_writes_nothing_and_goes_on() {
        let folder = Folder::new("other");
        let file = folder.file();
        for args in [
            &[][..],
            &[ADDRESS, "more"][..],
            &["http://claude.ai/oauth"][..],
            &["\"\"https://claude.ai\"\""][..],
            &["--version"][..],
        ] {
            assert_eq!(run(args, Some(&file)), None, "{args:?}");
        }
        assert_eq!(run(&[ADDRESS], None), None, "no variable");
        assert_eq!(
            run(&[ADDRESS], Some(Path::new(""))),
            None,
            "an empty variable"
        );
        assert!(folder.names().is_empty(), "{:?}", folder.names());
    }

    #[test]
    fn a_file_that_cannot_be_written_exits_1() {
        let folder = Folder::new("unwritable");

        let code = run(&[ADDRESS], Some(&folder.0.join("missing").join("address")));

        assert_eq!(code, Some(1));
    }
}
