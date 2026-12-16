#!/usr/bin/env node
/**
 * Deterministic stand-in for the `claude` CLI the daemon spawns. The Claude
 * plugin (`crates/agents/claude`) returns this folder's shim from `fake_cli`,
 * and the live test harness points the plugin's `program_env_var()`,
 * `RUSTLING_TULIP_CLAUDE`, at it (the `fake-claude.cmd` wrapper on Windows),
 * which gives the harness a long-running PTY child that doesn't depend on a
 * real install, real credentials or a logged-in account.
 *
 * Behavior:
 *   - Prints a stable banner the smoke test asserts on.
 *   - Paints a bottom region the way Claude's TUI does, redrawn in place under
 *     the lines it prints: the idle prompt box (`❯ ` between two `─` rules
 *     over an auto-mode footer), the `· Cooking…` spinner line over the box
 *     while a turn runs, the `⎿  Interrupted · …` row over it after an Esc,
 *     the `✻ Churned for …` line and a `1 shell` footer after a turn that
 *     leaves a background shell, and an `AskUserQuestion` dialog with its
 *     `esc to cancel` footer. Every paint sets the title to `◐ <name>` while
 *     working and `✳ <name>` otherwise, the name being the last `/rename`
 *     title or `Claude Code`; a resize repaints the region.
 *   - An Esc that arrives alone, with nothing after it for 50 ms, is the Esc
 *     key: it interrupts a running turn, painting the interrupt row and
 *     running no hook, as Claude fires none on Esc; outside a turn it is
 *     ignored. An Esc with anything after it is ordinary input.
 *   - Echoes the draft typed or pasted into the prompt box as `❯ <text>`
 *     (one row, paste markers and control bytes left out, nothing while an
 *     EOT paste is buffered), so the daemon's chat send sees it there.
 *   - Runs a turn for any submitted line that is not blank or a `/` command:
 *     a `user` transcript record and `UserPromptSubmit`, the spinner, then the
 *     answer, a `system` `turn_duration` record, `Stop` and the idle box. A
 *     message holding "rt-perm" first writes a `Bash` `tool_use` record, runs
 *     `PermissionRequest` and paints the permission dialog; a bare `1`/`2`
 *     there writes the `tool_result`, runs `PostToolUse` and answers, a `3`
 *     denies it and runs `Stop`. A message holding "rt-subagent" also
 *     launches a background subagent, the cue's number `n` counted per
 *     process: an `Agent` `tool_use` record (`toolu_rtsub<n>`) in the main
 *     transcript, then the sidecar and first step (a `Bash` call and its
 *     result) of subagent `a1c0ffee` + `n` in eight hex digits under
 *     `<id>/subagents/`; its second step once
 *     `<CLAUDE_CONFIG_DIR>/rt-subagent-<n>-release-1` exists; its final
 *     `end_turn` answer, then the sidecar marked finished, once
 *     `rt-subagent-<n>-release-2` does; and once `rt-subagent-<n>-release-3`
 *     does, a task-notification `user` record in the main transcript and a
 *     second subagent (`n` + 0x100, `toolu_rtsub<n>b`, "Second pass") left
 *     running. The turn itself ends as usual.
 *   - Writes that transcript to
 *     `<CLAUDE_CONFIG_DIR>/projects/<encoded cwd>/<id>.jsonl`, the id from
 *     `--session-id` or `--resume`, else a uuid it mints at start, as Claude
 *     Code does, and a subagent's beside it in `<id>/subagents/`.
 *   - Echoes lines from stdin back so input from the harness is observable.
 *   - Reports the exact byte count + sha256 of an EOT-terminated payload as
 *     "RT_PASTE_RESULT bytes=<n> sha=<hex>" for paste byte-fidelity assertions
 *     (EOT survives ConPTY's raw-mode delivery; bracketed-paste markers don't).
 *   - Emits an OSC window-title update for "/rename <title>".
 *   - Emits deterministic streaming output for "/stream".
 *   - Reports one environment variable for "/env <NAME>" as
 *     "RT_ENV <NAME> unset" when unset or empty, "RT_ENV <NAME> sha256=<hex>"
 *     when NAME ends in _KEY or _TOKEN, else "RT_ENV <NAME> <value>".
 *   - Reads the `--settings <path>` hooks document the daemon injects. On
 *     "/rt-hook prompt" it runs the `UserPromptSubmit` hooks with a prompt
 *     event on stdin and paints the spinner, leaving the turn open; on
 *     "/rt-hook ask" it runs the `PreToolUse` hooks with an `AskUserQuestion`
 *     event, paints the question dialog, then runs the `Stop` hooks 5 s later
 *     and paints the idle box; on "/rt-hook bg" it runs the `UserPromptSubmit`
 *     hooks and then a `Stop` whose `background_tasks` lists a running shell,
 *     and paints the background footer; on "/rt-hook moved" it stands in for a
 *     move to Claude Code's background host: it mints a copy's id, writes
 *     `<CLAUDE_CONFIG_DIR>/jobs/<first 8 of the id>/state.json` naming it, runs
 *     the `SessionStart` hooks with source `fork` for it, then makes an empty
 *     job folder for a second id (the idle spare) and runs them with source
 *     `startup` for that one. A missing or unreadable settings file
 *     leaves the run hookless rather than failing it.
 *   - Run as `auth login …`, it stands in for `claude auth login` instead of
 *     a session: it prints the login's lines and, as the `FAKE_CLAUDE_LOGIN`
 *     knob says, writes a subscription login into `CLAUDE_CONFIG_DIR` for the
 *     account store's capture, fails, or hangs; every case exits before the
 *     banner, the settings load or the prompt.
 *   - With `FAKE_CLAUDE_STREAM_JSON=<ms>` set it stands in for a headless
 *     stream-json run instead of a session, before the arguments, banner or
 *     hooks: it writes `{"type":"system","subtype":"init",…}` at once, then
 *     every <ms> milliseconds the next step, cycling through a `Read` tool
 *     call, an `Edit` tool call (each a `tool_use` line and the `user`
 *     `tool_result` line answering it) and a `step <n>` text with `n`
 *     counting up, each ended by `\n`. It never writes a `result` line and
 *     never exits on its own (a value that is not a positive whole number
 *     exits 2).
 *   - Run as `stop <short id>`, it stands in for `claude stop`: it appends the
 *     id to `<CLAUDE_CONFIG_DIR>/fake-claude-stopped.log`, prints
 *     `stopped <short id>` and exits 0 before anything else.
 *   - Run with `--version`, it prints `2.1.999 (Claude Code)` and exits 0
 *     before anything else, as the daemon's version probe expects.
 *   - Exits cleanly on "/exit\n" or SIGTERM/SIGBREAK.
 *   - Takes the prompt as Claude does: the argument after `--`, or a bare
 *     argument that is no known flag's value, is the session's first message
 *     and the run stays interactive (`prompt: <text>`). `-p`/`--print` is
 *     print mode: one answer, a `print: <text>` line, then exit 0.
 *   - Acknowledges (but does not act on) the `--add-dir`, `--append-system-prompt`,
 *     `--effort`, `--output-format`, `--model`, `--permission-mode` and
 *     `--verbose` flags the daemon may pass.
 */
import { spawnSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

/// Prefix every line this shim prints carries, so its output names the agent
/// it is standing in for.
const TAG = "[fake-claude]";
const READY_BANNER = `${TAG} ready`;
/// The lines a successful login prints, in order.
const LOGIN_OPENING = "Opening the browser to sign in… (fake)";
const LOGIN_SUCCESS = "Login successful. (fake)";
/// How long after "/rt-hook ask" the fake runs its `Stop` hooks: long enough
/// for a spec to observe the prompt, short enough to stay inside its wait.
const STOP_AFTER_MS = 5000;
/// The status row under the prompt box in auto mode.
const AUTO_FOOTER = "  ⏵⏵ auto mode on (shift+tab to cycle)";
/// The substring that makes a submitted message's turn ask a tool permission.
const PERMISSION_CUE = "rt-perm";
/// The substring that makes a submitted message's turn launch a background
/// subagent, which writes its transcript and sidecar as Claude Code does.
const SUBAGENT_CUE = "rt-subagent";
/// The start of every subagent id the cue writes; eight hex digits follow:
/// the cue's number `n`, counted per process, for the subagent it launches,
/// and `n` plus [`SECOND_SUBAGENT_OFFSET`] for the one its end wakes.
const SUBAGENT_ID_PREFIX = "a1c0ffee";
const SECOND_SUBAGENT_OFFSET = 0x100;
/// What the cue's subagent is asked to do: its description and its prompt.
const SUBAGENT_TASK = "Map the crate";
/// What the subagent launched once the first one's end woke the host is
/// asked to do.
const SECOND_SUBAGENT_TASK = "Second pass";
/// How often the cue's subagent looks for the release file of its next step.
const SUBAGENT_POLL_MS = 100;
/// The pause between the steps of a message's turn, so each step reaches the
/// screen and the transcript on its own.
const TURN_STEP_MS = 300;
/// The tool call the permission cue asks to run.
const FAKE_TOOL = { command: "echo rt-fake", description: "Print the fake's marker" };
/// What the turn answers once the permitted tool call has run.
const TOOL_ANSWER = "Ran echo rt-fake and it printed rt-fake.";
/// Bracketed-paste markers, kept out of a draft and a submitted line when
/// they reach this process.
const PASTE_MARKERS = /\x1b\[20[01]~/g;
/// The states whose region holds the prompt box a draft is echoed into.
const PROMPT_BOX_STATES = new Set(["idle", "working", "interrupted", "background"]);

// Terminator for a paste-fidelity payload. A real bracketed paste's
// \x1b[200~/\x1b[201~ markers do NOT survive ConPTY's raw-mode input delivery
// to a non-native (Node) child — ConPTY interprets and strips them — but the
// payload bytes and a plain control byte like EOT pass through intact. So the
// paste e2e frames its payload with a trailing EOT and we checksum everything
// received up to it, which verifies byte-exact delivery of the payload content
// (where a dropped "middle" would show up) end-to-end.
const PASTE_EOT = "\x04";

/// Input received and not yet handled: the draft the prompt box echoes.
let buffer = "";
/// The draft painted last in the prompt box.
let paintedDraft = "";
/// The uuid of the transcript record written last, the next one's parent.
let lastRecordUuid = null;
/// When the running message turn started.
let turnStartedAt = 0;
/// The id of the tool call the permission dialog on screen asks about.
let pendingToolId = null;
/// How many subagent cues this process has run; the next cue's number is
/// one more.
let subagentCues = 0;

/// The row strings of the bottom region painted last; empty while none is on
/// screen.
let paintedRegion = [];
/// The terminal rows `paintedRegion` takes up, wrapped rows included.
let paintedRows = 0;
/// How long a lone Esc waits for the rest of a key sequence before it counts
/// as the Esc key.
const ESC_HOLD_MS = 50;
/// The timer that turns a held-back Esc into an interrupt.
let escTimer = null;
/// The state painted last, which an Esc and a resize read.
let paintedState = "idle";
/// The title name the state glyph precedes: the last `/rename` title.
let titleName = "Claude Code";

// A crash here used to be invisible: node exits 1, the PTY closes, and the
// daemon just reports "child exited code=1" with no cause — which reads as a
// product bug and cost a long bisect to trace back here. Record it somewhere
// that survives the PTY teardown, and on the PTY itself for good measure.
const CRASH_LOG = join(tmpdir(), "fake-claude-crash.log");
function reportFatal(kind, err) {
  const detail = `${new Date().toISOString()} ${kind}: ${err?.stack ?? String(err)}\n`;
  try {
    appendFileSync(CRASH_LOG, detail);
  } catch {
    /* nothing more we can do */
  }
  try {
    process.stderr.write(`${TAG} ${kind}: ${err?.stack ?? String(err)}\r\n`);
  } catch {
    /* stderr may already be gone */
  }
}
// Lines the real CLI would not print, kept off the PTY.
const QUIET_LOG = join(tmpdir(), "fake-claude.log");
/**
 * Appends `line` to the quiet log, never to the screen.
 *
 * @param {string} line
 */
function logQuietly(line) {
  try {
    appendFileSync(QUIET_LOG, `${new Date().toISOString()} ${line}\n`);
  } catch {
    /* the log is best effort */
  }
}
process.on("uncaughtException", (err) => {
  reportFatal("uncaughtException", err);
  process.exit(1);
});
process.on("unhandledRejection", (err) => {
  reportFatal("unhandledRejection", err);
  process.exit(1);
});

// A dispatched headless run is not a session either: with
// `FAKE_CLAUDE_STREAM_JSON` set it only streams stream-json lines on stdout,
// before the arguments, the banner or the hooks are looked at.
const streamInterval = process.env.FAKE_CLAUDE_STREAM_JSON ?? "";
if (streamInterval !== "") {
  await streamJson(streamInterval);
}
const args = process.argv.slice(2);
// `claude stop <short id>` ends one copy the background host runs; it is
// not a session, so it answers before anything else.
if (args[0] === "stop" && args.length === 2) {
  stopBackgroundCopy(args[1]);
}
// `--version` answers as Claude Code does and ends the run before anything
// else, as the daemon's version probe runs it.
if (args.includes("--version")) {
  process.stdout.write("2.1.999 (Claude Code)\n");
  process.exit(0);
}
// `claude auth login` is not a session: the daemon runs the CLI that way to
// capture a subscription login, so this mode answers on the process's own
// streams and ends the run before anything the session path below does.
if (args[0] === "auth" && args[1] === "login") {
  await authLogin();
}
const flags = parseArgs(args);
// Started with neither `--session-id` nor `--resume` (typed into a shell by
// hand), it mints its conversation id, as Claude Code does.
if (flags.conversationId === null) {
  flags.conversationId = randomUUID();
}
// Every interactive Claude spawn passes `--settings`; a run whose file is
// missing or malformed stays hookless with a line naming the path, because the
// daemon itself spawns without hooks when it cannot write the file.
const settingsDoc = loadSettings(flags.settings, "settings");
// The user layer, `<CLAUDE_CONFIG_DIR>/settings.json`, as Claude Code reads it
// beside `--settings`; a missing or malformed file leaves the layer empty.
const userSettingsDoc = loadUserSettings();
// The transcript a message turn writes, where the daemon's chat mirror reads
// it; null (nothing written) without a Claude home.
const transcriptFile = transcriptPath(flags.conversationId);

process.stdout.write(`${READY_BANNER} (pid: ${process.pid})\r\n`);
// Claude Code reports every start to `SessionStart`, before any transcript
// exists, carrying the conversation id; the source is its matcher's subject.
const startSource = flags.resumed ? "resume" : "startup";
runHooks(
  "SessionStart",
  {
    hook_event_name: "SessionStart",
    session_id: flags.conversationId,
    source: startSource,
    cwd: process.cwd(),
  },
  startSource,
);
if (flags.addDirs.length > 0) {
  process.stdout.write(
    `${TAG} add-dir: ${flags.addDirs.join(", ")}\r\n`,
  );
}
if (flags.model) {
  process.stdout.write(`${TAG} model: ${flags.model}\r\n`);
}
if (flags.permissionMode) {
  process.stdout.write(`${TAG} permission-mode: ${flags.permissionMode}\r\n`);
}
if (flags.skipPermissions) {
  process.stdout.write(`${TAG} dangerously-skip-permissions: yes\r\n`);
}
// Print mode answers once and ends: no idle box, no turn loop.
if (flags.print) {
  await new Promise((resolve) =>
    process.stdout.write(`${TAG} print: ${flags.prompt ?? ""}\r\n`, resolve),
  );
  process.exit(0);
}
if (flags.prompt !== null) {
  process.stdout.write(`${TAG} prompt: ${flags.prompt}\r\n`);
}
paint("idle");
process.stdout.on("resize", () => {
  // The terminal has already reflowed the region at the new width.
  paintedRows = terminalRows(paintedRegion, terminalWidth());
  paint(paintedState);
});

// Behave like a real agent TUI: raw mode so input bytes arrive immediately
// rather than being held (and length-capped) by ConPTY's cooked line
// discipline. A large payload with no trailing newline would otherwise never
// be delivered — the canonical buffer waits for an Enter that never comes.
// Guard on isTTY so piped-stdin contexts (unit harnesses) still work.
if (process.stdin.isTTY && process.stdin.setRawMode) {
  process.stdin.setRawMode(true);
}
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  if (escTimer !== null) {
    clearTimeout(escTimer);
    escTimer = null;
  }
  buffer += chunk;
  pump();
  echoDraft();
  // An Esc left alone may be the start of a key sequence split across
  // chunks; it is the Esc key only if nothing follows it in time.
  if (buffer === "\x1b") {
    escTimer = setTimeout(() => {
      escTimer = null;
      if (buffer === "\x1b") {
        buffer = "";
        interrupt();
      }
    }, ESC_HOLD_MS);
  }
});
process.stdin.on("end", () => process.exit(0));

/**
 * Drain `buffer`: complete lines go to `handleLine` (slash commands + echo); a
 * payload terminated by EOT is checksummed and reported as RT_PASTE_RESULT so
 * the paste e2e can assert byte-for-byte fidelity of what actually arrived,
 * rather than spot-checking the first and last bytes.
 */
function pump() {
  for (;;) {
    // A digit while the permission dialog is up answers it, with no Enter.
    if (paintedState === "permission" && /^[123]/.test(buffer)) {
      const digit = buffer[0];
      buffer = buffer.slice(1);
      answerPermission(digit);
      continue;
    }

    const eot = buffer.indexOf(PASTE_EOT);
    const lineBreak = findLineBreak(buffer);

    // An EOT before the next line break closes a paste payload.
    if (eot !== -1 && (lineBreak === -1 || eot < lineBreak)) {
      const payload = buffer.slice(0, eot);
      buffer = buffer.slice(eot + PASTE_EOT.length);
      emitPasteResult(payload);
      continue;
    }

    if (lineBreak !== -1) {
      const line = buffer.slice(0, lineBreak);
      buffer = buffer.slice(lineBreak + lineBreakLength(buffer, lineBreak));
      handleLine(line.replace(PASTE_MARKERS, ""));
      continue;
    }

    // No complete line and no EOT — wait for more input.
    return;
  }
}

/**
 * @param {string} text
 */
function emitPasteResult(text) {
  const bytes = Buffer.byteLength(text, "utf8");
  const sha = createHash("sha256").update(text, "utf8").digest("hex");
  paint("idle", [`${TAG} RT_PASTE_RESULT bytes=${bytes} sha=${sha}`]);
}

/**
 * The text typed so far and not yet submitted, as the prompt box shows it:
 * paste markers and control bytes dropped, a backspace taking the character
 * before it. Empty while an EOT-terminated payload is buffered, so a
 * paste-fidelity payload is never echoed.
 *
 * @returns {string}
 */
function draftText() {
  if (buffer.includes(PASTE_EOT)) {
    return "";
  }
  const chars = [];
  for (const char of buffer.replace(PASTE_MARKERS, "")) {
    if (char === "\x7f" || char === "\b") {
      chars.pop();
    } else if (char >= " ") {
      chars.push(char);
    }
  }
  return chars.join("");
}

/**
 * Repaints the prompt box when the draft in it changed, the way Claude echoes
 * what is typed or pasted into its box.
 */
function echoDraft() {
  if (PROMPT_BOX_STATES.has(paintedState) && draftText() !== paintedDraft) {
    paint(paintedState);
  }
}

/**
 * An Esc: a running turn ends on the interrupt row, with no hook, as Claude
 * fires none on Esc; any other state ignores it.
 */
function interrupt() {
  if (paintedState === "working") {
    paint("interrupted", [`${TAG} interrupted`]);
  }
}

/**
 * The rows of the bottom region `state` paints, sized to the terminal.
 *
 * @param {string} state
 * @returns {string[]}
 */
function regionFor(state) {
  const cols = Math.max(20, terminalWidth() - 2);
  const rule = "─".repeat(cols);
  // One row only: a longer draft is cut on screen, as a wrapped row would
  // shift the region's rows.
  const draft = [...draftText()].slice(0, cols - 2).join("");
  const promptBox = [rule, `❯ ${draft}`, rule];
  switch (state) {
    case "idle":
      return [...promptBox, AUTO_FOOTER];
    case "working":
      return ["· Cooking… (21s · ↓ 1.1k tokens)", "", ...promptBox, AUTO_FOOTER];
    case "interrupted":
      return [
        "  ⎿  Interrupted · What should Claude do instead?",
        "",
        ...promptBox,
        AUTO_FOOTER,
      ];
    case "background":
      return [
        "✻ Churned for 6s · done 8:01 PM",
        "",
        ...promptBox,
        "  ⏵⏵ bypass permissions on · 1 shell · ← for agents · ↓ to manage",
      ];
    case "asking":
      return questionRows(cols);
    case "permission":
      return permissionRows(cols);
    default:
      throw new Error(`no region for state ${state}`);
  }
}

/**
 * The `AskUserQuestion` dialog the "/rt-hook ask" cue asks, as Claude Code
 * 2.1.346 draws one question: the `Ask · <header>` bar, the question, the
 * options ending in `Type something else`, and the `↑/↓ to navigate` footer
 * with its key hints in lowercase.
 *
 * @param {number} cols
 * @returns {string[]}
 */
function questionRows(cols) {
  const rule = `  ${"─".repeat(cols - 2)}`;
  return [
    rule,
    "  ──",
    "  Ask · Drink",
    "",
    "  Do you prefer tea or coffee?",
    "  ❯ 1. Tea",
    "    2. Coffee",
    "    3. Type something else",
    "",
    "  ↑/↓ to navigate · enter to select · esc to cancel",
  ];
}

/**
 * The permission dialog the `rt-perm` cue asks, in place of the prompt box:
 * one rule, the tool and its command, and the three numbered answers over the
 * footer Claude Code 2.1.346 draws,
 * `tab to amend · ctrl+x r to report unwanted prompt · esc to cancel`.
 *
 * @param {number} cols
 * @returns {string[]}
 */
function permissionRows(cols) {
  return [
    "─".repeat(cols),
    " Bash command",
    "",
    `   ${FAKE_TOOL.command}`,
    `   ${FAKE_TOOL.description}`,
    "",
    " Do you want to proceed?",
    " ❯ 1. Yes",
    `   2. Yes, and don't ask again for: ${FAKE_TOOL.command} *`,
    "   3. No",
    "",
    " tab to amend · ctrl+x r to report unwanted prompt · esc to cancel",
  ];
}

/**
 * Redraw the bottom region as `state`, with `logLines` printed above it:
 * the previous region is cleared from its first row down, the lines join the
 * log, and the new region follows with the cursor left on its last row. The
 * title is set to the state's glyph and the session's name.
 *
 * @param {string} state
 * @param {string[]} [logLines]
 */
function paint(state, logLines = []) {
  const rows = regionFor(state);
  const glyph = state === "working" ? "◐" : "✳";
  let out = clearRegion();
  for (const line of logLines) {
    out += `${line}\r\n`;
  }
  out += `\x1b]0;${glyph} ${titleName}\x07`;
  out += rows.join("\r\n");
  process.stdout.write(out);
  paintedRegion = rows;
  paintedRows = terminalRows(rows, terminalWidth());
  paintedState = state;
  paintedDraft = draftText();
}

/**
 * The sequence that clears the painted region, leaving the cursor at the
 * start of its first row, so what follows lands in the log rather than over
 * the region; empty when no region is on screen. Forgets the region.
 *
 * @returns {string}
 */
function clearRegion() {
  if (paintedRows === 0) {
    return "";
  }
  const up = paintedRows > 1 ? `\x1b[${paintedRows - 1}A` : "";
  paintedRegion = [];
  paintedRows = 0;
  return `\r${up}\x1b[J`;
}

/**
 * Stands in for `claude stop <id>`: logs the id in the Claude home, says it
 * stopped, and ends the run.
 *
 * @param {string} id
 */
function stopBackgroundCopy(id) {
  const home = process.env.CLAUDE_CONFIG_DIR;
  if (home !== undefined && home !== "") {
    appendFileSync(join(home, "fake-claude-stopped.log"), `${id}\n`);
  }
  process.stdout.write(`stopped ${id}\n`);
  process.exit(0);
}

/**
 * Stands in for a move to Claude Code's background host: a forked copy whose
 * job folder holds a `state.json` naming it, then an idle spare whose job
 * folder holds nothing, each reporting its start through the injected hooks.
 */
function moveToBackground() {
  const home = process.env.CLAUDE_CONFIG_DIR;
  if (home === undefined || home === "") {
    paint("idle", [`${TAG} moved ignored: no CLAUDE_CONFIG_DIR`]);
    return;
  }
  const copy = randomUUID();
  const spare = randomUUID();
  const copyJob = join(home, "jobs", copy.slice(0, 8));
  mkdirSync(copyJob, { recursive: true });
  writeFileSync(join(copyJob, "state.json"), JSON.stringify({ sessionId: copy }));
  startInBackground(home, "fork", copy);
  mkdirSync(join(home, "jobs", spare.slice(0, 8)), { recursive: true });
  startInBackground(home, "startup", spare);
  paint("idle", [`${TAG} moved: ${copy} spare: ${spare}`]);
}

/**
 * Runs the `SessionStart` hooks for conversation `id`, started from `source`
 * by the background host of Claude home `home`.
 *
 * @param {string} home
 * @param {string} source
 * @param {string} id
 */
function startInBackground(home, source, id) {
  const cwd = process.cwd();
  runHooks(
    "SessionStart",
    {
      hook_event_name: "SessionStart",
      session_id: id,
      source,
      cwd,
      transcript_path: join(home, "projects", encodeProjectDir(cwd), `${id}.jsonl`),
    },
    source,
  );
}

/**
 * Print `line` to the log without repainting the region after it.
 *
 * @param {string} line
 */
function writeLog(line) {
  process.stdout.write(`${clearRegion()}${line}\r\n`);
}

/** The terminal's width in columns. */
function terminalWidth() {
  return process.stdout.columns || 120;
}

/**
 * The terminal rows `rows` take up at `width` columns, a row wider than the
 * terminal wrapping onto more.
 *
 * @param {string[]} rows
 * @param {number} width
 * @returns {number}
 */
function terminalRows(rows, width) {
  let total = 0;
  for (const row of rows) {
    total += Math.max(1, Math.ceil([...row].length / width));
  }
  return total;
}

const exitClean = () => process.exit(0);
process.on("SIGTERM", exitClean);
process.on("SIGINT", exitClean);
process.on("SIGBREAK", exitClean);

/**
 * @param {string} line
 */
function handleLine(line) {
  if (line === "/exit") {
    writeLog(`${TAG} bye`);
    process.exit(0);
  }
  if (line.startsWith("/rename ")) {
    const title = sanitizeOscTitle(line.slice("/rename ".length).trim());
    if (title.length > 0) {
      process.stdout.write(`\x1b]0;${title}\x07`);
      titleName = title;
      paint("idle", [`${TAG} renamed: ${title}`]);
    } else {
      paint("idle", [`${TAG} rename ignored: empty title`]);
    }
    return;
  }
  if (line === "/stream") {
    emitStreamOutput();
    return;
  }
  if (line.startsWith("/env ")) {
    emitEnv(line.slice("/env ".length).trim());
    return;
  }
  if (line === "/rt-hook prompt") {
    runHooks("UserPromptSubmit", {
      hook_event_name: "UserPromptSubmit",
      prompt: line,
      permission_mode: "auto",
    });
    paint("working", [`${TAG} working`]);
    return;
  }
  if (line === "/rt-hook moved") {
    moveToBackground();
    return;
  }
  if (line === "/rt-hook bg") {
    runHooks("UserPromptSubmit", {
      hook_event_name: "UserPromptSubmit",
      prompt: line,
      permission_mode: "auto",
    });
    runHooks("Stop", {
      hook_event_name: "Stop",
      last_assistant_message: "started",
      background_tasks: [
        {
          id: "bfake0001",
          type: "shell",
          status: "running",
          description: "fake background shell",
          command: "sleep 600",
        },
      ],
      session_crons: [],
    });
    paint("background", [`${TAG} background`]);
    return;
  }
  if (line === "/rt-hook ask") {
    runHooks(
      "PreToolUse",
      {
        hook_event_name: "PreToolUse",
        tool_name: "AskUserQuestion",
        tool_input: {
          questions: [
            {
              question: "Do you prefer tea or coffee?",
              header: "Drink",
              options: [{ label: "Tea" }, { label: "Coffee" }],
              multiSelect: false,
            },
          ],
        },
      },
      "AskUserQuestion",
    );
    paint("asking");
    setTimeout(() => {
      runHooks("Stop", {
        hook_event_name: "Stop",
        last_assistant_message: "Which do you prefer?",
      });
      paint("idle");
    }, STOP_AFTER_MS);
    return;
  }
  if (line.trim() === "" || line.startsWith("/")) {
    paint("idle", [`${TAG} echo: ${line}`]);
    return;
  }
  startTurn(line);
}

/**
 * A submitted message's turn: the user record and `UserPromptSubmit`, the
 * spinner, then either the permission dialog (a message holding the cue) or
 * the answer and the turn's end.
 *
 * @param {string} text
 */
function startTurn(text) {
  turnStartedAt = Date.now();
  appendRecord({
    type: "user",
    promptId: randomUUID(),
    message: { role: "user", content: text },
  });
  runHooks("UserPromptSubmit", {
    hook_event_name: "UserPromptSubmit",
    prompt: text,
    permission_mode: "auto",
  });
  paint("working", [`${TAG} echo: ${text}`]);
  if (text.includes(SUBAGENT_CUE)) {
    startSubagent();
  }
  const next = text.includes(PERMISSION_CUE)
    ? askPermission
    : () => endTurn(`Done: ${text}`);
  setTimeout(next, TURN_STEP_MS);
}

/**
 * The turn's tool call asks its permission: the `tool_use` record, the
 * `PermissionRequest` hooks, and the dialog that waits for a digit.
 */
function askPermission() {
  pendingToolId = `toolu_${randomUUID().replaceAll("-", "")}`;
  appendRecord({
    type: "assistant",
    message: {
      role: "assistant",
      content: [
        { type: "tool_use", id: pendingToolId, name: "Bash", input: FAKE_TOOL },
      ],
    },
  });
  runHooks(
    "PermissionRequest",
    {
      hook_event_name: "PermissionRequest",
      tool_name: "Bash",
      tool_input: FAKE_TOOL,
    },
    "Bash",
  );
  paint("permission");
}

/**
 * The digit typed at the permission dialog: `1` or `2` runs the tool and
 * answers, `3` denies it and ends the turn as Claude does on a refusal.
 *
 * @param {string} digit
 */
function answerPermission(digit) {
  const allowed = digit !== "3";
  appendRecord({
    type: "user",
    message: {
      role: "user",
      content: [
        {
          type: "tool_result",
          tool_use_id: pendingToolId,
          content: allowed ? "rt-fake" : "The user doesn't want to proceed with this tool use.",
          is_error: !allowed,
        },
      ],
    },
  });
  pendingToolId = null;
  if (!allowed) {
    appendRecord({
      type: "user",
      message: {
        role: "user",
        content: [{ type: "text", text: "[Request interrupted by user for tool use]" }],
      },
    });
    runHooks("Stop", { hook_event_name: "Stop", last_assistant_message: "" });
    paint("idle", [`${TAG} denied: ${FAKE_TOOL.command}`]);
    return;
  }
  runHooks(
    "PostToolUse",
    {
      hook_event_name: "PostToolUse",
      tool_name: "Bash",
      tool_input: FAKE_TOOL,
      tool_response: { stdout: "rt-fake", stderr: "", interrupted: false },
    },
    "Bash",
  );
  paint("working", [`${TAG} ran: ${FAKE_TOOL.command}`]);
  setTimeout(() => endTurn(TOOL_ANSWER), TURN_STEP_MS);
}

/**
 * The turn's end: the answer and `turn_duration` records, the `Stop` hooks,
 * and the idle box under the answer.
 *
 * @param {string} answer
 */
function endTurn(answer) {
  appendRecord({
    type: "assistant",
    message: { role: "assistant", content: [{ type: "text", text: answer }] },
  });
  appendRecord({
    type: "system",
    subtype: "turn_duration",
    durationMs: Date.now() - turnStartedAt,
  });
  runHooks("Stop", { hook_event_name: "Stop", last_assistant_message: answer });
  paint("idle", [`${TAG} answer: ${answer}`]);
}

/**
 * Where the transcript of conversation `id` lives: under the Claude home the
 * daemon gives the run (`CLAUDE_CONFIG_DIR`), in the folder named after the
 * working directory, which the daemon started the session in. Null without
 * an id or a home.
 *
 * @param {string | null} id
 * @returns {string | null}
 */
function transcriptPath(id) {
  const home = process.env.CLAUDE_CONFIG_DIR;
  if (id === null || home === undefined || home === "") {
    return null;
  }
  return join(home, "projects", encodeProjectDir(process.cwd()), `${id}.jsonl`);
}

/**
 * The folder name Claude gives a working directory: every character outside
 * `[A-Za-z0-9-]` becomes `-`, one per code point, case kept.
 *
 * @param {string} cwd
 * @returns {string}
 */
function encodeProjectDir(cwd) {
  return cwd.replace(/[^A-Za-z0-9-]/gu, "-");
}

/**
 * Appends one transcript record, chained to the one before it, carrying the
 * conversation id, the working directory and the time; writes nothing when
 * the run has no transcript.
 *
 * @param {object} fields
 */
function appendRecord(fields) {
  if (transcriptFile === null) {
    return;
  }
  const uuid = randomUUID();
  const record = {
    parentUuid: lastRecordUuid,
    uuid,
    sessionId: flags.conversationId,
    cwd: process.cwd(),
    timestamp: new Date().toISOString(),
    ...fields,
  };
  mkdirSync(dirname(transcriptFile), { recursive: true });
  appendFileSync(transcriptFile, `${JSON.stringify(record)}\n`);
  lastRecordUuid = uuid;
}

/**
 * The folder Claude Code keeps this conversation's subagents in: beside the
 * main transcript, `<id>/subagents/`. Null when the run has no transcript.
 *
 * @returns {string | null}
 */
function subagentsDir() {
  if (transcriptFile === null) {
    return null;
  }
  return join(dirname(transcriptFile), flags.conversationId, "subagents");
}

/**
 * @typedef {{ id: string, callId: string, task: string, lastUuid: string | null }} Subagent
 * A subagent the cue writes: its agent id, the main transcript's `Agent`
 * call that launched it, what it was asked, and the uuid of the record
 * written last to its transcript, the next one's parent.
 */

/**
 * The subagent id ending in `n` as eight hex digits.
 *
 * @param {number} n
 * @returns {string}
 */
function subagentId(n) {
  return `${SUBAGENT_ID_PREFIX}${n.toString(16).padStart(8, "0")}`;
}

/**
 * Appends one record to subagent `sub`'s transcript, chained to the one
 * before it in that file and marked as a sidechain of this conversation;
 * writes nothing when the run has no transcript.
 *
 * @param {Subagent} sub
 * @param {object} fields
 */
function appendSubagentRecord(sub, fields) {
  const dir = subagentsDir();
  if (dir === null) {
    return;
  }
  const uuid = randomUUID();
  const record = {
    parentUuid: sub.lastUuid,
    uuid,
    isSidechain: true,
    agentId: sub.id,
    sessionId: flags.conversationId,
    cwd: process.cwd(),
    timestamp: new Date().toISOString(),
    ...fields,
  };
  mkdirSync(dir, { recursive: true });
  appendFileSync(join(dir, `agent-${sub.id}.jsonl`), `${JSON.stringify(record)}\n`);
  sub.lastUuid = uuid;
}

/**
 * Writes subagent `sub`'s sidecar whole, `finished` added once it ended.
 *
 * @param {Subagent} sub
 * @param {boolean} finished
 */
function writeSubagentSidecar(sub, finished) {
  const dir = subagentsDir();
  if (dir === null) {
    return;
  }
  const sidecar = {
    agentType: "Explore",
    description: sub.task,
    toolUseId: sub.callId,
    spawnDepth: 1,
    ...(finished ? { finished: true } : {}),
  };
  mkdirSync(dir, { recursive: true });
  writeAtomic(join(dir, `agent-${sub.id}.meta.json`), `${JSON.stringify(sidecar)}\n`);
}

/**
 * One assistant step of subagent `sub`: a text block, then a tool call when
 * `tool` is given.
 *
 * @param {Subagent} sub
 * @param {string} id
 * @param {string} text
 * @param {{ id: string, name: string, input: object } | null} tool
 */
function subagentStep(sub, id, text, tool) {
  const content = [{ type: "text", text }];
  if (tool !== null) {
    content.push({ type: "tool_use", ...tool });
  }
  appendSubagentRecord(sub, {
    type: "assistant",
    message: {
      id,
      role: "assistant",
      model: "fake-model",
      content,
      stop_reason: tool === null ? "end_turn" : "tool_use",
      usage: { input_tokens: 1, output_tokens: 1 },
    },
  });
}

/**
 * The `tool_result` answering subagent `sub`'s call `toolId`.
 *
 * @param {Subagent} sub
 * @param {string} toolId
 * @param {string} output
 */
function subagentResult(sub, toolId, output) {
  appendSubagentRecord(sub, {
    type: "user",
    message: {
      role: "user",
      content: [{ type: "tool_result", tool_use_id: toolId, content: output, is_error: false }],
    },
  });
}

/**
 * Calls `then` once `<CLAUDE_CONFIG_DIR>/rt-subagent-<n>-release-<k>`
 * exists, looking for it every [`SUBAGENT_POLL_MS`]; never without a Claude
 * home.
 *
 * @param {number} n
 * @param {number} k
 * @param {() => void} then
 */
function awaitSubagentRelease(n, k, then) {
  const home = process.env.CLAUDE_CONFIG_DIR;
  if (home === undefined || home === "") {
    return;
  }
  const release = join(home, `rt-subagent-${n}-release-${k}`);
  const timer = setInterval(() => {
    if (existsSync(release)) {
      clearInterval(timer);
      then();
    }
  }, SUBAGENT_POLL_MS);
}

/**
 * Launches subagent `sub` in the background: the main transcript's `Agent`
 * call, then its sidecar and its prompt, the first line of its transcript.
 *
 * @param {Subagent} sub
 */
function launchSubagent(sub) {
  appendRecord({
    type: "assistant",
    message: {
      id: `msg_${sub.callId}`,
      role: "assistant",
      model: "fake-model",
      content: [
        {
          type: "tool_use",
          id: sub.callId,
          name: "Agent",
          input: {
            description: sub.task,
            subagent_type: "Explore",
            prompt: sub.task,
            run_in_background: true,
          },
        },
      ],
      stop_reason: "tool_use",
      usage: { input_tokens: 1, output_tokens: 1 },
    },
  });
  writeSubagentSidecar(sub, false);
  appendSubagentRecord(sub, { type: "user", message: { role: "user", content: sub.task } });
}

/**
 * The subagent cue, number `n` in this process: the launch and the
 * subagent's first step at once, its second step once release file 1
 * exists, and its end once release file 2 does, the sidecar marked finished
 * only after the last transcript line.
 */
function startSubagent() {
  subagentCues += 1;
  const n = subagentCues;
  /** @type {Subagent} */
  const sub = { id: subagentId(n), callId: `toolu_rtsub${n}`, task: SUBAGENT_TASK, lastUuid: null };
  launchSubagent(sub);
  subagentStep(sub, "msg_s1", "rt-sub-step-1", {
    id: "toolu_s1",
    name: "Bash",
    input: { command: "echo rt-sub-1" },
  });
  subagentResult(sub, "toolu_s1", "rt-sub-1");
  awaitSubagentRelease(n, 1, () => {
    subagentStep(sub, "msg_s2", "rt-sub-step-2", {
      id: "toolu_s2",
      name: "Read",
      input: { file_path: "README.md" },
    });
    subagentResult(sub, "toolu_s2", "rt-sub-2");
    awaitSubagentRelease(n, 2, () => {
      subagentStep(sub, "msg_s3", "rt-sub-done", null);
      writeSubagentSidecar(sub, true);
      awaitSubagentRelease(n, 3, () => wakeOnSubagentEnd(n, sub));
    });
  });
}

/**
 * Subagent `sub`'s end wakes the host as Claude Code does: a `user` record
 * holding its task notification, with `origin.kind` `task-notification`,
 * so it is no typed prompt. The woken turn launches a second subagent and
 * leaves it running with its prompt and a first step; nothing moves it on.
 *
 * @param {number} n
 * @param {Subagent} sub
 */
function wakeOnSubagentEnd(n, sub) {
  appendRecord({
    type: "user",
    message: {
      role: "user",
      content:
        `<task-notification><task-id>${sub.id}</task-id><tool-use-id>${sub.callId}</tool-use-id>` +
        `<status>completed</status><summary>Agent "${sub.task}" completed</summary></task-notification>`,
    },
    origin: { kind: "task-notification" },
  });
  /** @type {Subagent} */
  const second = {
    id: subagentId(n + SECOND_SUBAGENT_OFFSET),
    callId: `${sub.callId}b`,
    task: SECOND_SUBAGENT_TASK,
    lastUuid: null,
  };
  launchSubagent(second);
  subagentStep(second, "msg_sb1", "rt-sub-b-step-1", {
    id: "toolu_sb1",
    name: "Bash",
    input: { command: "echo rt-sub-b-1" },
  });
}

/**
 * Runs every hook the settings layers configure for `event`, with `payload`
 * on its stdin, before this returns: the user layer's groups first, then the
 * `--settings` document's, as Claude Code merges its layers. Each one is synchronous on
 * purpose: the daemon applies the event before it answers the hook, so the
 * cue that follows already sees the status the daemon holds, and the hooks'
 * ordering stamps stay increasing. The document's `async` field is ignored.
 *
 * @param {string} event
 * @param {object} payload
 * @param {string} [toolName] the matcher's subject, the event's tool name
 */
function runHooks(event, payload, toolName) {
  const groups = [userSettingsDoc, settingsDoc].flatMap((doc) => {
    const layer = doc?.hooks?.[event];
    return Array.isArray(layer) ? layer : [];
  });
  for (const group of groups) {
    if (!hookGroupMatches(group, toolName)) {
      continue;
    }
    const hooks = Array.isArray(group?.hooks) ? group.hooks : [];
    for (const hook of hooks) {
      if (hook?.type !== "command" || typeof hook.command !== "string") {
        continue;
      }
      const result = spawnSync(
        hook.command,
        Array.isArray(hook.args) ? hook.args : [],
        {
          input: JSON.stringify(payload),
          timeout: 5000,
          windowsHide: true,
        },
      );
      // A hook that cannot start would otherwise fail the spec only when its
      // status never arrives, with nothing naming the cause.
      if (result.error !== undefined || result.status === null) {
        const reason = result.error?.message ?? "no exit status";
        writeLog(`${TAG} hook-error ${event}: ${reason}`);
      }
    }
  }
}

/**
 * Whether one entry of an event's hook list applies to the event. An entry
 * with no matcher runs for every event; one with a matcher runs only when the
 * whole tool name matches it, as the agent CLI matches matchers.
 *
 * @param {any} group
 * @param {string | undefined} toolName
 * @returns {boolean}
 */
function hookGroupMatches(group, toolName) {
  if (typeof group?.matcher !== "string") {
    return true;
  }
  if (typeof toolName !== "string") {
    return false;
  }
  try {
    return new RegExp(`^(?:${group.matcher})$`).test(toolName);
  } catch {
    return false;
  }
}

/**
 * Report what this process sees in environment variable `name`, so a spec can
 * check a spawn's env reached the child. A credential-shaped name (ending in
 * `_KEY` or `_TOKEN`) is reported as the SHA-256 of its value, never the value,
 * so the value never lands in the session's scrollback.
 *
 * @param {string} name
 */
function emitEnv(name) {
  const value = process.env[name];
  let report;
  if (value === undefined || value === "") {
    report = "unset";
  } else if (name.endsWith("_KEY") || name.endsWith("_TOKEN")) {
    report = `sha256=${createHash("sha256").update(value, "utf8").digest("hex")}`;
  } else {
    report = value;
  }
  paint("idle", [`${TAG} RT_ENV ${name} ${report}`]);
}

/**
 * Twenty long chunk lines 80 ms apart, written into the log with no repaint
 * between them, then the idle box.
 */
function emitStreamOutput() {
  let chunk = 0;
  const interval = setInterval(() => {
    chunk += 1;
    writeLog(
      `${TAG} stream ${chunk.toString().padStart(2, "0")} ${"x".repeat(360)}`,
    );
    if (chunk >= 20) {
      clearInterval(interval);
      paint("idle");
    }
  }, 80);
}

/**
 * @param {string} value
 */
function sanitizeOscTitle(value) {
  let sanitized = "";
  for (const char of value) {
    const codePoint = char.codePointAt(0);
    if (codePoint !== undefined && !isUnsafeTitleCodePoint(codePoint)) {
      sanitized += char;
    }
  }
  return sanitized.replace(/\s+/g, " ").trim().slice(0, 240);
}

/**
 * @param {number} codePoint
 */
function isUnsafeTitleCodePoint(codePoint) {
  return (
    codePoint < 0x20 ||
    (codePoint >= 0x7f && codePoint <= 0x9f) ||
    codePoint === 0x061c ||
    codePoint === 0x200e ||
    codePoint === 0x200f ||
    (codePoint >= 0x202a && codePoint <= 0x202e) ||
    (codePoint >= 0x2066 && codePoint <= 0x2069)
  );
}

/**
 * @param {string} value
 */
function findLineBreak(value) {
  for (let i = 0; i < value.length; i++) {
    const char = value[i];
    if (char === "\r" || char === "\n") {
      return i;
    }
  }
  return -1;
}

/**
 * @param {string} value
 * @param {number} index
 */
function lineBreakLength(value, index) {
  return value[index] === "\r" && value[index + 1] === "\n" ? 2 : 1;
}

/**
 * Stands in for a headless `claude -p --output-format stream-json` run that
 * never finishes, as the `FAKE_CLAUDE_STREAM_JSON` knob asks: the `init` line
 * at once, then every `interval` ms the next of a `Read` tool call, an `Edit`
 * tool call (each an `assistant` `tool_use` record and the `user`
 * `tool_result` record answering it) and a `step <n>` text, `n` counting up;
 * every message record carries a fresh `uuid`, the `session_id` and
 * `parent_tool_use_id: null`, as a real stream-json run's do. It never writes a
 * `result` line and never exits on its own; it waits to be killed. A value
 * that is not a positive whole number of milliseconds exits 2.
 */
async function streamJson(interval) {
  const ms = Number(interval);
  if (!Number.isInteger(ms) || ms <= 0) {
    return endAfterWrite(
      process.stderr,
      `fake-claude: FAKE_CLAUDE_STREAM_JSON must be a positive whole number of milliseconds: ${interval}\r\n`,
      2,
    );
  }
  const sessionId = "00000000-0000-4000-8000-00000000f00d";
  const line = (record) => process.stdout.write(`${JSON.stringify(record)}\n`);
  const message = (role, block) =>
    line({
      type: role,
      message: { role, content: [block] },
      parent_tool_use_id: null,
      session_id: sessionId,
      uuid: randomUUID(),
    });
  const assistant = (block) => message("assistant", block);
  const tool = (name, input, result) => {
    const id = `toolu_${randomUUID().replaceAll("-", "")}`;
    assistant({ type: "tool_use", id, name, input });
    message("user", {
      tool_use_id: id,
      type: "tool_result",
      content: result,
      is_error: false,
    });
  };
  line({ type: "system", subtype: "init", session_id: sessionId });
  let tick = 0;
  let step = 0;
  setInterval(() => {
    const kind = tick % 3;
    tick += 1;
    if (kind === 0) {
      tool("Read", { file_path: "src/lib.rs" }, "1\tpub fn step() {}");
    } else if (kind === 1) {
      tool(
        "Edit",
        { file_path: "src/lib.rs", old_string: "step", new_string: "next_step" },
        "The file src/lib.rs has been updated.",
      );
    } else {
      step += 1;
      assistant({ type: "text", text: `step ${step}` });
    }
  }, ms);
  return new Promise(() => {});
}

/**
 * Stands in for `claude auth login`: prints the lines the real CLI prints and,
 * once signed in, writes the credential and account files the daemon's
 * capture reads, as the `FAKE_CLAUDE_LOGIN` knob says. Every path but the hang
 * ends the process; the hang waits to be killed. Arguments after `auth login`
 * (such as `--claudeai`) are accepted and ignored.
 */
async function authLogin() {
  const mode = process.env.FAKE_CLAUDE_LOGIN ?? "";
  if (mode === "" || mode === "ok") {
    const dir = process.env.CLAUDE_CONFIG_DIR;
    if (!dir) {
      return endAfterWrite(
        process.stderr,
        "fake-claude: auth login needs CLAUDE_CONFIG_DIR\r\n",
        2,
      );
    }
    const files = loginFiles(dir);
    if (files === null) {
      return endAfterWrite(
        process.stderr,
        `fake-claude: ${join(dir, ".claude.json")} is not a JSON object\r\n`,
        2,
      );
    }
    process.stdout.write(`${LOGIN_OPENING}\r\n`);
    writeLogin(dir, files);
    return endAfterWrite(process.stdout, `${LOGIN_SUCCESS}\r\n`, 0);
  }
  if (mode === "fail") {
    return endAfterWrite(
      process.stderr,
      "fake-claude: Login failed. (fake)\r\n",
      1,
    );
  }
  if (mode === "hang") {
    process.stdout.write(`${LOGIN_OPENING}\r\n`);
    // A real login waits on the browser here, writing nothing, until it is
    // killed.
    setInterval(() => {}, 1 << 30);
    return new Promise(() => {});
  }
  return endAfterWrite(
    process.stderr,
    `fake-claude: unknown FAKE_CLAUDE_LOGIN value: ${mode}\r\n`,
    2,
  );
}

/**
 * The text of the login's two files: `.claude.json`, keeping the keys a file
 * already there holds and gaining `oauthAccount`, and the OAuth credential.
 * Both are named after the email's SHA-256, so a rerun for the same email is
 * the same identity. `null` when `.claude.json` exists and is not a JSON
 * object, which nothing may be written for.
 *
 * @param {string} dir the `CLAUDE_CONFIG_DIR` the login goes into
 * @returns {{claudeJson: string, credentials: string} | null}
 */
function loginFiles(dir) {
  const claudeJsonPath = join(dir, ".claude.json");
  let existing;
  try {
    existing = claudeJsonAt(claudeJsonPath);
  } catch {
    return null;
  }
  const email = process.env.FAKE_CLAUDE_LOGIN_EMAIL || "login@example.com";
  const digest = createHash("sha256").update(email).digest("hex");
  const tag = digest.slice(0, 12);
  const claudeJson = existing ?? {};
  claudeJson.oauthAccount = {
    emailAddress: email,
    accountUuid: uuidOf(digest.slice(0, 32)),
    organizationUuid: uuidOf(digest.slice(32, 64)),
    organizationName: "Fake org",
  };
  const credentials = {
    claudeAiOauth: {
      accessToken: `fake-access-${tag}`,
      refreshToken: `fake-refresh-${tag}`,
      expiresAt: Date.now() + 8 * 60 * 60 * 1000,
      scopes: ["user:inference", "user:profile"],
      subscriptionType: "max",
    },
  };
  return {
    claudeJson: `${JSON.stringify(claudeJson)}\n`,
    credentials: `${JSON.stringify(credentials)}\n`,
  };
}

/**
 * Writes the login's two files whole through a temp file and a rename, the
 * account document first.
 *
 * @param {string} dir the `CLAUDE_CONFIG_DIR` the login goes into
 * @param {{claudeJson: string, credentials: string}} files
 */
function writeLogin(dir, files) {
  mkdirSync(dir, { recursive: true });
  writeAtomic(join(dir, ".claude.json"), files.claudeJson);
  writeAtomic(join(dir, ".credentials.json"), files.credentials);
}

/**
 * The JSON object at `path`, or `null` when the file is missing. Throws when
 * the file holds anything else: invalid JSON, or a document that is not an
 * object.
 *
 * @param {string} path
 * @returns {any | null}
 */
function claudeJsonAt(path) {
  let text;
  try {
    text = readFileSync(path, "utf8");
  } catch (err) {
    if (err.code === "ENOENT") {
      return null;
    }
    throw err;
  }
  const parsed = JSON.parse(text);
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new SyntaxError(`${path} is not a JSON object`);
  }
  return parsed;
}

/**
 * Writes `text` to `stream` and ends the process with `code` once it has
 * flushed, holding the module here meanwhile: a `process.exit` straight after
 * a write can drop the line on a piped stdout.
 *
 * @param {any} stream
 * @param {string} text
 * @param {number} code
 * @returns {Promise<never>}
 */
function endAfterWrite(stream, text, code) {
  stream.write(text, () => process.exit(code));
  return new Promise(() => {});
}

/**
 * @param {string} path
 * @param {string} text
 */
function writeAtomic(path, text) {
  const temp = `${path}.tmp`;
  writeFileSync(temp, text);
  renameSync(temp, path);
}

/**
 * The uuid shape of 32 hex digits.
 *
 * @param {string} hex
 */
function uuidOf(hex) {
  const groups = [8, 4, 4, 4, 12];
  const parts = [];
  let at = 0;
  for (const length of groups) {
    parts.push(hex.slice(at, at + length));
    at += length;
  }
  return parts.join("-");
}

/**
 * Stores the flag at `argv[index]`, with its value when it takes one.
 *
 * @param {any} out
 * @param {{takesValue: boolean, apply: (out: any, value?: string) => void}} spec
 * @param {string[]} argv
 * @param {number} index
 * @returns {number} the index of the last argument consumed
 */
function applyFlag(out, spec, argv, index) {
  if (!spec.takesValue) {
    spec.apply(out);
    return index;
  }
  if (argv[index + 1] === undefined) {
    return index;
  }
  spec.apply(out, argv[index + 1]);
  return index + 1;
}

/**
 * The positional prompt: the argument after `--`, or any bare argument that
 * is no flag's value. The first one wins, as in the real CLI.
 *
 * @param {{prompt: string | null}} out
 * @param {string} argument
 * @param {boolean} afterSeparator whether a `--` ended option parsing
 */
function takePrompt(out, argument, afterSeparator) {
  if (out.prompt !== null) {
    return;
  }
  if (afterSeparator || !argument.startsWith("-")) {
    out.prompt = argument;
  }
}

/**
 * @param {string[]} argv
 */
function parseArgs(argv) {
  /** @type {{addDirs: string[], prompt: string | null, print: boolean, model: string | null, permissionMode: string | null, skipPermissions: boolean, settings: string | null, conversationId: string | null, resumed: boolean}} */
  const out = {
    addDirs: [],
    prompt: null,
    // `-p`/`--print`: answer once and exit, as Claude's print mode does.
    print: false,
    model: null,
    permissionMode: null,
    skipPermissions: false,
    settings: null,
    conversationId: null,
    // Whether the conversation id came from `--resume`.
    resumed: false,
  };
  // Every flag the shim knows: whether it takes a value, and what it stores.
  // `-p`/`--print` are boolean in the real CLI (print mode is a flag, not a
  // value option), so the argument after them is the positional prompt. The
  // flags the daemon passes but the shim does not act on still need an entry,
  // or their value would read as a bare argument, i.e. as the prompt.
  /** @type {Map<string, {takesValue: boolean, apply: (out: any, value?: string) => void}>} */
  const flags = new Map([
    ["--add-dir", { takesValue: true, apply: (out, value) => out.addDirs.push(value) }],
    ["--model", { takesValue: true, apply: (out, value) => { out.model = value; } }],
    ["--permission-mode", {
      takesValue: true,
      apply: (out, value) => { out.permissionMode = value; },
    }],
    ["--settings", { takesValue: true, apply: (out, value) => { out.settings = value; } }],
    ["--session-id", { takesValue: true, apply: (out, value) => { out.conversationId = value; } }],
    ["--resume", {
      takesValue: true,
      apply: (out, value) => {
        out.resumed = true;
        out.conversationId = value;
      },
    }],
    ["-p", { takesValue: false, apply: (out) => { out.print = true; } }],
    ["--print", { takesValue: false, apply: (out) => { out.print = true; } }],
    ["--dangerously-skip-permissions", {
      takesValue: false,
      apply: (out) => { out.skipPermissions = true; },
    }],
    // Acknowledged with their values consumed, never acted on.
    ["--append-system-prompt", { takesValue: true, apply: () => {} }],
    ["--effort", { takesValue: true, apply: () => {} }],
    ["--output-format", { takesValue: true, apply: () => {} }],
    ["--verbose", { takesValue: false, apply: () => {} }],
  ]);
  let afterSeparator = false;
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    const spec = afterSeparator ? undefined : flags.get(a);
    if (a === "--" && !afterSeparator) {
      afterSeparator = true;
    } else if (spec !== undefined) {
      i = applyFlag(out, spec, argv, i);
    } else {
      takePrompt(out, a, afterSeparator);
    }
  }
  return out;
}

/**
 * The hooks document the spawn's `--settings` path names, or null when the
 * spawn named none or the file cannot be read or parsed. Either failure
 * prints one line and leaves the run hookless rather than failing it: the
 * daemon spawns without hooks when it cannot write the file, and every
 * interactive spawn on this branch passes the flag.
 *
 * @param {string | null} path
 * @param {string} label the word the failure line starts with
 * @param {(line: string) => void} [reportMissing] where a missing file's
 *   line goes: the screen unless given
 * @returns {any | null}
 */
function loadSettings(
  path,
  label,
  reportMissing = (line) => process.stdout.write(`${line}\r\n`),
) {
  if (path === null) {
    return null;
  }
  let text;
  try {
    text = readFileSync(path, "utf8");
  } catch {
    reportMissing(`${TAG} ${label}-missing ${path}`);
    return null;
  }
  try {
    return JSON.parse(text);
  } catch {
    process.stdout.write(`${TAG} ${label}-invalid ${path}\r\n`);
    return null;
  }
}

/**
 * The user settings document, `<CLAUDE_CONFIG_DIR>/settings.json`, or null
 * without a Claude home or when the file cannot be read or parsed; either
 * failure leaves the user layer empty. A missing file is the usual case and,
 * as under the real CLI, is silent on the screen: its line goes to the quiet
 * log. A malformed one prints its line.
 *
 * @returns {any | null}
 */
function loadUserSettings() {
  const home = process.env.CLAUDE_CONFIG_DIR;
  if (home === undefined || home === "") {
    return null;
  }
  return loadSettings(join(home, "settings.json"), "user-settings", logQuietly);
}
