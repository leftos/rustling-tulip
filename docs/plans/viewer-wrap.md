# File viewer: word wrap and the phone's Markdown

Design for RT-2564: wrapping long lines in the file viewer on the phone and the desktop, and finishing the phone's Markdown view. Owner ask: "Plan for word wrap when viewing files in the mobile app. Also plan a Markdown viewer in the mobile app."

The phone already renders a fetched Markdown file (`phone/viewer_view.rs` draws `RootView::viewer_body`, the desktop viewer's body). What is missing there: a way to see the source, links out of the page, whole code lines, and Markdown over the render cap. A source line wider than the page is cut off with no sideways scroll, on both clients.

## Rulings (owner)

- **Phone controls**: a `⋯` button in the viewer's header in place of Share. Its menu holds Share, Wrap lines (with a check mark while on) and, on a Markdown file, Show source or Show rendered. The mock is [canvases/viewer-wrap/index.html](./canvases/viewer-wrap/index.html), lane C.
- **Both clients wrap**: the desktop viewer gets a wrap toggle in its header, as the diff has.
- **Wrap starts on, on both clients**. The choice is saved per device and is separate from the diff's wrap, which still starts off.
- **Chat code blocks always wrap**, on both clients, with no toggle.
- **Phone links work**: a web link opens the browser, and a link to a file opens that file from the host.
- **Back walks the files followed**, each at the place it was left, then shows the page under the viewer.
- **Large Markdown**: the plain text the owner saw was a very large file. The render cap goes up, and the page says why when a file still shows as source.

## Wrapping source lines

The setting is `viewer_wrap` in `UiState` (`native-ui.json`), default true. A file without it loads as on.

The list stays a `uniform_list`, and a long line takes several visual rows, as in the diff (`docs/native-client.md`, "Word wrap"). `WrapLayout` in `diff_wrap.rs` is reused with only its new side given breaks, so no second layout type is written. Lines break by the diff's own rule (`wrap_model` in `diff_view.rs`).

- `ViewerTab` keeps the layout beside the text, and it is laid out again when the text, the font or the text column's width in whole characters changes.
- The line number shows on a line's first row only. A selected line, the jump target's highlight and a find match cover every row the line takes.
- Selection, find, the line target and the saved scroll place stay in file lines. `drag_row`, `top_line`, `scroll_to_match`, `row_in_view` and the jump in `viewer_lines` convert through the layout. A find match scrolls to the row that holds it, not to its line's first row.
- Syntax and find spans are clipped to a row's bytes, as the diff's `clip` does.
- Turning wrap on or off, turning the phone or resizing the window keeps the same line on top.
- Copy gives the file's own lines, with no break added where a line wrapped.

The layout runs inside `render` in the diff, and its cost on a file near the viewer's 2 MiB limit is unmeasured (RT-2516, Measure and bound the wrap layout cost on very large diffs). The viewer's step measures it on such a file, once with many short lines and once with one very long line. If a layout takes longer than a frame, it moves to the background executor and the unwrapped rows show until it lands.

On the desktop the toggle sits left of Rendered | Source, with the diff toggle's icon, label and tooltip. It counts in `viewer_header_fit.rs`, and when the header folds it becomes a row of the desktop's `⋯` menu.

## Code lines in rendered Markdown

`Painter::code_line` in `viewer_md_view.rs` draws each code line at a fixed height without wrapping. It takes a wrap flag: with it on, a line grows to as many rows as it needs and its text wraps inside the block's padding.

The viewer passes `viewer_wrap`, so Wrap lines acts on a rendered page's code blocks too. Chat, the release notes, the transcript log and the Plan detail always pass on. A phone Chat selection across a wrapped code line must still pick the character under the finger.

## The phone's ⋯ menu

- The button is `phone-viewer-more`, at least 44 px each way. The menu drops from it, right-aligned, with rows at least 44 px tall. A tap outside, a row's tap, Back and the back gesture close it, and Back closes the menu before it leaves the file.
- Show source and Show rendered go through `set_viewer_markdown`, so the choice is the mode the next Markdown file opens in, as on the desktop.
- For a file over the render cap that row is disabled and reads "Too large to render as Markdown".
- An image or a file that cannot be shown keeps the plain Share button, since its menu would hold only Share.

## Links on the phone

`follow_md_link` ignores every target but an in-page heading for the phone's reserved tab. Those targets go to `PhoneRoot` instead.

- **Web link**: opens as a URL tapped in the phone's Chat does.
- **File link**: resolved against the open file's folder **on the host**, by the host's own path rules (`fetch_link.rs` already joins and normalises host paths), never against the copy's folder on the phone. The page therefore keeps which host its file came from.
- The resolved path is checked with `StatHostPath`. A file opens through `open_kept`, a folder opens the browser, and a missing path or a refused fetch shows "Not on {host}: {path}" or the host's error on a line under the viewer's header, the session page's wording.
- With the host offline, a kept copy opens with the stale line. With no copy, the line says the host is not connected.
- `#L12` opens the file as source at that line, and `#heading` opens it rendered at that heading. The page keeps the target until the file is saved and read. RT-2127 (Open a fetched remote Markdown file at the #heading its link names) covers the desktop's fetch and stays separate.
- Any other scheme is refused, as on the desktop.

**Back**: the page keeps a stack of the files left by a link, each with its host, host path, mode and top line or row. Back reopens the last from its kept copy without asking the host again and restores its place. Closing the viewer, a notification tap or opening a session clears the stack. A copy deleted meanwhile is fetched again.

## Large Markdown

`RENDER_CAP` in `md_blocks.rs` is 512 KiB, and the viewer reads up to 2 MiB. Measure the parse, the memory and the first draw at 2 MiB on the phone and the desktop, then raise the cap to 2 MiB, or to the largest size that parses off the main thread without a visible stall. The parse and its cancel already run in the background.

The Plan detail uses the same cap and is measured with it. A file still over the cap shows "Too large to render as Markdown" on a line under the phone's header, in the stale line's style.

## Steps

- [ ] RT-2566: wrap source lines: the setting, the layout, selection, find and jump, the desktop toggle and its fold
- [ ] RT-385: wrap code lines in rendered Markdown and Chat (after RT-2566)
- [ ] RT-2565: the phone's ⋯ menu: Share, Wrap lines, Show source and Show rendered (after RT-2566)
- [ ] RT-2567: phone links, and Back through the files followed
- [ ] RT-2568: raise the render cap, and say on the phone when a file is over it

## Proof

- UI specs in `ui_viewer.rs`, `ui_viewer_md.rs`, `ui_phone_viewer.rs` and `ui_chat.rs`. `a_link_tap_in_the_phone_viewer_opens_nothing` is replaced by specs of what each kind of link opens, and the Share specs go through the menu.
- A settings test loads a `native-ui.json` without `viewer_wrap` and finds it on, the rest kept.
- Edge cases: an empty file, one very long line, wide and multi-byte characters, a match across a break, a Windows host's paths, `..` in a link, a link to the open file itself, and Back after the host went offline.
- Shots `viewer`, `viewer-md`, `phone-viewer` and `phone-viewer-md` before and after, with a new `phone-viewer-menu`; then the iPhone simulator.
