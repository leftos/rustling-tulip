//! The notification extension's tracing events in the system log: a
//! [`MakeWriter`] whose writer buffers one formatted event and hands it to
//! Foundation's `NSLog` as one line, which Console and `log stream` show
//! for the extension's process. Foundation is linked by `build.rs`.

use std::io;

use objc2_foundation::{NSString, ns_string};
use tracing_subscriber::fmt::MakeWriter;

unsafe extern "C" {
    /// Foundation's `NSLog`: writes `format`, filled from the arguments
    /// that follow it, to the system log.
    fn NSLog(format: &NSString, ...);
}

/// Hands each formatted event to `NSLog`.
struct NsLog;

/// One event's formatted bytes, logged as one line when dropped.
struct Line(Vec<u8>);

impl io::Write for Line {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        let text = String::from_utf8_lossy(&self.0);
        let text = text.trim_end();
        if text.is_empty() {
            return;
        }
        let line = NSString::from_str(text);
        // SAFETY: the format is the constant `%@`, which reads one object argument, and the
        // one argument passed is a live NSString for the call.
        unsafe { NSLog(ns_string!("%@"), &*line) };
    }
}

impl<'a> MakeWriter<'a> for NsLog {
    type Writer = Line;

    fn make_writer(&'a self) -> Self::Writer {
        Line(Vec::new())
    }
}

/// Installs the `NSLog` subscriber as the process's default; when one is
/// already installed, the call changes nothing.
pub fn install() {
    let installed = tracing_subscriber::fmt()
        .with_writer(NsLog)
        .without_time()
        .with_ansi(false)
        .try_init();
    drop(installed);
}
