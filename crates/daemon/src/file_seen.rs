//! What a reader that goes back to a growing file remembers of it, to go on
//! where it stopped, or to start over when the file is another one.

use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};

/// How many bytes before the offset are compared with what was read, to
/// tell a file rewritten in place.
const CHECK_BYTES: usize = 64;

/// How far a file was read, and what tells whether it is still that file.
#[derive(Clone, Default)]
pub(crate) struct FileSeen {
    /// The offset after the last byte read; `None` before the file was
    /// first read and while it is missing.
    offset: Option<u64>,
    /// The file's id when last read, to tell a replaced file.
    file_id: Option<(u64, u64)>,
    /// The last [`CHECK_BYTES`] bytes read, ending at `offset`, to tell a
    /// file rewritten in place.
    last: Vec<u8>,
}

impl FileSeen {
    /// The offset to go on from in a file of `len` bytes and id `file_id`;
    /// `None` when the file is new to the reader (its first read, or its
    /// return after going missing), shrank, was replaced or was rewritten
    /// before the offset.
    pub(crate) fn resume(
        &self,
        file: &mut File,
        len: u64,
        file_id: (u64, u64),
    ) -> std::io::Result<Option<u64>> {
        let Some(offset) = self.offset else {
            return Ok(None);
        };
        let changed =
            len < offset || self.file_id != Some(file_id) || !self.ends_with_last(file, offset)?;
        Ok((!changed).then_some(offset))
    }

    /// Whether the bytes before `offset` are still the ones last read.
    fn ends_with_last(&self, file: &mut File, offset: u64) -> std::io::Result<bool> {
        if self.last.is_empty() {
            return Ok(true);
        }
        let mut held = vec![0u8; self.last.len()];
        file.seek(SeekFrom::Start(offset - self.last.len() as u64))?;
        file.read_exact(&mut held)?;
        Ok(held == self.last)
    }

    /// Begin at `offset` of the file of id `file_id`, with nothing read.
    pub(crate) fn start(&mut self, file_id: (u64, u64), offset: u64) {
        self.file_id = Some(file_id);
        self.offset = Some(offset);
        self.last.clear();
    }

    /// Move past `data`, read from the offset on.
    pub(crate) fn advance(&mut self, data: &[u8]) {
        let tail = &data[data.len().saturating_sub(CHECK_BYTES)..];
        self.last.extend_from_slice(tail);
        let surplus = self.last.len().saturating_sub(CHECK_BYTES);
        self.last.drain(..surplus);
        self.offset = self.offset.map(|offset| offset + data.len() as u64);
    }

    /// Forget the file, so that its return starts over.
    pub(crate) fn forget(&mut self) {
        self.offset = None;
    }
}

/// What tells one file from another at the same path: the volume and file
/// index on Windows.
#[cfg(windows)]
pub(crate) fn file_id(file: &File) -> std::io::Result<(u64, u64)> {
    use std::os::windows::io::AsRawHandle as _;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle stays open while `file` lives, and `info` is a
    // valid place for the call to write.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &raw mut info) }
        .map_err(std::io::Error::from)?;
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((u64::from(info.dwVolumeSerialNumber), index))
}

/// What tells one file from another at the same path: the device and inode.
#[cfg(not(windows))]
pub(crate) fn file_id(file: &File) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt as _;
    let meta = file.metadata()?;
    Ok((meta.dev(), meta.ino()))
}
