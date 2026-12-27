# Screen fixtures

The spike captures (`v03-ready.txt`, `c11-turn1-end.txt`, `p98-compacted.txt` and the rest of the `v*`/`c*`/`p*` names) are Claude Code 2.1.307 screens captured for `docs/spikes/chat-mirror-tui.md`, plain text with no escape sequences; their styled `.ansi` originals are in `docs/spikes/chat-mirror-tui/screens/`.

`v160-…` to `v172-…` are Claude Code 2.1.312 screens (152 columns) captured for the "The agent in view (CV.23)" section of `docs/spikes/chat-mirror-tui.md`: the main view with the agents panel, a subagent's transcript in view, and drafts and prompts across a switch. `v169`, `v170` and `v171` show a Heads up look-alike drawn by a spike mod, not the built-in notice: its band and keys differ in look, while its draft lands through the same `prompt.fill` call.

`v173-…` to `v200-…` are Claude Code 2.1.314 screens (152 columns) captured for CV.24: the built-in Heads up in a subagent's view, the prompt stash (`› stashed`, one slot shared by every view), an image through the stash, the tasks pill holding the keys, and AskUserQuestion's Chat about this from a subagent's view.

`v2318-agent-view-subagent-running.txt` and `v2318-agent-view-subagent-finished-main-woken.txt` are Claude Code 2.1.318 screens (120 columns) taken for RT-946: a subagent's view with its spinner up while the main agent's turn waits, and the same view with its idle box once the subagent's report has woken the main agent.

`v2318-subagent-running-w40.txt` is the panel's running-subagent row at 40 columns, as Claude Code 2.1.318 draws it with no description: `  ◯ general-purpose 2m 7s · ↓ 66.5k`.

`v2358-agents-panel-w59-synthesized.txt` is made by hand after a 59-column Claude Code panel with neutral text: five running subagent rows whose descriptions are cut to leave as little as one space before the age.

`v2319-ask-long-question-w120.txt` is a question over 80 characters at 120 columns, as Claude Code 2.1.319 draws it: a `│` gutter on each of the question's rows. A question fixture under 80 characters has no gutter, so a change to question reading needs this one too.

`v2-ask-wrapped-rule-w297.txt` is a question dialog drawn 2 columns in at 297 columns, whose full-width rules wrap a `──` row under each rule, with a `│` transcript box above it; its transcript and question text are invented.

`v2322-ask-vim-*-w120.txt` are Claude Code 2.1.322 screens (120 columns) taken for RT-1442 with the vim editor mode on, one question dialog in turn: the cursor on option 1 (`first-option`, footer `Enter to select · ↑/↓ to navigate · Esc to cancel`), on `Type something` (`insert`, footer `-- INSERT -- · Enter to select · ↑/↓ to navigate · ctrl+g to edit in Notepad`, no `Esc to cancel`), after typing `x` there (`insert-typed`), after one Esc (`normal`, footer `Enter to select · ↑/↓ to navigate · ctrl+g to edit in Notepad · Esc to cancel`), and after a second Esc cancelled the dialog (`cancelled-idle`, the idle box's status line `  -- INSERT -- ⏵⏵ auto mode on …`).

`v2322-ask-vim-{insert,normal}-w{24,30}.txt` are the same question with the cursor on `Type something` in a 24- and a 30-column pane, taken for RT-1445: the INSERT footer wraps, its head row ending at `-- INSERT -- · Enter to` (24) or `-- INSERT -- · Enter to select` (30), while the NORMAL footer keeps `Enter to select · ↑/↓ to` on one row. `v2322-vim-bg-shell-{insert,normal}-w120.txt` are an idle box with one background shell in vim INSERT mode (mode line `  -- INSERT -- ⏸ manual mode on · 1 shell · ← 3 agents`) and in NORMAL mode (no head).

`v330-auto-mode.txt`, `v330-auto-mode-down.txt` and `v330-auto-mode-w60.txt` are Claude Code 2.1.330 screens taken for RT-1450 of the dialog it shows at start offering auto mode as the default permission mode (`Make auto mode your default permission mode?`, with no footer): the cursor on `Yes, set auto mode as my default permission mode` (120 columns), on `No, keep manual mode` after Down, and on No at 60 columns. The dialog shows only when the user settings' `defaultMode` is a mode other than auto and Claude's server-side gate for it is on; the No row names the mode in use.

`v330-mcp-servers.txt`, `v330-mcp-servers-down.txt`, `v330-mcp-servers-toggled.txt`, `v330-mcp-servers-on-enable.txt` and `v330-mcp-servers-w60.txt` are Claude Code 2.1.330 screens taken for RT-1459 of the dialog it shows at start for several new MCP servers (`3 new MCP servers found in this project`, `[✔]`/`[ ]` checkbox rows, `Enable selected`, footer ` Space to select · Esc to reject all`): the cursor on the first server (120 columns), on the second after Down, the second unticked after Space, the cursor on `Enable selected`, and the cursor on the third at 60 columns. Claude counts the `.mcp.json` servers of the parent folders too, so `rt-driver` from this repo's `.mcp.json` joins the two the capture folder named.

`v330-mcp-servers-6-synthesized.txt` is made by hand from `v330-mcp-servers.txt`: the title's count raised to 6 and two more server rows, the fifth drawn with the `↓` Claude puts in the cursor column of a list's last shown row when it holds more servers than the five it shows. `v330-auto-mode-hint-synthesized.txt` is `v330-auto-mode.txt` with a blank row and the hint row `  Not answered yet · ↑/↓ to choose · Esc to cancel` under the options, the text Claude Code's source draws there once keys are typed while the dialog is up; no capture of either exists.

`v152-heads-up-collapsed.txt` is made by hand from `v152-learn-more.txt`: the expanded title and bullet rows taken out and the key row replaced by the collapsed notice's `1: Learn more   2: Knew this already   0: Dismiss`. The 2.1.330 captures below show the collapsed notice as the CLI draws it.

`v2319-heads-up-quoted-synthesized.txt` is `v2319-heads-up-explained.txt` with the rows above its prompt box replaced by a reply quoting the notice's titles, its key row and `✦ One moment…`, each indented under the reply row: a quoted title is transcript, not the notice, so the idle box reads.

`v2319-heads-up-offer-w40-synthesized.txt` is `v2319-heads-up-explained.txt`'s offer redrawn at 40 columns with no explanation, its key row wrapped so the first row holds one pair: every pair still reads.

`claude--v2330-heads-up-offer-60x20-clipped.txt`, `claude--v2330-heads-up-offer-40x16-clipped.txt` and `claude--v2330-heads-up-explanation-lazy-60x20-clipped-top.txt` are Claude Code 2.1.330's fullscreen Heads up band clipped from below: the `[-]` hide-toggle row, the notice's title rows (three at 60x20, one at 40x16, two for the lazily fetched explanation), then `↓ 3 more`, `↓ 10 more` or `↓ 29 more` directly above the input box.

The offer's choices, or the explanation's, sit below the clip row.

`claude--v2330-heads-up-offer-60x20-after-ctrlx-tab.txt` is the same offer after ctrl+x Tab scrolled the band to its end: the last three text rows, the first ending in `[-]`, the choices row `1: Learn more   2: Knew this already   0: Dismiss`, then `↑ 3 more`.

`claude--v2330-heads-up-explanation-60x20-clipped.txt` is an explanation opened in place on its choices: two body rows, the key row `1: Understood   2: Chat in main session` and `↑ 31 more · ↓ 1 more`, with `0: Dismiss` below the clip.

`claude--v2330-heads-up-explanation-short-100x20-focused.txt` is a short offer's explanation at 100 columns with all three choices and `↑ 5 more`; `claude--v2330-heads-up-explanation-scrolled-40x16.txt` is a scrolled explanation at 40x16 with neither title nor key row, `↑ 31 more · ↓ 8 more`.

`claude--v2330-heads-up-offer-60x20-clipped-digit1-unfocused.txt` is the clipped offer with `1` typed into the box and no ctrl+x Tab: the box reads `❯ 1` and the band does not move. `claude--v2330-heads-up-agent-view-60x20-with-offer.txt` is Claude's agent view at 60x20 with the offer still up in the session: the agent list and its own box, and no band at all.

`claude--v2330-heads-up-offer-inline-60x40-idle.txt` and `claude--v2330-heads-up-offer-60x40-fullscreen.txt` are an unclipped offer at 60x40, inline and in fullscreen with the turn still running: the `[-]` row, five title rows and the three choices all on screen. Inline never clips the band at any width tried.

`claude--v2358-heads-up-*.txt` are Claude Code 2.1.358's notice at the widths in their names, indented with no `✦`, including the offer with an effort row or an editor hint over the box, above and below another plugin's row, and a reply that quotes the band in a code block; paths neutralised.

`v03-ready-quoting-question-footer--synthesized.txt` is `v03-ready.txt` with a user prompt and a reply quoting a question's footer (`Enter to select · ↑/↓ to navigate · Esc to cancel`) written into the blank rows above the idle box: a quoted footer is transcript, not a dialog.

`claude--synthesized-file-panel-idle.txt` is `v03-ready.txt` and `claude--synthesized-file-panel-working.txt` is `v71-agents-running.txt`, each with the right-hand file panel drawn: every row padded to column 136 and closed with the panel's `│` edge, reading `notes.md` on the rows above the last four and the bare edge on those four.

`v03-ready-quoting-review--synthesized.txt` is the same screen with the reply quoting the review step instead (`Ready to submit your answers?` and its `❯ 1. Submit answers` / `2. Cancel` options), and `v03-ready-draft-under-review-quote--synthesized.txt` is that screen with a draft `1. fix the test` in the box: a quoted review is transcript, not a dialog, and so is a draft under one. `v03-ready-draft-submit-under-review-quote--synthesized.txt` is that screen with a draft whose box row is `❯ 1. Submit answers`, which matches the review's option row: the input box's border under it vetoes the review rule, so it reads as a draft, not a review.

`v42-ask-review-cursor-on-cancel--synthesized.txt` is `v42-ask-review.txt` with the cursor moved from `1. Submit answers` to `2. Cancel`, so the review's matched row sits above the cursor. `v42-ask-review-session-rule--synthesized.txt` is the same capture with the labelled rule row Claude Code draws under a live dialog in a named session or a subagent's view (`──…─ append-bye-hello-txt ─`, its label naming the session, copied from `v2319-edit-perm-session-rule.txt`) appended under its `2. Cancel` row: a labelled rule is not the input box's border, so the review reads as the dialog.

`v42-ask-review-w40-bar-wrapped--synthesized.txt` is `v42-ask-review.txt`'s dialog re-wrapped to 40 columns, its tab bar hard-wrapped onto two rows, under a prompt and a reply row; `v42-ask-review-w40-bar-scrolled--synthesized.txt` is the same dialog with its rule, tab bar and title scrolled off the top: both read as the review step without tabs.

The `claude--*` files are the `web/src/fixtures/panes/` panes from collie, https://github.com/leftos/collie at commit 82c6bba7, SGR-coloured text under the MIT licence (see `LICENSE-collie` beside them). The exception is `claude--mcp-server-prompt.txt`, a plain-text capture of Claude Code's new-MCP-server dialog taken in this repo.

`claude--suggestion.txt` and `claude--suggestion-typed.txt` are SGR-coloured captures taken in this repo from Claude Code 2.1.325 under ConPTY at 120x40, with prompt suggestions on and `FORCE_COLOR=3`, on a session's second turn: the idle box showing Claude's suggested next prompt drawn dim (`❯ write todo.py`, SGR 2 alone, as the empty box's `Try "…"` placeholder is drawn), and the same session with `hello` typed, which replaced the suggestion with text not drawn dim. The working folder in their banner is a neutral path of the same length in place of the scratch folder they were taken in.

The `claude--draft-*.txt` fixtures and `claude--suggestion-cut.txt` are SGR-coloured captures from Claude Code 2.1.325 under ConPTY at 120x40, scrubbed the same way, of the prompt box holding a draft: a one-line draft (`draft-one-line`), one long line Ink wrapped onto a second row (`draft-wrapped`), two lines joined by a real newline typed with ctrl+j (`draft-two-lines`), ten such lines (`draft-ten-rows`), a draft taller than the box, which scrolls (`draft-scrolled`), a bracketed paste drawn as its `[Pasted text #1 +N lines]` placeholder with default attributes (`draft-pasted`), and a suggestion cut with `…` (U+2026) in its last cell at a 30-column width (`suggestion-cut`).

`claude--draft-tallest-24.txt`, `claude--draft-scrolled-24.txt`, `claude--draft-tallest-30.txt` and `claude--draft-scrolled-30.txt` are the same kind of capture at 120x24 and 120x30, from Claude Code 2.1.325 run with `--safe-mode`: the tallest draft the box draws whole (`line 1` to `line 7`, and to `line 10`), and a draft about twice that tall, which scrolls (`line 8` to `line 14`, and `line 11` to `line 20`).

What the captures measured about the box, which the draft reader and the clear recipe rely on:
- The box draws at most 7 body rows at 24 screen rows, 10 at 30 and 15 at 40; a taller draft keeps that height and shows its last lines. A scrolled box carries no marker, and `❯` sits on the first row it shows, so a box at that height cannot be told from a scrolled one and the reader treats it as not whole.
- The row above the box's top rule carries passing notices (the effort level, `ctrl+g to edit in Notepad`, a plan usage notice) that come and go with drafts of any height; they say nothing about scrolling.

- A row's line-wrap flag does not tell a wrapped row from a real newline: ConPTY repaints some newline rows by autowrap too, so both can carry it. Ink wraps at a word boundary, so a wrapped row can stop short of the box's inner width.
- ctrl+u (0x15) deletes from the cursor to the start of its line; at the start of a line it deletes the newline before it, so a draft of N lines takes 2N-1 presses. At the start of the first line, and on an empty box, it does nothing, and an empty-box press leaves the kill buffer alone. After a press Claude shows `Ctrl+Y to paste deleted text` above the box.
- Down past the last line is harmless and leaves the cursor at the draft's end; ctrl+e moves to the end of a line, ctrl+k deletes to its end.
- A pasted-text placeholder counts as one line: one ctrl+u clears it.
- ctrl+u bytes written together act one per byte up to a 40-byte write; an 88-byte write was dropped whole, so a recipe writes them in small groups.
- Tab accepts a suggestion as plain text, the whole of it, even when the box shows it cut.

`claude--v2.1.329-model-*.txt` and `claude--v2.1.329-effort-status.txt` are Claude Code 2.1.329 screens (120 columns) taken for RT-1984: the `/model` picker and its session-only `s` paths, the effort row moved, the `Switch model?` dialog and its two answers, `More models`, an Esc close, and the picker opened over a running turn (`docs/spikes/composer-commands.md`, "The picker's session-only paths on 2.1.329").

`claude--v2330-ask-review-w54.txt` and `claude--v2330-ask-review-w120.txt` are Claude Code 2.1.330 screens (54 and 120 columns) taken for RT-2035: the review step of a two-question `AskUserQuestion` with both questions answered, which 2.1.330 draws with no `Ready to submit your answers?` row, its options following the answers directly. The working folder in their banner is a neutral path of the same length in place of the worktree they were taken in.

`claude--v2330-ask-review-gutter-w54--synthesized.txt` is the 54-column capture above with its dialog replaced by one from a transcription of the owner's screen, whose long first question wraps behind a `│` gutter: each of the question's rows carries the gutter, which is stripped so the question reads whole. Its bar's two tab labels and its prompt are invented.

`claude--v2330-review-quoted-with-bar--synthesized.txt` is a reply quoting that 2.1.330 review step whole, its tab bar included, above the idle box: a quoted review is transcript, not a dialog. `claude--v2330-review-under-quoted-ready--synthesized.txt` is a reply quoting a 2.1.307 review's `Ready to submit your answers?` row and options above a live 2.1.330 review whose bar has scrolled off the top: the quoted row is not the live step's own, and the live review reads as the dialog.

`claude--v2.1.150-default-mode-bg-shell.txt` and `claude--v2.1.330-default-mode-bg-shell-and-monitor.txt` are Claude Code 2.1.150 and 2.1.330 screens (120 columns) taken for RT-548: a background shell with the footer the CLI draws when it shows no mode glyph (`  1 shell · ↓ to manage`), and a shell with a monitor under the manual mode's footer (`⏸ manual mode on · 1 shell, 1 monitor · ↓ to manage`).

`claude--v2.1.330-slow-first-token-5s.txt` is the 2.1.330 session captured for RT-1271 5.6 s after Enter with the first token held back: the spinner with no details (`✢ Spinning…`) and the footer counting a shell and a monitor (`⏸ manual mode on · 1 shell, 1 monitor · esc to interrupt · ↓ to manage`).

`claude--v2.1.330-subagent-running-past-1m.txt` and `claude--v2.1.330-subagent-running-past-2m.txt` are Claude Code 2.1.330 screens (120 columns) taken for RT-548 63.6 s and 126.4 s after a prompt started a subagent held open for 150 s: the agents panel's running row `◯ general-purpose  Long wait 1m 3s · ↑ 50 tokens`, and the same row at `2m 5s · ↑ 50 tokens`, under the footer `⏸ manual mode on · ? for shortcuts · ↓ to manage`.

`claude--v2330-ask-preview3-first.txt` is a Claude Code 2.1.330 screen (120 columns) taken for RT-525: a one-question `AskUserQuestion` whose three options carry previews, the cursor on the first, its preview box drawn right of the options and `Notes: press n to add notes` under it. The preview question reads as a Question prompt whose `preview` is the box's text.

`claude--v2330-ask-preview3-digit-2.txt` is the same dialog after the digit 2: on a previews step a digit only moves the cursor, so the second option and its preview show and the dialog stays up.

`claude--v2330-ask-preview-multi-q1.txt` and `claude--v2330-ask-preview-multi-q2.txt` are the two questions of a two-question `AskUserQuestion` whose options carry previews, as Claude Code 2.1.330 draws them with a tab bar and `Tab to switch questions` in the footer; the second is drawn after the first is answered.

`claude--v2330-ask-preview-multi-review.txt` is that dialog's review step, which draws no preview and reads as the usual Review prompt.

`claude--v2330-ask-preview-first.txt` and `claude--v2330-ask-preview-down.txt` are a one-question previews dialog as Claude Code 2.1.330 draws it, before and after one Down: a six-row preview on the first option, a five-row one on the second.

`claude--v2330-rewind-picker-code.txt` is a Claude Code 2.1.330 screen (120 columns) taken for RT-2164: the Rewind picker after a turn that changed code (`WRITEFILE please create cats.md` with `cats.md +3`, then `say ok` with `No code changes`), the cursor on `(current)`, under the footer `Enter to continue · Esc to cancel`. The picker reads as an Overlay prompt whose options are its messages, `(current)` and Close.

`claude--v2330-rewind-picker-code-up2.txt` is that picker after two Ups, the cursor on the code-changing message.

`claude--v2330-rewind-picker-up.txt` is the two-turn picker of the 2026-11-22 captures after one Up, the cursor on its second message; its numbers count the visible window only.

`claude--v2330-rewind-confirm-code.txt` is the choice screen for that code-changing message: `Restore to the point before you sent this message:`, the message and its age behind `│`, the `The code will be restored -3 in cats.md.` line, the six rows from `Restore code and conversation` to `Never mind`, and the `⚠` warning. It reads as an Overlay prompt whose options are the numbered rows and Close.

`claude--v2330-rewind-confirm-code-down.txt` is the same choice screen after one Down: the cursor on `Restore conversation` and, on the line that follows the cursor, `The code will be unchanged.` The prompt keeps its identity across the move.

`claude--v2330-rewind-enter-current.txt` is the idle box after Enter on `(current)`: the picker closed with the conversation as it was, no other screen shown and no prompt to read.

`claude--v2330-rewind-restored-conversation.txt` is the box after `Restore conversation`: everything above it cleared, the rewound prompt `❯ WRITEFILE please create cats.md` held as an editable draft, and `cats.md` still in the repo.

`claude--v2330-rewind-restored-code-and-conversation.txt` is the same box after `Restore code and conversation`, with `cats.md` deleted.

`claude--v2339-ask-*.txt` are Claude Code 2.1.339 AskUserQuestion screens (147 columns) taken for RT-2359, cut to the dialog under a stand-in header: one question (`solo`, `solo-down`, the cursor on `Type something else` and with `hello` typed in it), a card of two (`multi-q1`, then the multi-select second question first shown, ticked, with the cursor on its field, on `Next`, and with a typed answer ticked), the review (`Header:  answer` rows, no title), and a question long enough for the `│` gutter. 2.1.339 draws an `Ask · <header>` or `Ask  <header> ✔   <header>   Submit` bar, `Type something else`, no `Chat about this`, and a footer opening `↑/↓ to navigate · `.

`claude--v2346-*.txt` are Claude Code 2.1.346 screens (120 columns) taken for RT-2368. That version draws every dialog footer's key hints lowercase, and its paths and status rows here are neutral stand-ins (`~\dev\probe-repo`), not the owner's setup.

The questions are `ask-solo`, `ask-multi-q1`, `ask-multi-q2`, `ask-multi-q2-ticked` and `ask-review`. `permission` is the permission dialog, whose footer reads `tab to amend · ctrl+x r to report unwanted prompt · esc to cancel`. `trust` is the trust dialog and `mcp-server` the single-server MCP prompt, whose footer reads `enter to confirm · esc to reject`.

`plan` is the plan dialog and `transcript` the transcript view. `rewind` is the rewind picker (footer `↑/↓ to navigate · enter to continue · esc to cancel`) and `rewind-restore` its choice screen. `btw-pending` and `btw` are /btw while pending and once answered (footer `c to copy · f to fork · esc to close`).

`claude--v2358-*.txt` are Claude Code 2.1.358 screens taken for RT-2510, each named with its width in columns (`-w45` to `-w90`), and `c2.1.358-*.txt` are the same screens with the owner's `ui-themes` mod loaded. In a narrow terminal that version drops whole key hints from the front of a question's footer and wraps the `Ask` bar between its tabs.

The `ask-` screens are a card of three questions (`three-`), one of four (`four-`), a single question (`single`), a multi-select one (`multi`) and a card with a multi-select second question (`mixed-`), with the cursor on an option, on `Type something else`, on `Submit` or `Next`, or on the review. `permission-bash` is a shell command's permission dialog and `plan-approval` the plan dialog, both at 59 and 90 columns.

`claude--v2358-queued-*` (Claude Code alone) and `c2358-queued-*` (with the ui-themes mod) are Claude Code 2.1.358 screens, at 60 or 120 columns (`-w60`, `-w120`), of messages queued while a turn runs: each kind alone and several together, a cut one, a reply quoting a queue, Up pulling the queue back, and a prompt just delivered. In the Up captures `-before` is the queue before Up and the unsuffixed file what Up left; `-after` is the screen once the queue has drained.

Each of these `.txt` files has a `.filled` sidecar: one line with a `#` or `.` for each row, saying whether the row's first cell has a background of its own, which the queue reader needs and plain text loses. The tests in the Claude plugin's `dialogs/tests/queue.rs` read the pair.

`claude--v2358-compact*` (Claude Code alone) and `c2358-compacting-*` (with the ui-themes mod) are Claude Code 2.1.358 screens of a `/compact`, at 49 or 119 columns: its spinner row while it runs, `-compacting-retry-` while an API error is retried, `-compacting-auto-verb-` the ordinary verb an automatic one ends on, `-compacting-queued-` a message queued while it runs, and `-compacted-idle-` the prompt box once it is done.

Each has a `.filled` sidecar as the queue captures do, since the running `/compact` is told from other rows by its background. A row the coloured recording did not reach is marked as the look draws it elsewhere: a prompt's row has a background, any other has none.

The tests in the Claude plugin's `dialogs/tests/compaction.rs` and the daemon's `server/chat.rs` read them.

`screen/rules.rs` and `screen/dialogs.rs` load each file with `include_str!` as one screen (`screen/fixture_screen.rs`): its lines are the rows, fed to a grid wide enough for the widest of them.

`every_fixture_reads_its_state` pins the state each one must read as, and `every_fixture_reads_its_dialog` the input box and dialog the chat reads off it; a capture whose state changes upstream is replaced with a fresh one, never reinterpreted by editing the rule table or the parsers.
