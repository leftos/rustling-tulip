# Transcript panes: Chat | Log formatting

Issue: RT-2310. Mock: [canvases/transcript-format/index.html](canvases/transcript-format/index.html) (lane B is the Log look, lane C the Chat look).

## Context
Subagent and dispatch-run follow panes draw their transcript as plain mono lines (`transcript_view.rs` → `TranscriptLine`): one colour for calls and answers, no spacing, long `cd <worktree> && …` commands running off the edge. The user wants them to stop reading as a wall of text. Owner rulings:
- A per-pane, remembered **Chat | Log** switch in the follow pane's header; **Chat is the default**.
- **Chat** draws the transcript with the Chat pane's own rows (markdown answers, tool cards, Compact run folding, final-reply box), read-only; it follows the global Compact/Comfortable `chat_mode`, and the header's Compact button shows in Chat and toggles that same setting.
- **Log** is restyled (lane B): status-coloured `●`, bold tool name, `cd X &&` folded to a faint short cwd + ` › `, output in a left-ruled wrapped block (first 5 lines, then a clickable `+N lines`), danger-coloured errors, answers in the UI font with markdown, gaps between entries.
- Every transcript feature keeps working in both modes: selection, Ctrl+C and copy-on-select, Ctrl+hover/click links resolved against the run's worktree / subagent's session, Ctrl+Shift link menu, follow-bottom, hidden/ended/gone notes, stats line, subagent header.

One deviation from the mock: the Log call line **wraps** (hanging indent) instead of ellipsising, so the whole command stays selectable and its paths Ctrl-clickable.

## Approach
Six steps, each landing on `main` as its own commit and each leaving the client shippable: steps 1 to 3 change nothing visible, step 4 restyles the log, step 5 adds the switch, step 6 persists it and makes Chat the default.

**Persistence** — a display preference, so it lives in `native-ui.json` beside `session_views`/`chat_mode` (`sidebar.rs`), not in the daemon-owned grid layout: `UiState.transcript_views` (`#[serde(default)]`), shape `{"<layout host key>": {"<pane id>": "log"}}`, Chat never written, tolerant deserialize mirroring `SessionViews`; pruned in `prune_kept_runs` (`dispatch_view.rs`) once the layout has arrived; rekeyed beside `chat.rekey_pane`. Old files load empty (additive, no migration needed).

**Row reuse** — `Transcript` becomes `{ log: ChatLog, docs: AnswerDocs, ended }` (`ChatLog::reset/upsert/toggle_expanded`; `TRANSCRIPT_CAP` folds into `DISPLAY_CAP`). `AnswerDoc`/`refresh_docs` move out of `SessionChat` (`chat_view.rs`) into a shared `AnswerDocs`. Row functions (`chat_column`, `chat_row`, `run_row`, `script_row`, `script_cards`, `summary_view.rs`) take a borrowed `ChatRows { log, docs }` instead of `&SessionChat`. `RowLook.session_id` becomes `owner: RowOwner::{Session(id), Transcript(pane)}`; card/run/stretch toggles dispatch on the owner; a transcript look turns off Tail, Show all and `session_chat`.

**Selection** — both modes use entry-keyed `Units`: Chat via `Units::build` (`chat_select.rs`), Log via a new `Units::from_log` (answers reuse `entry_parts`; new `UnitSource::LogCall`, `LogOutput{line}`, `LogNote`). Retired outright: `TranscriptLine`, `LineKind`, `transcript_lines`, `transcript_keys`, `Units::from_transcript`, `UnitSource::TranscriptLine`, `tool_line_at`, `toggle_to_undo`, `transcript_rows`' `line_underline`. Copy text drops the `●`/`⎿` glyphs.

**Links** — no new `LinkRoute`: a transcript answer uses `LinkRoute::Chat`, and the row owner (`RowOwnerKey::Transcript(pane)`) sends its file links to `RootView::transcript_file_link`, which opens them as a Ctrl+click on that path in the transcript does (`open_transcript_terminal_link`, `transcript_link_base`). Answer links stay always-underlined; other text links stay Ctrl-only. The Ctrl+hover underline moves into `SelectDraw.underline` (`text_select.rs`) so every selectable text gets it.

**cwd folding** — `shell_lines::leading_cd(summary, family)` (reuses the `Splitter`; only `cd <word> &&`) and `short_cwd` (last two components) applied to the call's one-line summary.

## Steps
1. **Transcripts on `ChatLog` + shared `AnswerDocs`** (no visible change). Files: `transcript_view.rs`, `chat_view.rs`, `dispatch_view.rs`, `subagent_view.rs`. Proof: existing `ui_transcript`, `ui_subagents`, `ui_dispatch` unchanged; updated `transcript_view` unit tests.
2. **Generalise rows and links** (no visible change): `RowOwner`/`RowOwnerKey`, `ChatRows`, owner-aware toggles (`toggle_row_card`, `toggle_row_run`, `toggle_row_stretch`), the `Painter` and `linked_text` owner, `transcript_file_link` and `chat_link_terminal`. Proof: `ui_chat`, `ui_summary`, `ui_links`, `ui_phone*`, `ui_viewer*` unchanged.
3. **Log model (pure; lands with step 4, its only user)**: `leading_cd`, `short_cwd`, `transcript_view::log_rows` → `LogRow::{Answer, Call{status,name,cwd,rest,shown,more}, Note}`, `Units::from_log`. Unit tests: `leading_cd_folds_a_posix_cd_and_keeps_the_rest`, `leading_cd_ignores_a_cd_without_and`, `short_cwd_keeps_the_last_two_components`, `log_rows_cut_output_to_five_and_count_the_rest`, `log_units_key_calls_and_outputs_by_entry`.
4. **Restyled Log as the only mode**: new `transcript_log_view.rs`; click toggling via `transcript_click_toggle` (click count 2 undoes); driver ids `transcript-call-/out-/more-{pane}-{id}` (column ids `dispatch-log-*`, `subagent-log-*` kept); retire the old line model. Rewrite expected strings in `ui_transcript`/`ui_subagents`/`ui_dispatch`; add `a_log_call_shows_its_short_cwd_and_a_status_coloured_dot`, `plus_n_lines_expands_and_collapses_the_output`, `failed_output_draws_in_the_danger_colour`, `a_log_answer_draws_markdown_and_its_file_link_resolves_against_the_worktree`, `copy_leaves_out_the_glyphs`, `one_click_on_a_tool_line_toggles_it_and_selects_nothing` (checks GPUI click order first). Docs: native-client.md transcript paragraphs; testing.md shot captions.
5. **Chat mode + header switch** (in memory; Log still default): `transcript_views` map on `RootView`; Chat look (owner Transcript, selection on, finals, `chat_max_width`, global `chat_mode`) inside the shared `log_column`. Header: `pane_buttons` (`grid_view.rs`) adds `transcript-view-chat|log-{pane}` + `compact_toggle` in Chat; widths in `cluster_item_widths`; overflow rows in `pane_menu.rs`. New `tests/ui/ui_transcript_chat.rs`: switch on run and subagent panes; chat rows without composer/cards/Tail/Show all; Compact toggles the global mode; card opens on click only; drag + Ctrl+C; Ctrl+click path in a card resolves against the worktree; answer file link against the run worktree and against a subagent's session folders; notes and stats kept; narrow pane moves the switch to overflow. Docs: native-client.md "Chat and summary panes".
6. **Persist and make Chat the default**: `UiState.transcript_views` + pruning; Log specs seed it via a fixture helper. Unit tests `transcript_views_load_empty_from_an_older_file`, `a_malformed_transcript_view_entry_is_dropped`, `chat_is_never_written`; specs `a_follow_pane_opens_in_chat`, `a_panes_log_choice_survives_a_restart`, `a_popped_out_follow_pane_keeps_its_mode`. Shots: `dispatch`/`subagents` show Chat; new `dispatch-log` view. Docs: on-disk.md, native-client.md, testing.md, CLAUDE.md shot view list, `tools/test-map.json` rows for new files, architecture.md Task Index row "transcript pane view toggle"; CHANGELOG Unreleased bullet.

## Risks
- GPUI click order (child `on_click` before the column's `on_mouse_up`) — proven first in step 4.
- Open cards are per transcript, so two panes on one run share them (as today).
- The extra header segment moves narrow-header collapse points; `ui_dispatch` narrow specs may need new widths.

## Verification
- Each step: `.\rt.ps1 clippy`, then `.\rt.ps1 test` (full suite incl. driver specs and phone checks), plus the named specs red→green where new.
- Visual: `.\rt.ps1 native-shot dispatch`, `subagents`, `dispatch-log`, `chat`, `chat-compact`; Read the PNGs and show before/after.
- Live: rt-driver `launch` with a followed run, `batch` screenshots of Chat, Log, toggle, Compact, a click-expand and a Ctrl+click.
- `.\rt.ps1 native-e2e -Test e2e_dispatch` for the live run transcript.
