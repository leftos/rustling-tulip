//! Windows file helpers the refresh and store test binaries share: handles that keep a file from being read, renamed
//! or removed (Windows only), and the temp files a write leaves beside its target.

use std::fs;
#[cfg(windows)]
use std::fs::{File, OpenOptions};
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
#[cfg(windows)]
use std::sync::mpsc;

/// `FILE_SHARE_READ` and `FILE_SHARE_WRITE`: a handle that lets others read and write the file, but not rename or
/// delete it.
#[cfg(windows)]
const FILE_SHARE_READ: u32 = 0x1;
#[cfg(windows)]
const FILE_SHARE_WRITE: u32 = 0x2;

/// The names of the files in `folder` that end in `.tmp`.
pub fn temp_files(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .expect("the folder can be listed")
        .map(|entry| {
            entry
                .expect("an entry can be read")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| {
            Path::new(name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("tmp"))
        })
        .collect()
}

/// Opens the temp file of the next write in `folder` without delete sharing, before that write's first rename
/// ([`claude_accounts::on_temp_written`]), so it can be neither renamed nor removed while the handle lives. The handle
/// comes through the receiver once the write got that far.
#[cfg(windows)]
pub fn pin_next_temp(folder: &Path) -> mpsc::Receiver<File> {
    let (sender, receiver) = mpsc::channel();
    claude_accounts::on_temp_written(folder, move |temp| {
        let pinned = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(temp)
            .expect("the temp file opens");
        sender
            .send(pinned)
            .expect("the test still waits for the temp file's handle");
    });
    receiver
}

/// Opens `path` with no sharing, so nothing can read, replace or delete it until the handle drops.
#[cfg(windows)]
pub fn hold_open(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .expect("the file opens with no sharing")
}
