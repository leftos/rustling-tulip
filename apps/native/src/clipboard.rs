//! The clipboard the app's copies and pastes go through.
//!
//! A driven run installs an in-process clipboard with [`use_in_process`], so
//! its copies and pastes stay in the process and never touch the desktop's
//! clipboard; any other run reads and writes gpui's, the platform's own.

use gpui::{App, ClipboardItem, ClipboardKind, Global};

/// A driven run's clipboard: what it last copied, kept in the process so it
/// never reaches the desktop's clipboard.
struct InProcessClipboard(Option<ClipboardItem>);

impl Global for InProcessClipboard {}

/// Keeps every later copy and paste in this process: installs an empty
/// in-process clipboard and a bitmap reader that reads nothing, so a driven
/// run neither writes nor reads the desktop's clipboard.
pub fn use_in_process(cx: &mut App) {
    cx.set_global(InProcessClipboard(None));
    crate::clipboard_image::set_bitmap_reader(cx, || Ok(None));
}

/// Copies `item`: into the in-process clipboard when a driven run installed
/// one, so it stays in the process, else onto the platform's clipboard.
pub fn write(cx: &mut App, item: ClipboardItem) {
    if cx.has_global::<InProcessClipboard>() {
        cx.set_global(InProcessClipboard(Some(item)));
    } else {
        cx.write_clipboard(ClipboardKind::Standard, item);
    }
}

/// What a paste reads: the in-process clipboard's item when a driven run
/// installed one, so it never reads the desktop's clipboard, else the
/// platform's.
#[must_use]
pub fn read(cx: &App) -> Option<ClipboardItem> {
    match cx.try_global::<InProcessClipboard>() {
        Some(clipboard) => clipboard.0.clone(),
        None => cx.read_clipboard(ClipboardKind::Standard),
    }
}

#[cfg(test)]
mod tests {
    use gpui::{ClipboardItem, ClipboardKind, Platform as _, TestAppContext};

    use super::{read, use_in_process, write};

    #[gpui::test]
    fn an_in_process_clipboard_keeps_a_copy_off_the_platforms(cx: &mut TestAppContext) {
        let read_back = cx.update(|cx| {
            use_in_process(cx);
            write(cx, ClipboardItem::new_string("copied".to_owned()));
            read(cx).and_then(|item| item.text())
        });
        assert_eq!(read_back.as_deref(), Some("copied"));
        assert_eq!(
            cx.platform().read_clipboard(ClipboardKind::Standard),
            None,
            "the platform's clipboard holds nothing"
        );
    }

    #[gpui::test]
    fn without_an_in_process_clipboard_a_copy_reaches_the_platforms(cx: &mut TestAppContext) {
        cx.update(|cx| write(cx, ClipboardItem::new_string("copied".to_owned())));
        assert_eq!(
            cx.platform()
                .read_clipboard(ClipboardKind::Standard)
                .and_then(|item| item.text())
                .as_deref(),
            Some("copied")
        );
    }
}
