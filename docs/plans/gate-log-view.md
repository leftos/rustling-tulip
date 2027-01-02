# Gate log view: an outline beside the log

Design for RT-2596: a gate log tab that shows the command's output and why a run failed, instead of the raw end of the file. Owner ask: a better way to view gate logs.

## Problem

Every line of a gate log is a stamp, a tag and text (gate's `docs/design.md`, "Log and tail"). The tag is `out` or `err` for the command and `gat` for the gate, and most lines of a large log are the gate's process lines (`spawn pid=`, `exit pid=`).

The tab today asks for the raw file's last 64 KiB (`TAIL_CHUNK` in `crates/daemon/src/file_tail.rs`) and keeps 2,000 lines (`MAX_LINES` in `apps/native/src/chat_tail.rs`). Process lines fill both, so a failed run often opens with neither its failure nor the command's output in it.

## Rulings (owner)

- **Layout**: an outline beside the log, lane B of [canvases/gate-log/index.html](./canvases/gate-log/index.html). The side list holds the run's stages with how long each took, its failures with when each happened, and the programs that used the most CPU. A click on a stage or a failure goes to its lines.
- **Release**: vNext.

## Decisions (orchestrator, open to the owner)

- **Where it opens**: a failed run opens at its first failure; any other run opens at its end and follows it, as today.
- **A failed run with no failure found** opens at the end of the command's output, and the Failures heading reads "None recognised". The pattern list can only be best effort, so the view never says a failed run has no failure.
- **A narrow tab**: under 720 px of tab width the side list is hidden, and an Outline button in the header opens it over the log. A click in it goes to the lines and closes it.
- **Process lines are never listed.** Most CPU is what they are good for; the raw file is one click away (Open in default app, Copy path).
- **Times** are since the run's first line, at the start of each second that has lines. Times never run backwards in the margin: a line stamped earlier than the one above shows none.
- **`err` is not an error.** No colour comes from the tag: cargo, nextest and prek write everything to stderr. Only a recognised failure is drawn in the danger colour.
- **The gate's own notes** (`gat` lines that are not process lines) stay in the log, muted. Repeats of one wait ("still waiting for …") fold to the newest.

## What the daemon reads

The daemon reads the log from its start, once, in chunks on a blocking thread, then each append. It keeps an index, not the text: for each line that is not a process line, its byte offset, its time and its kind. The index, the outline and the client's numbering all count those lines only.

A log that is replaced, shrinks or comes back is read again from its start, as `TailGateLog` resets today.

**Stages**, each present only when its marks are:

| Stage | Begins | Ends |
|---|---|---|
| Waited for a builder, a slot or the work folder | a `gate: waiting for` or `gate: remote waiting for` line, or its `still waiting` form, before the command | the next `gat` line that is no such line |
| Set up (builder's name) | `gate: preflighting` | the command's first `out` or `err` line, or `; running here` |
| Command | an `out` or `err` line | the verdict line, or the next stage |
| Brought results back | after the command, a `gat` line that names outputs or a sync-back | the verdict line |

The run is in one stage at a time, and each stage is listed once, where it first began, with the time of all its stretches together: a wait for a slot in the middle of the set-up counts as waiting, and the set-up goes on after it.

**Failures**: a line of the command that matches one of these, titled by what it names, the same title listed once (nextest prints a failed test again in its summary):

- nextest's `FAIL [`, `TIMEOUT [`, `ABORT [` and signal lines: the test's name (a `TRY n` row only after the `Summary [` row, since a retry may pass)
- rustc and clippy's `error:` and `error[E…]:`: the message
- `error CS…` and `: error `: the message
- `test … FAILED`, pytest's `FAILED …` and the .NET runner's `Failed … [12 ms]`: the test's name
- a prek hook's `Failed` row: the hook's name
- the gate's own `gate: TIMED OUT`, `STALLED`, `BACKSTOP`, `TRANSFER TIMED OUT` and `TRANSFER FAILED` at the start of a `gat` line's text

Lines that only sum up (`error: test run failed`, `error: could not compile`, `error: aborting due to`) are failures only when nothing was found before them.

The list stops at 200 failures and says so. A failure's block runs to the next line that starts a result of its own, at most 60 lines, and is what the view marks.

**Most CPU**: the `gate: cpu by program:` line, at most five programs. A run still going, or one that ended without the line, has none.

## Protocol (additive, no version bump)

Behind a new feature string, `gate_log_view`, listed only with `gate_log_tail`. The run key is `pid` and `started`, never a path, as for `TailGateLog`, and the lookup and its refusals are the same.

- `ViewGateLog { pid, started, request_id? }` and `UnviewGateLog { pid, started }` start and stop a view.
- `GateLogOutline { pid, started, begun_at, stages, failures, more_failures, programs }`: whole each time, sent after the first lines and then at most once a second while it changes.
- `GateLogLines { pid, started, first, lines, total, reset, request_id? }`: a run of numbered lines, each with its time since the start, its kind and its text, and how many lines the log has. The daemon sends the newest ones unasked, at most 1,000 a time: once it has read to the log's end, and then after each append. A client that sees a gap asks for it.
- `ReadGateLogLines { pid, started, first, count, request_id }` asks for a range, which the daemon reads from the file by its index. At most 1,000 lines and 256 KiB of text a message, so an answer can hold fewer lines than asked for. A `reset` has the client drop the lines and the outline it holds.

The kind is an enum with a `#[serde(other)]` unknown variant. A line's text is cut at 4,096 characters. A client on a daemon without the feature keeps today's tab; the raw messages stay for it.

## Client

The model is plain Rust in a file of its own: the outline, the line ranges held, which range to ask for next, and the place to open at. The tab draws a `uniform_list` over the full line count and asks for the lines that come into view, so a long log scrolls from end to end.

Follow, the state chip, the banners, Copy path and Open in default app stay as they are.

## Find

The header's Find opens a box over the log's top right, as the file viewer's does. `FindInGateLog { pid, started, query, from, request_id }` has the daemon search the indexed lines from `from` on, without regard to case, and answer with the numbers of the matching lines, at most 1,000, whether there are more, and how far it searched, so a growing log is searched on from there. The view marks them and steps through them, asking for the lines it does not hold. A newer query replaces one still waiting; one already running finishes first, and the log's new lines wait for it.

## Steps

- [x] Daemon: the index, the outline and the messages (RT-2598)
- [x] Client: the view, its outline and the narrow layout (RT-2599)
- [x] Client: links in the lines, and lines wider than the tab (RT-2602)
- [x] Find, daemon: the search message (RT-2600)
- [ ] Find, client: the header's box and its keys (RT-2600)
