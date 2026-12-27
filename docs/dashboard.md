# Dashboard

One view of every live agent session, so the user learns what each one is doing, what it has done and what it waits on without opening its terminal. The native client draws it as a tab; the daemon feeds it session facts, recent work, two-hour activity tracks and summaries from a summarizer service.

The tab's own drawing rules (opening, the view toggle's keyboard stops, the facts store, repaint cadence) are in [native-client.md](./native-client.md) ("Tab layouts", "Dashboard", "Settings", "Notifications"); this doc holds what the Dashboard shows, where each field comes from and what the summarizer does. Task Index rows in [architecture.md](./architecture.md) name the files for each kind of change.

Mocks that set the look: [plans/canvases/dashboard/index.html](./plans/canvases/dashboard/index.html) (the By status view, dense rows), [plans/canvases/ops-tower-absorb/ot-dashboard-additions/index.html](./plans/canvases/ops-tower-absorb/ot-dashboard-additions/index.html) (the By repo view) and [plans/canvases/dashboard-compact/RECIPE.md](./plans/canvases/dashboard-compact/RECIPE.md) (Compact).

The summarizer's prompt evidence is [spikes/waiting-alerts.md](./spikes/waiting-alerts.md) and its provider measurement [spikes/local-summarizer.md](./spikes/local-summarizer.md). The status source is [plans/hook-status.md](./plans/hook-status.md).

## Rulings

Owner rulings the design rests on:

- **Layout**: dense rows. One two-line row per session (session, Linear issue, what it runs now, summary, agents, context, 10-minute activity, runtime and last activity, cost), questions and permissions answered inline, subagents, gates and background shells nested under a working session, and a drawer per row with the running summary timeline, the prompt and recent work.
- **Refresh**: a summary on every stop, and every 3 minutes while a Dashboard is watched for a running session whose transcript grew.
- **Placement**: the Dashboard is a tab; a rail button or shortcut opens or focuses it.
- **Needs You**: both stay. The Dashboard groups needs-you sessions among the rest, and the Needs You rail panel stays as the compact always-visible list ([plans/needs-you.md](./plans/needs-you.md)).
- **Answering**: a waiting row shows the question's options as buttons that answer it, driven by the hook's structured question data, falling back to `Go to pane` when the options cannot be mapped to keys safely.
- **Cap**: a daily summarizer cap, editable in Settings; the default is under "Privacy, cache, cap and fallbacks".
- **Provider**: the summarizer's provider follows the smoke of a local small model against Claude Haiku at minimum effort with no thinking.
- **By repo is the default view**: lanes per repo, ops-tower's home layout, with a need-you band on top. The lanes carry no questions of their own; a repo lane carries a plan strip. By status (dense rows) is the header's second view.
- **Two-hour activity track**: in. It needs a per-session status-change log that survives a daemon restart, or shows a hatched "no record before HH:MM · the daemon restarted" stretch; dispatch rows read from the dispatch run folder.

Each neighbouring feature has its own design; the Dashboard consumes what it publishes:

- **Plan tab** (the Linear board): a repo lane reads its board for its plan strip; the No live agent table does not ([native-client.md](./native-client.md) "Plan").
- **Gates**: gate ticks and gate rows read the daemon's gate reader ([native-client.md](./native-client.md) "Gates", [architecture.md](./architecture.md) "Gates view").
- **Accounts**: the accounts card reads the fleet verdict ([architecture.md](./architecture.md) "Claude accounts").
- **Costs**: with a Costs tab on This PC the header's Today figure is the subscription share with the API-equivalent sum muted beside it; a host without costs shows the API-equivalent sum alone ([native-client.md](./native-client.md) "Costs").

Decisions that are the project's, not the owner's, say so where they stand.

## Layout

Three views of the same sessions, switched by the header's toggle: **Compact**, **By repo** (the default) and **By status**. The switch is remembered per client in `native-ui.json` (`dashboard.view`: `"repo"`, `"compact"` or `"by_status"`); a missing key, a non-string or an unknown value loads as `"repo"`, with the rest of the file loading.

### Header strip

One band at the top of every view: the title, count pills (`N need you` in the asking colour, then working, idle, done), the day's figures (`Today $X API-equiv`, tokens, commits, issues Done), one progress bar per Linear release the listed sessions' issues belong to (`vNext 11/18`), the Linear sync age (`Linear · 1m ago`, in the danger colour with its age when Linear is unreachable) and the three-way `Compact | By repo | By status` toggle.

In a narrow view the day figures drop first, then the pills drop out of sight one whole pill at a time, so the toggle stays visible and no pill shows cut off. The toggle is one keyboard stop, described in [native-client.md](./native-client.md) ("Tab layouts").

The figures, release bars and sync age stay hidden while the day's totals are zero and the Linear sync time is unset; the issues Done figure is shown once Linear has synced or when it is above zero.

### Compact

Every container is one block and nothing scrolls. It draws under the header and queue strips, with no column header.

- **Blocks**: one per sidebar container (a repo or a workspace, plus a folder container tagged `FOLDER`) with at least one listed session, in the sidebar's order. A block is a repo cell on the left spanning its sessions (icon, name, a `REPO`, `WORKSPACE` or `FOLDER` tag, the live session count, a tally per state), then one row per session, then a wrapping cell of chips.
- **A row**: status glyph, label, state word, now line (stuck flags first), issue key when the session has one, age. A now line that repeats the state word is not drawn.
- **Chips**: one per agent-tree node (subagents, background shells, gates, monitors and dispatch runs), depth first as By status nests its rows; a finished chip is muted and a failed one is in the danger colour.
- **Ended sessions** never get rows: they show as `+N ended` in the block's fold row.
- **Past the view's height it folds**: the height is estimated, and while it exceeds the view the block with the most foldable sessions (Idle with nothing of their own running, at least two) folds them into its fold row as `+N idle` with their labels. Waiting, working and unseen-finished sessions never fold.
- **Narrow widths drop parts in order**: the issue key, then the age, and below that the chips move under the session cell.
- **Sizes follow the UI text size.**
- **A click on a row** shows the session's pane. A waiting row does not answer from the row: answers stay in By status and the band. A queue chip's click opens By status scrolled to that row.
- **With no agent listed** it draws `No agents running.`

### The needs-you count

The rail button's and the tab's badge, the `need you` pill, the footer's `N need you` and the taskbar badge count the waiting sessions. The accounts card adds one only while every account is dry (blocked now), not while the accounts merely run dry later at the current pace (the project's decision).

### By repo

**Need-you band**, two columns, washed in the asking colour while the needs-you count (with the accounts `+1`) is above zero:

1. **Need you**, longest wait first: per waiting session its glyph, label, repo, state and age, and its ask block with the answer buttons (see "Inline answers"). `No agent is waiting.` when empty.
2. **Accounts**: the card from the accounts feature's fleet verdict: its title (`Accounts run dry Fri 23:22` in the warn colour with `in <span>` and `for <span>`, or `All accounts blocked now` in the danger colour with `until HH:MM` and `in <span>`), the forecast line, and `Open accounts`, which opens the footer accounts popover. `The accounts last the week.` when nothing is due. It reads the footer accounts chip's host.

A run-dry card with no waits leaves the band neither washed nor calm. When nothing waits and the accounts last, or there is no card, the band is calm (no wash).

**Lanes**: a `Lanes · N with a live agent` heading with the track legend (working, asking, idle, finished, gate hold) and `Show all lanes`, then one lane per repo or workspace with a listed session, in the sidebar's sort:

- **Lane head**: the repo's swatch and name, `N live · M sessions`; the **activity track** chart: one thin two-hour bar per session (labelled by its issue key, else its label) and per dispatch run (labelled by its title, in lilac), over an axis from two hours ago to `now`; and the caption.
- **Caption**: none until a bar of the lane has a recorded stretch; then `busy <span> of 2h` (the union of the lane's working stretches), then `gate held now` or `last gate <age> ago`; `since HH:MM` first when the record starts inside the window; `idle for 2h` when nothing ran.
- **Plan strip** (a git repo of This PC's with a Linear team, while the board is good; a stale kept board still shows; none for a workspace, a plain folder, another host or a repo with no team; a faded lane shows it faded): `To do {n}`, up to three To do issues in board order (priority mark, identifier, title; a click opens the Plan tab), `+{n} more` counting every To do issue not drawn, and `Open plan`.

  Below 850 px of Dashboard width it names one issue, below 760 none (and no `+{n} more`). The click rules are in [native-client.md](./native-client.md) ("Tab layouts").
- **Sessions**: one row per session: glyph; label and branch; the Linear issue line and title; the state word, its age and stuck flags over the now line (a waiting session's reads `Answer in Need you above`); context; run and last activity; cost. A working session's agent tree nests under it (subagents, dispatch runs tagged `dispatch`, background shells, gates), as in By status.

**No live agent**: a table of the repos and workspaces with no listed session, one row each by name. `Show all lanes` adds a faded lane for each of them above the table.

A click on a session row switches to By status (saved), opens that row's drawer and scrolls the row to the top of the body with the drawer under it, since lane rows have no drawer of their own (the project's decision).

### By status

In By status the two-hour track sits beside the 10-minute bars as a `Last 2 h` column (a session's own bar and a short caption, `busy 46m · in gate`); the queue strip also carries the accounts chip (the project's decision).

#### Queue strip

Under the header, while any session waits: one chip per waiting session, longest wait first, each with the asking glyph, the issue key (else the session label), the prompt on one line (a permission reads `<tool>: <command>`) and its age, then the accounts chip (`Accounts dry Fri 23:22 · in <span>`, `All accounts blocked · until HH:MM` or `All accounts blocked`; a click opens the accounts popover).

The strip also shows when only the fleet is blocked now. A click on a session chip scrolls its row into view; in Compact it opens By status scrolled to that row.

The waits come from `needs_you::rows` (`apps/native/src/needs_you.rs`), so the band, the queue, the Needs You panel and the Needs you group agree on who waits and in what order.

#### Rows

A sticky column header, then one group heading per group (`Needs you 2`), then one row per session, two lines high:

| Column | Line 1 | Line 2 |
|---|---|---|
| (glyph) | the status glyph (`status_glyph.rs`) | |
| Session | the session's display label | the container's name in its accent, then the branch in mono |
| Linear | the issue key, its state (icon and name) and priority bars | the issue title |
| Now | the state word (Question, Permission, Working, In gate, Idle, Finished, Exited 0, Error) and the time in it, then any stuck flags (`⚑ 3 tool calls failed in a row`) | the **now line** (below) |
| Summary | the newest summary line | the one before it, after its window label (`5–15m`) |
| Agents | `1 sub (1 live) · 1 dispatch · 2 bg`, or `—` | |
| Context | a bar and the percentage, drawn hot past 80%; for a model whose window is not known, the tokens alone (`842`, `52k`, `1.2M`), with no bar or empty track and never hot; `—` before the first reply | |
| 10 min | ten one-minute bars of tool calls, oldest first; a quiet session draws them faint | |
| Last 2 h | the session's activity track | its short caption |
| Run · last | the runtime since the session started | time since its last activity |
| Cost | the session's cost in dollars | its input tokens |

As the view narrows the columns drop, so it never scrolls sideways: the two-hour track below 1620 px, Summary below 1470, Linear below 1270, the 10 min bars below 1120, Agents below 1020, Context below 850 and Cost below 760 (`visible_columns` in `dashboard_rows.rs`). By repo's lane rows drop Context and Cost at the same widths. A nested row's stuck flag is drawn whole, its task text giving up the room.

A waiting row is washed in the asking colour with an asking stripe on its left edge.

#### Grouping and order

**Needs you** (status `AwaitingInput`, or `Idle` when the Answer rule holds: summary kind `needs_answer` and made at or after `status_since`, the shared function `needs_you::is_answer`), **Working** (status `Working` or `Spawning`, or `Idle` with `background`), **Idle** (the rest of `Idle`), **Done** (`Stopped` or `Error`, or `Idle` with an unseen turn). Ended sessions are in Done and are not waits.

An `Idle` session takes the first group that fits, in the order Needs you, Working, Done, Idle. Needs you runs longest wait first, as the Needs You panel orders its asking rows; the other groups newest first by last activity, else `status_since`, else `started_at`.

### The now line

The **now line** says what a session is doing this second, highest rule first:

1. Waiting on the user: the pending prompt on one line, as the Needs You panel words it (`detail_of` in `needs_you.rs`).
2. Working, held by a gate: `In gate · <kind> <index>: <command>`, or `Queued for gate · #n`. A held claim comes before a queued ticket.
3. Working on a running subagent's result: `Waiting on subagent "<description>"`; with no running subagent, on a linked dispatch run's: `Waiting on dispatch run "<title>"` (kind `waiting_on_subagent`). An `Idle` session whose linked run still runs reads the same, dated from the run's start. A running subagent comes first, at any depth of the tree.
4. Working with an open tool call: `Running <tool> · <age>: <command>`, the oldest open call, whitespace collapsed and cut at 80 characters.
5. Working with only background work running, or idle with the snapshot's `background` flag: `Waiting on a background task`.
6. Working otherwise: `Thinking`.
7. Idle with an unseen turn: `Turn finished · not looked at yet`.
8. Idle otherwise: the newest summary's headline, else `Idle`.
9. Ended: `Session ended · exit N`, or `Session ended` when there is no exit code.

A `Spawning` session reads `Starting`. A row in the Needs you group by the Answer rule (status `Idle`) reads `Idle` and its summary headline, even when its turn has not been looked at.

The daemon words rules 2 to 6 (ages `<1m`, `5m`, `1h05m`, in whole minutes) in `crates/daemon/src/dashboard/now.rs`. Rules 1, 7, 8 and 9 reach the client as kind `unknown` with empty text and `since` = `status_since`, and the client words them (`dashboard_rows.rs`). For the agent tree of a session that is not running, Running and Queued subagent and shell nodes are forced to Finished, worded `finished`.

### Nested rows

Under a Working row, and in By status under any row whose drawer is open, one row per node of its agent tree below the main agent, indented by depth with a `└` branch.

A row shows the node's glyph and name (a subagent's description, a dispatch run's title with a `dispatch` tag, `bg shell <id>`, `Monitor <id>`, `In gate · heavy 1`), a subagent's model and effort after its name when known (`Opus 5.5 · high`), and what it runs now or its task (`Running Bash · 1m: <command>`, `finished · 2 findings, both fixed`, `exited 1 · 12m`), its own stuck flag, and its age.

In By status a dispatch run's row also carries its own activity track, a bar without the caption. Finished subagent and shell nodes stay listed, dimmed, while their session's turn lasts.

A dispatch run's node (key `dispatch:<run id>`, kind `dispatch`) is listed after the subagents and before the shells, even when the session has no transcript reading; it reads `running` (`stopping` while a Stop is in flight) until the run's stream ends, then `finished`, and leaves when the run leaves the daemon's run list.

Subagents get no activity tracks; sessions and dispatch runs do.

### Inline answers

Under a waiting row in By status, and in the band's Need you column in By repo, an ask block: `Question ·` or `Permission ·` and the prompt's text; for a permission, the command in a mono box; then one button per choice, the first one primary, and a ghost `Go to pane` button last. The block's labels are `Question ·`, `Permission ·`, `Plan ·` and `Waiting ·`, and a permission reads `Allow <tool>?`.

The button rules (hints, the permission buttons, which prompts get buttons, option tooltips) are in [native-client.md](./native-client.md) ("Tab layouts").

A choice button sends `AnswerPrompt { session_id, since, choice, request_id }`.

The daemon types the answer only while the session still waits on the same prompt (same `status_since` and the same `pending_input`, checked before and again under the typing lane) and its screen still shows the agent's dialog with content that matches the pending prompt.

Otherwise it refuses with an `Error` carrying the `request_id` with a code: `not_found`; `invalid_request` for a choice that is not one for this kind of prompt, `chat_refused` for a prompt that moved on or a dialog the screen does not show, `busy` while another writer holds the typing lane.

A refusal toasts `Couldn't answer the prompt` with the daemon's message, and the row redraws from the newer snapshot.

Buttons are offered for a single question with single choice and for a permission prompt. A prompt with several questions, a multi-select question, a plan approval or an elicitation shows its text and `Go to pane` alone.

The keys for each choice come from the agent plugin's recipe (`Agent::answer_recipe`), since they are its TUI's keys, and the daemon's mapper picks the dialog's own option digit: `Option { index }` is `index + 1`, Allow is the dialog's "Yes" option, AllowAlways is the don't-ask-again option (refused when the dialog shows none) and Deny is the dialog's "No" option, never `Esc`.

The chat answer runner types it (`crates/daemon/src/chat_answer.rs`) under the typing lane, without a chat mirror ([architecture.md](./architecture.md) "Chat mirror", [wire-protocol.md](./wire-protocol.md)).

### Drawer

In By status, a click on a row toggles a drawer docked under it, three columns and buttons. Compact rows, the need-you band and queue chips still open the pane.

1. **Running summary**, newest first: the session's **summary ring**, each line after its window label (`now`, `5–15m`, `15–30m`, `30m+`), its text, and its source (the model, or the template) with its age (`<model>, 3m ago`). Under it, **Prompt**: the session's first prompt on one line.
2. **Recent work**, headed by the changed-file count and lines (the client sums the lines of the files it receives, at most 50, with `files_total` the full count; `4 changed +165 −7`, or `7 files · +212 −48 landed` once the worktree is clean), then:

   - the commits made since the session's start commit, or since its start time for a member without one (`<sha> <subject> · <age> ago`);
   - the issues it moved to Done (`→ Done · <title>`);
   - the uncommitted files (`M`/`A`/`D`, path, `+a −d`);
   - a pull-request line when the branch has one (`PR #118 · checks passed`, the state reading `checks passed`, `checks failed`, `checks running`, `open`, `merged` or `closed`).
3. **Linear**, headed `LINEAR`: `{KEY} · {state}` (the state in Linear's colour), the issue's title (two lines at most), `{project} · {releases}`, then `Worktree {path}` for each of the session's worktrees (from `SessionDetail.worktrees`), `Tokens {n}` and `Started {HH:MM}` (`Started {Mon D HH:MM}` when the session started on an earlier day; from `SessionDetail.started_at`).

   The issue is the row's own (`SessionFacts.issue`) read from the client's cached copy: with no copy the key stands alone, on a host with no Linear key the key sits with the no-key notice (add a key in Settings › Linear), and a session with no issue reads `No Linear issue`, its worktrees, tokens and start still shown. Under 720 px of drawer content width the Linear column stacks below the other two.

An empty column reads `Nothing yet` and a column still waiting for the reply reads `Loading…`. Below the columns sit `Go to pane`, `Open diff`, which shows only when there are changed files and opens a diff tab of the first one, and `Open {KEY}`, which shows only when the issue has a web address and opens it.

The client sends `GetSessionDetail` when the drawer opens and again whenever its session's facts or summary change, at most once per 5 s per drawer: a change inside the window is not dropped but fetched when the window ends. It is never part of the row stream. Drawer state is keyed by host and session. Once the session stops, the drawer reads `Session ended`, keeps what it last showed and fetches no more. A refusal reads `Couldn't load the session's detail: <message>`.

### Which sessions are listed

The Dashboard lists every session that has an agent (`SessionSnapshot.agent`), headless runs included; plain shells, parked and abandoned sessions are left out (`is_listed` in `apps/native/src/dashboard.rs`). A busy-excluded session is listed but left out of the header's Working count, as the sidebar's busy counts leave it out.

### Placement

The Dashboard is a daemon-stored tab kind, `TabContent::Dashboard`, at most one per client layout, opened or focused by `OpenDashboardTab` as `OpenViewerTab` does for a viewer ([native-client.md](./native-client.md) "Tab layouts"; `crates/daemon/src/server/tabs.rs`), so it survives restarts with the rest of the client's tabs.

A Dashboard button on the activity rail opens or focuses it and carries the needs-you count as a badge, as does the tab itself. The client sends `WatchDashboard { on }` while a view needs the facts, as [native-client.md](./native-client.md) ("Tab layouts") lists.

## Data sources

What each field comes from. Fields the client already holds (label, repo, branch, the glyph, state word and age from `status`, `status_since`, `pending_input`, `background` and the client's `Leaf.unseen`, run time from `started_at`) come from the session snapshot.

| Field | Source |
|---|---|
| Linear key, state, priority, title | the daemon's Linear client and cache ([architecture.md](./architecture.md) "Linear issue links"); `session_issue` in `crates/daemon/src/dashboard/linear.rs` names the issue |
| Now line, rule 1 | `pending_input`, worded by `needs_you.rs` |
| Now line, rules 2 to 6 | open tool calls, running subagents and background tasks from the transcript; gate claims from the daemon's gate reader |
| Summary lines | the summarizer over each turn's last message (`SessionRecord.last_assistant_message`, capped at 8 KiB); `SessionSnapshot.summary` is filled from the summary ring |
| Agents count, nested rows | subagent folders and background-task records in the transcript, mapped to `AgentNode` |
| Context, 10 min, last activity, cost, tokens, stuck reasons, prompt | the transcript activity reader (below) |
| Inline answer | `PendingInput::Question` with its options and `multi_select`, `PendingInput::Permission`; `AnswerPrompt` types the checked answer |
| Summary ring | `sessions/<id>/summary.json` |
| Recent work, PR line | git and `gh` reads in the daemon (below) |
| Releases, sync age | the Linear hub's release progress and `oldest_fetch` |
| Header figures | the day ledger (below) |
| Two-hour activity track | the status-change log (below) |
| Gate ticks | the gate journal's holds, matched to a session by working folder |
| Dispatch rows | the dispatch run folder's live-run files and `stream.jsonl` ([plans/dispatch-follow.md](./plans/dispatch-follow.md)) |
| Accounts card | the accounts feature's fleet verdict (`fleet_card` in `apps/native/src/accounts.rs`) |

### The transcript activity reader

One incremental reader of the agent's transcripts, in the Claude plugin (`crates/agents/claude/src/activity.rs`, behind an `Agent::activity_reader` trait method in `crates/agents/api/src/lib.rs`), supplies every transcript-derived field. The daemon never parses a Claude transcript itself, so the seam rule holds.

Per transcript it keeps the byte offset past the last whole line and parses only appended lines; a first read takes the last 1 MiB and drops the cut first line; a file that shrank is read again. When the main transcript's first read began past the file's start and met no main-thread reply, the reader looks further back, up to the last 16 MiB, for the context reading alone; tokens, cost and the minute counts keep the rule above. It yields:

- open tool calls (a `tool_use` block with no `tool_result` yet), ignoring calls stamped before the session's current process started;
- running background tasks (`toolUseResult.backgroundTaskId`, a background `Agent` launch's `agentId`) until a `<task-notification>` names them;
- the subagent tree, from `<project>/<conversation id>/subagents/agent-*.jsonl` and their `.meta.json` subagent sidecars, with the running and finished rules at the head of `crates/agents/claude/src/subagents.rs`, a reader the session subagent list shares ([session-runtime.md](./session-runtime.md) "Subagent list"; that a session which is not running has no running subagents is applied by the Dashboard's facts service);
  - a subagent sidecar joins the main transcript's agent call by `toolUseId` (any `toolUseId` once the main transcript was read from its tail); one with no `toolUseId` joins through its background launch (a forked skill), else it is listed only while rule 5 says it runs and its file is newer than the process start;
  - nested subagents hang under their launcher by `parentAgentId`; killed, stopped and `stoppedByUser` map to `Failed`, completed to `Finished`;
  - only a `queue-operation` with `operation == "enqueue"` counts as a task notification, and `records::task_notifications` ends a task only on a whole `<task-notification>` element;
- the newest main-thread assistant record's `usage` (input, cache creation and cache read tokens) and `model`, giving the context tokens and, where the plugin knows the model's window (`context_window` in `pricing.rs`), their percentage of the whole window, not of the auto-compact window. Opus 4.6 and Sonnet 4.x run at more than one window size, which the transcript does not say, so they give tokens alone unless the id ends in `[1m]`;
- tokens and cost: every assistant record of the session and its subagents, a streamed message counted once at its largest usage, priced by the plugin's list-price table; the Dashboard labels the sum `API-equiv`, since a subscription is not billed per token;
- ten one-minute counts of `tool_use` blocks ending now;
- the run of failed `tool_result`s (`is_error: true`; a denial or an interrupt neither counts nor resets), three giving the `tool_failures` stuck reason, and the context percentage past 80% giving `context_high` (a token count alone never does). Waiting on permission is the pending prompt itself, not a third reason on the wire;
- the first real user record (slash commands as their command line, `/clear` and local-command output skipped), cut at 2 KB, for the drawer's Prompt;
- the newest record's time, for last activity;
- the last assistant text, for the working refresh.

A session's cost includes its subagents, so subagent rows show none. Context and cost come from the transcript's `usage`, not from Claude Code's statusline JSON: the statusline is the user's own setting, and the hook settings file a spawn passes cannot add a statusline command without displacing it.

### The dashboard facts service

`crates/daemon/src/dashboard/` keeps a **session facts** record per listed session and sends it only to connections that watch a Dashboard:

- While at least one connection has sent `WatchDashboard { on: true }`, a task ticks every 2 s: for each listed session it asks the plugin's reader for what changed, builds the now line (rules above), the agent tree, context, tokens, cost, activity counts and stuck reasons, and sends `DashboardFacts` with the changed entries to the watchers.

  `WatchDashboard { on: true }` is answered with every entry (an empty list when no session is listed), the first watcher's after a read pass and a later one's from the facts already held, and afterwards a watcher gets only the changed entries, at most every 2 s. `on: false` or closing the connection ends the watch (`server/connection.rs`).
- With no watcher the task parks and reads nothing, as the git watcher parks at `Hub.client_count` 0 ([session-runtime.md](./session-runtime.md)). The facts cache is emptied when the last watcher leaves, so the next first watch reads every transcript afresh.
- `GetSessionDetail` answers one session's drawer from the facts cache with `SessionDetail { lines, prompt, work, started_at, worktrees, request_id }`, or `Error "unknown session: <id>"` echoing the `request_id`; `lines` is the session's whole summary ring, `work` is read from git ("Recent work" below), `started_at` is the session's start and `worktrees` the worktree path of each member in member order.
- Facts are runtime-only; a restarted daemon rebuilds them from the transcripts on its first tick.

### Linear context

The Dashboard reads Linear through the daemon's one Linear client and issue cache, which [architecture.md](./architecture.md) "Linear issue links" documents (the key, the team-key rule, the 5-minute batched refresh, the release-progress query). The Dashboard adds only what its rows need:

- **Detection**: besides the titles and labels the link scan reads, the session's branch (`feat/rt-443-settings-height` gives RT-443, case-insensitive) and then its first prompt (`/nextup RT-443`). The first match is the row's issue; one issue per session, no manual override. A prompt names an issue only through an identifier of one of the workspace's teams, so `UTF-8` is never an issue; with no team keys known a prompt names none.

  Its identifier joins the refresh set while a Dashboard is watched (`set_dashboard_identifiers`).
- **Issues Done**: today's issues a session worked on that Linear reports Completed with `completedAt` at or after the later of the session's start and local midnight, kept in the day ledger and only rising. A session's issues are its detected issue and every issue of the workspace's teams that the subjects of its commits since it started name, matched as a prompt is; a commit made before the session started names nothing.

  The Linear refresh covers live sessions' issues plus those of sessions stopped today not yet Done.
- **Sync age**: the oldest `fetched_at` among the listed sessions' issues (`LinearHub::oldest_fetch`).
- **Without a key**: the Linear column shows the detected key alone, with the Linear card's no-key notice (add a key in Settings › Linear).

### Recent work

Read per worktree of the session (`members[].worktree_path`) when its drawer asks:

- commits with sha, subject and commit time (at most 20): for a member with a `SessionMember.start_sha`, `git log --first-parent --no-merges <start>..HEAD`; for one without, the commits on `HEAD` since `started_at` (the time rule). Merge commits are never listed, so an in-place session's no-ff merges are a known limit;
- the uncommitted files from `git_inspect::worktree_status` with `git diff --numstat -z --no-renames HEAD` for their lines (an untracked file's lines are counted from disk, a binary or over-1 MiB file counting none);
- once every member worktree is clean, at least one has commits and no read failed, the landed totals: for a member with a start sha, the numstat of the listed commits summed with each path counted once (renames followed, `-M -z`); for one without, `git diff --shortstat <oldest commit since the start>^ HEAD`, diffing from the empty tree when that commit is a root;
- the issues Done (above) and the PR line: `gh pr list --head <branch> --state all --limit 10 --json number,state,statusCheckRollup,isCrossRepository` in the worktree, the first PR that is not from a fork (`crates/daemon/src/dashboard/pr.rs`), its checks read as failed, then pending, then passed (`NEUTRAL` and `SKIPPED` pass, no checks is none).

  A workspace takes the first member with one; cached 60 s per worktree and branch; no `gh`, a failed or timed-out call, or unparsable output gives no line.

Each git read runs with `--no-optional-locks` and `-c core.quotepath=false`, with `--no-ext-diff --no-textconv` on its diffs, and is killed after 10 s; the file list is cut at 50 files and cached 5 s per worktree (`crates/daemon/src/dashboard/work.rs`, `run_git_read` in `git_inspect.rs`).

The start used for a member with a start sha: while the work has not landed on its base branch (the ref `spawn_plan::resolve_base_for_create` gives for the repo), the fork point `merge-base(HEAD, base)` when the recorded start is at or behind it; else the recorded start when it is an ancestor of `HEAD`; else `merge-base(start, HEAD)`; else the time rule, with the warn `dashboard: a session's start commit is gone; its work counts from its start time`.

### Gates

Gate rows come from the daemon's one gate reader, the one [architecture.md](./architecture.md) "Gates view" describes, built around the `gate-state` crate.

The Dashboard adds only the placement (`crates/daemon/src/dashboard/gates.rs`): every live claim (the critical holder's included) and every queued ticket is placed directly under the listed session whose worktree folder holds the entry's working folder, with the same join as gate holds. A claim reads `In gate · heavy 1` and a ticket `Queued for gate · #1`.

A machine without the gate shows no gate rows, no gate ticks and no gate rule in the now line.

### Dispatch runs

A **dispatch run** (a `claude -p` implementer run started by the user's `dispatch` skill) is followed by the daemon's dispatch watcher ([plans/dispatch-follow.md](./plans/dispatch-follow.md)): its live-run file names its `worktree`, `run_dir`, `session_id`, `child_pid` and `runner_pid`, and `<run_dir>/stream.jsonl` its progress.

The Dashboard nests a run under the listed sessions on the conversation its live-run file's `session_id` names; its row shows its title, a `dispatch` tag, what it runs now from its stream, and its own activity track. A run with no `session_id`, or one naming a conversation no listed session holds, is left out.

### Day ledger

`day-ledger.json` in the config dir: per local date, each session's base and latest cost and token figures (a figure only rises; its day figure is latest minus base) and the commit shas; the identifiers of the day's issues moved to Done (`issues_done`, only growing) join it.

A session first seen today that ran yesterday takes yesterday's last figures as its base, so a long session's spend is not counted twice; one that started today starts at nothing; one already running before the daemon first saw it today starts at its current figures. Commits are a set per day, so a commit two worktrees both contain counts once. The header's Today figures sum the current date.

Written at most every 10 s while it changed, and as soon as the last Dashboard watcher leaves when dirty; dates older than 30 days are dropped; a corrupt file starts empty and is moved aside, not overwritten. It outlives the sessions, so an ended session's cost still counts (`crates/daemon/src/dashboard/ledger.rs`).

### The status-change log and the activity track

The **status-change log** is the daemon's record of each session's and dispatch run's status stretches, kept whether or not a Dashboard is open, so the two-hour **activity track** is whole when one opens.

- **Where**: `activity/<key>.jsonl` in the config dir, one file per session (`session-<id>`) and per dispatch run (`dispatch-<run id>`), one line `{at, status}` appended on every status change.

  `SessionRegistry::update_from` sees every change (it stamps `status_since`), so the append sits beside that stamp; a dispatch run's lines are queued by the runs list as the run is listed (`Working`) and as its stream ends or it leaves the list (`Stopped`), only changes, and written by one appender thread, `dispatch-activity` (`crates/daemon/src/activity_log.rs`).
- **Pruning**: lines older than 2 hours are dropped when the daemon starts and whenever a file is rewritten; a session's file whose session has been gone for 2 hours is deleted, and a run's file is kept while the run is listed and deleted 2 hours after its closing line once it leaves.
- **Restarts**: `activity/daemon.json` holds this daemon's start time and an alive stamp refreshed every 60 s. On start, the stretch from the previous daemon's last alive stamp to this start is a gap for every key, and a key with no line before this start (a session first seen now) has a gap from the window's start. A gap draws hatched with `no record before HH:MM · the daemon restarted`, and the caption starts `since HH:MM`.
- **Stretches**: `Working` draws working, `AwaitingInput` asking, `Idle` idle, an end (`Stopped`, `Error`, a run ended) closes the track. The client draws the `Idle` stretch after a turn as finished while that turn is unseen on this client (`Leaf.unseen`), since only the client knows what it has shown.
- **Gate ticks**: the gate journal's holds (`GateHub::runs_since`, a window read of the journal: every run whose take or end is at or after the window start, plus open runs; a failed read keeps the last successful read's runs) whose working folder is inside one of the session's worktrees; a hold still running at `now` is drawn brighter, and a run that took no slot draws none.
- **Wire**: `ActivityTracks { now, hours: 2, segments: [{repo, key, kind: session|dispatch|hold|gap, label, activity, from, to}] }`, sent to a watcher on `WatchDashboard { on: true }` and then only when a stretch opens or closes. An open stretch has no `to`; the client extends it to now and redraws once a minute (`crates/daemon/src/dashboard/tracks.rs`, `apps/native/src/activity_track.rs`).

## The summarizer service

`crates/daemon/src/summarizer/` owns every model call: one queue, one cache and one spend ledger. Its consumers are the summary ring, the snapshot's `summary`, the Finished and Needs you toasts, and the Needs You panel's Answer rows and line 2, and the chat summary view's stretch lines, which spend against the same daily cap and ledger ([architecture.md](./architecture.md) "Chat mirror").

### Triggers

- **Stop**: a main-agent `Stop` hook with a non-empty `last_assistant_message`, in an interactive session. A subagent's `Stop` neither reaches the summarizer nor overwrites the session's last message. The message, capped at 8 KiB, joins the session's unsummarized reports; a call starts at once unless the session's previous call finished under 60 s ago, in which case it starts when the 60 s are up and covers every report since.

  Only a billed call opens the window: a template line or a cache hit does not. A session holds at most 12 unsummarized reports, the oldest dropped. With no client connected, or when the request is replaced, the reports stay pending for the next `Stop`; a session gone before its call gets none, and its pipeline entries are dropped on the next report.
- **Working refresh** (`summarizer/refresh.rs`): every 3 minutes while a Dashboard is watched, for a `Working` session whose transcript grew since its last summary, over the transcript's last assistant text. Its line is provisional: the next refresh or stop replaces it.

Questions and permission prompts make no model call. Their text is shown verbatim from `pending_input`, in the ask block and the toast, so a summary would only add latency and cost.

Only interactive agent sessions with hook events are summarized; headless runs and plain shells are not.

### Providers

Each registered agent plugin whose `Agent::summarizer` returns a spec is a provider that needs no key, listed first; the HTTP table (`crates/daemon/src/summarizer/providers.rs`) follows. **The default is Claude Haiku 4.5 run through the Claude CLI headless.** It needs no key: it runs on the user's own Claude login.

No code calls the Anthropic API directly, and the call lives in the Claude plugin (`crates/agents/claude/src/summarize.rs`); the daemon only runs the command the plugin builds (`summarizer/cli.rs`).

- **Command**: the plugin's program (so `RUSTLING_TULIP_CLAUDE` applies) with `-p --model claude-haiku-4-5 --effort low --output-format json --no-session-persistence --setting-sources "" --strict-mcp-config --tools "" --disable-slash-commands --json-schema <schema>`, the prompt on stdin, in an empty `<data_local>/summarizer` folder.
- **Environment**: an allow-list (`SystemRoot`, `TEMP`, `TMP`, `USERPROFILE`, `PATH`, `CLAUDE_CONFIG_DIR`, `CLAUDE_SECURESTORAGE_CONFIG_DIR`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`, each only when set), then `MAX_THINKING_TOKENS=0` and `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1`. `PATH` is not a routing variable; an npm install of the CLI needs it to find `node`.

  No routing variable reaches it, so it always uses the Anthropic login. The `CLAUDE_*` names on the list carry login and config, not routing.
- **Why `MAX_THINKING_TOKENS=0`**: `--effort low` alone does not stop Haiku thinking, and a thinking call costs far more in output tokens and wall time; the provider measurement is in [spikes/local-summarizer.md](./spikes/local-summarizer.md).
- **Reply**: `structured_output`, else the fence-tolerant parse of `result` (`summarizer/reply.rs`, shared with the HTTP path); `total_cost_usd` for the ledger. `is_error`, a login error, a non-zero exit or the timeout is a failure.
- **Timeout and concurrency**: the process tree is killed after 60 s, and one CLI call runs at a time.

**DeepSeek Flash is the alternative provider, behind a saved key**: `deepseek-flash` at `https://api.deepseek.com/anthropic/v1/messages` over HTTP (`summarizer/http.rs`), its row (endpoint, model, $0.30 / $1.20 per million tokens, default variable `DEEPSEEK_API_KEY`, privacy line) in the provider table, which `tools/agent-names-allow.txt` lists.

- **Request**: `x-api-key`, `anthropic-version: 2023-06-01`, one user message, `max_tokens: 4000` and `thinking: {"type": "disabled"}`, since a smaller `max_tokens` cut replies inside the thinking block. A reply with `stop_reason: "max_tokens"` is a failure.
- **HTTP client**: `reqwest` with default features off and rustls, checked to pull no `aws-lc-sys`.
- **Timeouts**: 3 s connect, 15 s total; one retry after 1 s on a timeout, a connection error, 429 or 5xx, none on another 4xx. A 401 or 403 marks the key `rejected` and stops calls until the key changes. At most four calls in flight.

A local model is not adopted: it agreed with Haiku's kind on too few samples against the bar ([spikes/local-summarizer.md](./spikes/local-summarizer.md), "Verdict"). A later model that passes is one more provider row (that doc's "What the daemon would need").

### Output and prompt

- **Output**: JSON `{"kind": "needs_answer|working_update|done_waiting", "headline": "...", "notification": "..."}` (`SUMMARY_SCHEMA` in `reply.rs`). `headline` is at most 8 words (the Idle now line, the Needs You panel's line 2); `notification` is at most 100 characters, the summary line and the toast body. A field over its cap is cut at a word boundary; an unknown `kind` makes the reply a failure.
- **Prompt**: `crates/daemon/src/summarizer/prompt.md` (the template, embedded with `include_str!`; `prompt.rs` shapes the input and fills it; the spike's `bench.py` and `score.py` under `docs/spikes/local-summarizer/` measure it). No container or session name leaves the machine, a rule says to spell out or drop plan and issue numbers, function names and paths, and a `Trigger:` line (`stop` or `working`) comes first.
- **Input**: for a stop, the reports since the last call, joined oldest first with a blank line; for a working refresh, the transcript's last assistant text. Strings shaped like secrets (`sk-…`, `ghp_…`, `github_pat_…`, `xox[bp]-…`, `AKIA…`, PEM blocks, an unterminated one redacted to the end) become `[redacted]` first, then the joined text is capped at 6,000 characters: the first 1,000 and the last 5,000 kept with `\n[…]\n` between.

  The message text is never substituted into the template as anything but its own slot.

### The summary ring

Each call's `notification` becomes a summary line stamped with the newest report time it covers. A session keeps at most 12 lines or 2 hours, newest first, a provisional line replaced by the next one. The ring and the latest summary are written to `sessions/<id>/summary.json` beside the sidecar ([on-disk.md](./on-disk.md)), restored on reattach and deleted with the sidecar on a graceful stop, so a daemon restart neither blanks the Dashboard nor pays again.

The ring is pruned (12 lines, 2 hours) on push and on restore only, so a quiet session keeps its lines. `summary.json` is a `SessionSummary` whose `lines` is the whole ring; it is written atomically right after the registry update that pushes the line, only while `meta.json` exists, and never creates the folder.

The orphan, reattached and abandoned inserts restore it; a ring the prune empties, or a file that is missing or corrupt, restores no summary. A template line has no kind, the headline `Turn finished` and source template.

One registry update pushes the line, reads the status and decides the alert. `SessionUpdated` follows, then `WaitingAlert`, but only while the session is `Idle` or `AwaitingInput`.

The snapshot's `summary` carries the newest two lines (the row's Summary column); `GetSessionDetail` carries the whole ring.

### Privacy, cache, cap and fallbacks

- **Privacy**: the text goes to the chosen provider under its terms: for Haiku, Anthropic under the user's own Claude account; for DeepSeek, a provider in China. Settings shows one line under the provider choice. Summaries start on when the provider is Haiku through the CLI, since it needs no key, and stay off for DeepSeek until a key is saved.
- **Cache**: results cached by (provider, trigger, SHA-256 of the shaped input), 64 entries, so an unchanged working refresh costs nothing. The queue holds one request per session, and a new trigger replaces the queued (not in-flight) one, except that a working refresh never replaces a waiting stop request (it ends unrun); a stop replaces a waiting refresh.
- **Spend cap**: a daily cap in dollars, editable in Settings, over the providers' reported cost, counted per local day in `summarizer-spend.json` in the config dir, `{"date": "YYYY-MM-DD", "spent_usd": n}` written atomically. Working refreshes stop at half the cap; stop summaries become templates at the cap, and one notice tells the connected clients. The cap is soft: a call already started finishes and its cost is counted. The default cap is $1.00.
- **Fallback** (no provider set up, a failure, or the cap) for a stop summary: a template, with no model call: kind none, headline `Turn finished`, and the report's first non-blank line cut at 100 characters as the line; `source` says `template`. A working refresh in the same cases (or past half the cap, or with summaries off) makes no line at all (`Outcome::Skipped`).
- **Startup failure**: if the summarizer fails to start, the daemon keeps running and every summary is a template. A rejected key returns the template with no call.
- **Idle**: no call is made while no client is connected (`Hub.client_count`).

### Keys

Only the DeepSeek provider takes a key; the Haiku provider uses the Claude login, and Linear's key follows [architecture.md](./architecture.md) "Linear issue links".

A typed DeepSeek key is stored in **Windows Credential Manager** through the store the env-secrets code sets up (`env_secrets::init`), under the same service name rules as env secrets ([env-secrets.md](./env-secrets.md)), user `summarizer/<provider id>` ([on-disk.md](./on-disk.md)).

- A key is set with a write-only `SetSummarizerKey` and never leaves the daemon again: status carries only `missing`, `stored`, `env_found`, `env_missing`, `rejected` or `unreachable`. Its type redacts itself in `Debug` and is never logged.
- A key may instead name an environment variable, read at call time through `user_env::resolve` (the process, then the user, then the system scope).
- An approved tailnet client may set a key: a remote connection already grants spawning a shell, so this adds no power.
- Never in `state.json` or `native-ui.json`. `state.json` holds a secret-free `summarizer` block: `enabled`, `provider`, the DeepSeek key source (`stored`, or `env` with a variable name), `daily_cap_usd`.

## Protocol

Types live in `crates/protocol/src/{dashboard,summary,session,daemon_message,client_message}.rs`; each nested enum carries a `#[serde(other)] Unknown`. The need-you band's accounts card adds no Dashboard message: it reads what the accounts feature already sends every client.

- `SessionSummary { kind, headline, lines: Vec<SummaryLine>, updated_at, source }` (`lines` newest first, at most two on the snapshot); `SummaryLine { text, at, source, provisional }`.
- `DaemonMessage::WaitingAlert { session_id, kind, notification, source }`: sent once per stop summary while the session is `Idle` or `AwaitingInput`, for the toast.
- `ClientMessage::SetSummarizerSettings { settings, request_id }`, `SetSummarizerKey { provider, key: Option<Secret>, request_id }` (`None` deletes), `TestSummary { request_id }`.

  `TestSummary` makes the daemon summarize a fixed sample, skipping the cache and counting its spend, and answers the requester alone with `SummaryTest { result, latency_ms, cost_usd, request_id }`, or an `Error` at the cap, with no provider, or when the summarizer failed to start.

  `DaemonMessage::SummarizerStatus { settings, providers, keys, spend_today_usd, cap_reached }`, sent on connect, on every settings change, key set, delete or rejection, on every billed call and after the startup key check when it changes a key state, and resent to a lagged connection.
- `ClientMessage::WatchDashboard { on }`; `DaemonMessage::DashboardFacts { facts: Vec<SessionFacts>, totals: DayTotals, linear_synced_at }`, to watchers only.
- `SessionFacts { session_id, now: NowLine, agents: Vec<AgentNode>, context_percent, context_tokens, tokens_in, tokens_out, cost_usd, activity: Vec<u16>, stuck: Vec<StuckReason>, last_activity_at, issue: Option<String>, model }`. Its `issue` is the detected identifier. `AgentNode { key, kind, name, task, activity, state, started_at, stuck, model, effort, children }`, `kind` one of subagent, dispatch, shell, monitor, gate. `DayTotals { cost_usd, tokens, commits, issues_done, releases }`.
- `ClientMessage::GetSessionDetail { session_id, request_id }`; `DaemonMessage::SessionDetail { session_id, lines, prompt, work: RecentWork, started_at, worktrees, request_id }`.
- `DaemonMessage::ActivityTracks { now, hours, segments: Vec<ActivitySegment> }`, `ActivitySegment { repo, key, kind, label, activity, from, to: Option<DateTime<Utc>> }`, `kind` one of session, dispatch, hold, gap: to watchers only.
- `ClientMessage::AnswerPrompt { session_id, since, choice, request_id }`, answered with no reply on success and refused with an `Error` carrying the `request_id` (codes under "Inline answers").
- `TabContent::Dashboard`; `ClientMessage::OpenDashboardTab { id }` answered with `DashboardTabOpened { id, tab_id }`.

Nothing in the protocol carries speech.

## Toasts

The Notifications tab keeps its `Needs you` and `Finished` toggles and its `Skip notifications when` row ([native-client.md](./native-client.md) "Notifications"); the summarizer only improves what the two toasts say:

- **Finished**: while summaries are on and under the cap (`SummarizerStatus`), the client holds a Finished toast up to 12 s for the session's `WaitingAlert`, then titles it by the kind (`<label> needs your answer`, `<label> finished`, `<label> posted an update`) with the alert's `notification` as the body.

  Only an interactive session that names an agent is held; an alert that arrived before the turn counted as finished words the toast at once; a template alert, or none in time, leaves the toast as it was.
- **Needs you**: the body is `<label>: <prompt line>` (`detail_of`), with no model call.

## Settings

The **Dashboard** tab after Notifications in Settings ([native-client.md](./native-client.md) "Settings"): Summarize sessions on or off; the provider with its privacy line; for DeepSeek, the key source (Stored key, Environment variable), a masked field with Save and Clear or a variable-name field, and the key state; the daily cap and today's spend; and Test, which sends `TestSummary` and shows the reply, its source, latency and cost. The Linear key has its own page, Settings › Linear.

## Mobile

The mobile app's session list ([plans/mobile-app.md](./plans/mobile-app.md)) can show the same rows compactly from the same snapshot field and facts, with no model call on the phone; its own session screen takes the place of `Go to pane`.

## What ops-tower settled

ops-tower's Agents tab is the view this Dashboard absorbs; its designs are quoted in full in its OPS issues.

- **Rows and states**: a deterministic task line per row, and "quiet" replaced by what the row waits on (`Running {tool} · {age}: {command}`, `Waiting on subagent "{name}"`, `Waiting on a background task`, `In gate · {slot}`, `Queued for gate · #n`), with an activity bar of tool calls per minute over 10 minutes. The now line and the 10 min column take these.
- **Stuck flags**: three consecutive errored `tool_result`s (denials and interrupts neither count nor break the run), context past 80%, and waiting on permission. A flag on the row with its reason.
- **Cost**: a session's cost includes its subagents; a persisted day total keyed by local date and session id. The header's Today figure and the day ledger use this rule.
- **Recent-action bullets**: per-window progress lines of at most 120 characters (`last 5m`, `5–15m ago`, `15–30m ago`); the summary ring and its window labels follow them.
- **Detail drawer**: fetched on open, never on the poll; the prompt (2 KB cap), last actions, worktree changes and gate slot; stable row keys; an ended row's open drawer stays, marked ended.
- **Need-you rail**: a pure reducer listing agent waits longest first; the need-you band, the queue strip and the Needs you group follow it through `needs_you::rows`.
- **Lanes and the two-hour track**: one lane per repo with a live agent, `Show all lanes` for the rest, and per-session bars from a transition log with gate holds as ticks; the By repo view follows them.
- **No tab bar**: ops-tower's dashboard is its home page. Here the Dashboard is a tab, whose By repo view is ops-tower's home.
