# Conversation fork fallback (RT-2432)

Right after a Claude session is backgrounded, its record's conversation id is the forked copy's, which has no transcript until the copy's first prompt. Until then Restart, Resume, Recover and the chat must use the conversation the copy forked from. This file holds the design the RT-2432 parts are briefed from; the invariant pass behind it is on RT-2432.

## Decisions (orchestrator, open to the owner)

- The raw `conversation_id` stays the copy's id. Every reader that is not listed below keeps reading it: snapshot and dispatch links, Dashboard, costs, subagents, discovery's exclusions, hook pinning and waiters.
- A new record field `fork_origin: Option<ForkOrigin>`, `ForkOrigin { copy: String, earlier: Vec<String> }`, set only by an injected fork-copy `SessionStart` (the report's `background_copy` equals its `conversation_id`) that changes a `Some` id. `copy` is the new id; `earlier` is the previous raw id followed by the previous `earlier` when the previous `fork_origin.copy` equals the previous raw id, capped at 4 entries.
- The fallback counts only while `fork_origin.copy == conversation_id` (keyed to its copy), so a later id change by any route (`/clear`, `/resume`, discovery, the plain-shell `take()`) turns it off without a clear at each site. A same-id re-report changes nothing. The writer also sets `fork_origin = None` on any other id change, as tidiness.
- `SessionRecord` gets a pure method listing the candidates: the raw id, then `earlier` while the key holds; none when the raw id is `None`. One daemon helper returns the first candidate whose transcript exists (`conversations::exists`), run by each caller off the record lock with the caller's own folder.
- The field is persisted in the orphan sidecar (`OrphanMeta`, `#[serde(default)]`, so an old sidecar reads it as `None`) and the record mirror; it is not on the wire snapshot.
- History: `HistoryEntry` gains an additive `#[serde(default)]` list of fallback conversation ids, filled by both `entry_from_record` and `entry_from_meta`; `conversation_id` stays raw. `conversation_candidates` offers the raw id, else the first fallback whose transcript exists. A conversation the user picked in the Recover dialog is never swapped.
- Restart and Resume (`rerun_request`) resume the first existing candidate. Accepted trade-off: when the copy was left running ("exit and keep it running") and has no transcript, Restart resumes the original and the two may diverge.
- The fallback id is never stopped at a kill: the stop list stays `background_copies`.

## Chat rules

- The chat's identity is the raw id: live-line tags and the "Conversation cleared" row follow it. Only the tailed path may be a fallback's.
- `Conversation` carries the raw id, the tailed path and an `on_fallback` flag. `follow_conversation` re-reads when the raw id differs, or while `on_fallback` is set; the existence check runs only then, and stops at the first sighting of the copy's file. No timer is added.
- When only the id changes and the path stays the same (the move itself), the id is updated in place with no switch. `switch` adds the cleared row only when the raw id changes, so the move to the copy's file once it exists adds none.
- `tool_result_source` tries the candidates in order.

## Case table

O is the original, C1 and C2 copies; "exists" means the transcript file exists when the id is used.

| Raw id exists | Fallback (keyed) | Fallback exists | Restart resumes | Chat tails | Recover offers |
|---|---|---|---|---|---|
| yes | none | – | raw | raw | raw |
| no | none | – | none (empty Claude) | raw path, waits | nothing |
| C1 yes | [O] | any | C1 | C1 | C1 |
| C1 no | [O] | yes | O | O, then C1 once it exists, no cleared row | O |
| C1 no | [O] | no | none | C1 path, waits | nothing |
| C2 no | [C1, O] | C1 no, O yes | O | O | O |
| C2 no | [C1, O] | C1 yes | C1 | C1 | C1 |
| C2 yes | [C1, O] | any | C2 | C2 | C2 |
| after `/clear` or `/resume` | not keyed | – | the new id if it exists | new id | new id |
| None after the plain shell's `take()` | not keyed | – | n/a | none | nothing |

## Parts

- [x] Part 1: the record field, writer, sidecar, candidates helper, Restart and Resume, history and Recover.
- [ ] Part 2: the chat mirror and tool results.
