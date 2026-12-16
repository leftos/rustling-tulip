//! The literal texts the shot's fixtures and fake daemon serve.

use anyhow::{Result, anyhow};

/// The Rust file the `phone-viewer` shot fetches, as its name and its path
/// on the host.
pub(super) const SHOT_PHONE_RS_NAME: &str = "server.rs";

pub(super) const SHOT_PHONE_RS_PATH: &str =
    "/Users/builder/source/rustling-tulip/crates/daemon/src/server.rs";

/// The Rust file the `phone-viewer` shot shows.
pub(super) const SHOT_PHONE_RS: &str = r"//! Where a session's terminal is drawn.
//!
//! The pane follows the grid the daemon streams.

use std::sync::Arc;

/// How many rows a pane keeps before it trims.
const KEEP_ROWS: usize = 10_000;

/// A session's terminal as the client draws it.
pub struct Terminal {
    /// The rows the daemon sent, oldest first.
    rows: Vec<Arc<str>>,
}

impl Terminal {
    /// Appends `row`, trimming the oldest once the cap is reached.
    pub fn push(&mut self, row: Arc<str>) {
        if self.rows.len() == KEEP_ROWS {
            self.rows.remove(0);
        }
        self.rows.push(row);
    }
}
";

/// The Markdown file the `phone-viewer-md` shot fetches, as its name and
/// its path on the host.
pub(super) const SHOT_PHONE_MD_NAME: &str = "README.md";

pub(super) const SHOT_PHONE_MD_PATH: &str = "/Users/builder/source/rustling-tulip/README.md";

/// The Markdown file the `phone-viewer-md` shot shows.
pub(super) const SHOT_PHONE_MD: &str = "# Rustling Tulip\n\nA native client for many parallel agent sessions.\n\n## What it does\n\n- Runs each session in its own terminal on the host that owns it.\n- Keeps the sidebar, tabs and panes in step across hosts.\n\n```sh\ncargo run --release\n```\n";

/// The `chat` shot's running Bash call, drawn open one statement per line.
pub(super) const FOOTER_SPECS: &str = "cargo build -p rustling-tulip-native 2>&1 | tail -n 3; \
     cargo nextest run -p rustling-tulip-native -E 'test(/footer/)' > .tmp/footer.log 2>&1 && \
     echo specs passed || tail -n 20 .tmp/footer.log; git status --short apps/native/src/footer.rs";

/// The log that call writes, which the `chat` shot tails under its card.
pub(super) const FOOTER_LOG: &str = "C:/dev/petal/.tmp/footer.log";

/// What the fake daemon's follow of [`FOOTER_LOG`] sends: nextest's
/// coloured lines, the colours stripped in the box.
pub(super) const FOOTER_LOG_TEXT: &str = "\x1b[32;1m    Starting\x1b[0m 4 tests across 1 binary\n\
     \x1b[32;1m        PASS\x1b[0m [   0.412s] ui ui_footer::the_pills_keep_their_gap\n\
     \x1b[32;1m        PASS\x1b[0m [   0.388s] ui ui_footer::the_status_chip_reads_calm\n\
     \x1b[32;1m        PASS\x1b[0m [   0.405s] ui ui_footer::the_branch_chip_truncates\r\n";

/// The footer before the Petal session's edits.
/// The Markdown file the `viewer-md` shot renders: one block of each kind.
pub(super) const README_MD: &str = "# Rustling Tulip

A native client for many parallel **Claude** sessions, with *worktrees*, \
`git` status and ~~no~~ a [Markdown viewer](https://example.com).

## Getting started

1. Install the prerequisites with `.\\rt.ps1 setup`.
2. Build and run the client:
   - `.\\rt.ps1 build`
   - `.\\rt.ps1 native`
3. Open a `.md` file from a terminal link.

- [x] Headings, lists and quotes
- [ ] Link clicks

> The daemon owns every PTY; the client is just a client.

```rust
fn main() -> anyhow::Result<()> {
    let count = 3; // sessions
    println!(\"{count} sessions\");
    Ok(())
}
```

| Tier | Runs | Needs |
|:-----|:----:|------:|
| UI specs | in process | nothing |
| Live e2e | real daemon | node |

---

![the main window](docs/main.png)
";

pub(super) const FOOTER_OLD: &str = r"//! The footer: the connection pill, the status text and the log flyout.

use gpui::{Div, SharedString, div, prelude::*, px};

use crate::palette::{BAR_BG, BORDER, MUTED, TEXT};

/// The pill's height in logical pixels.
const PILL_HEIGHT: f32 = 16.0;
/// Space between the pill and the status text.
const PILL_GAP: f32 = 4.0;

/// What the footer shows.
pub struct Footer {
    pub label: SharedString,
    pub status: SharedString,
    pub connected: bool,
}

impl Footer {
    /// The pill: the connection label in a rounded border.
    fn pill(&self) -> Div {
        let color = if self.connected { TEXT } else { MUTED };
        div()
            .flex()
            .items_center()
            .h(px(PILL_HEIGHT))
            .px(px(6.0))
            .rounded_full()
            .border_1()
            .border_color(gpui::rgb(BORDER))
            .text_color(gpui::rgb(color))
            .child(self.label.clone())
    }

    /// The whole footer row.
    pub fn render(&self) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(PILL_GAP))
            .px(px(8.0))
            .bg(gpui::rgb(BAR_BG))
            .child(self.pill())
            .child(div().text_color(gpui::rgb(MUTED)).child(self.status.clone()))
    }
}
";

/// The Petal session's edits to [`FOOTER_OLD`], each `(from, to)`.
const FOOTER_EDITS: &[(&str, &str)] = &[
    ("BORDER, MUTED, TEXT};", "BORDER, MUTED, PETAL, TEXT};"),
    (
        "const PILL_GAP: f32 = 4.0;\n",
        "const PILL_GAP: f32 = 6.0;\n/// The status dot left of the pill's label.\nconst DOT_SIZE: f32 = 6.0;\n",
    ),
    (
        "    /// The pill: the connection label in a rounded border.\n",
        "    /// The pill: a status dot and the connection label in a rounded border.\n",
    ),
    ("{ TEXT } else { MUTED };", "{ PETAL } else { MUTED };"),
    (
        "            .text_color(gpui::rgb(color))\n            .child(self.label.clone())",
        "            .gap(px(4.0))\n            .text_color(gpui::rgb(TEXT))\n            .child(div().size(px(DOT_SIZE)).rounded_full().bg(gpui::rgb(color)))\n            .child(self.label.clone())",
    ),
    (
        "            .px(px(8.0))\n            .bg(gpui::rgb(BAR_BG))",
        "            .px(px(10.0))\n            .border_t_1()\n            .border_color(gpui::rgb(BORDER))\n            .bg(gpui::rgb(BAR_BG))",
    ),
];

/// The footer after the Petal session's edits.
pub(super) fn footer_new() -> Result<String> {
    FOOTER_EDITS
        .iter()
        .try_fold(FOOTER_OLD.to_owned(), |text, (from, to)| {
            if text.contains(from) {
                Ok(text.replacen(from, to, 1))
            } else {
                Err(anyhow!("the footer fixture has no {from:?} to edit"))
            }
        })
}
