# Plan tab

The Linear board inside rustling-tulip (RT-56): every issue of the host's repos by what is to do, in progress, blocked and done, with the live session that works on each. Mock: [canvases/ops-tower-absorb/ot-plan-board/index.html](./canvases/ops-tower-absorb/ot-plan-board/index.html), lane B, without its briefing band.

## Owner rulings

- **Placement:** a Plan tab, opened from its own activity-rail icon or from a repo already filtered to it.
- **Layout:** repo pills, an Active only toggle and a Backlog chip; four columns (To do in project groups, Doing linked to its live session, Blocked with what it waits on, Done · 7 d); the issue detail docked on the right.
- **No daily briefing:** no suggestions band, no briefing run, no briefing settings, no briefing cost. ops-tower's Questions features are not built either.
- **History:** nothing is imported from ops-tower.

## Orchestrator decisions

- **Opt-in by key:** the board reads Linear with the key the host already holds, only while a client watches it and the host's Linear switch is on. Offline mode, no key or a refused key shows the reason in place of the board.
- **A repo's team:** a team key saved on the repo wins. Without one the daemon infers it: among the workspace's team keys, the one named most by the identifiers in the repo's last 300 commit messages and its branch names, when it has at least three. A repo with neither has no pill, and the header's `No team` menu lists those repos, each with a team picker that saves the key. The daemon reads no file of the owner's own tools.
- **Columns:** by state type and name: completed is Done; backlog and triage are Backlog; a started state named Blocked is Blocked; any other started state is Doing; unstarted is To do. Canceled issues are not shown.
- **Blocked's reason:** the open issues that block it, else its newest comment that starts with `Waiting:`, else nothing.
- **To do order:** projects in Linear's order, then issues with no project; in a group the top-level issues in Linear's order, each followed by its open sub-issues. A group shows seven cards and `{n} more`.
- **Doing's session:** joined on the daemon from the session's branch, label and terminal title, as the Linear title chips are, so it works without the Dashboard open.
- **Refresh:** nothing is read with no watcher. The first watcher reads at once when the last good read is over 30 s old, then every 60 s; Backlog and Done are kept five minutes. A rate limit waits for the reset Linear names, at least 60 s and at most an hour. A failed read keeps the last board, marked stale with its age and the error.
- **Hosts:** the tab shows This PC's board. An all-hosts switch is not built.
- **Tab kind:** `TabContent::Plan` carries no field, one per window set, as Costs and Dashboard are. The repo filter and Active only are saved in `native-ui.json`.
- **Start:** a two-step confirm in the detail pane with an editable prompt and a new-worktree branch, which sends the spawn itself. A Blocked issue also offers `Answer in a session` (the same confirm, its prompt quoting the question) and `Open in Linear`.
- **Phone:** no Plan tab.
- **Landing:** each part lands on `main`; the rail icon comes with the board view, so no release carries a half-built tab.

## Parts

- [x] **PT.1 Wire types.** The feature string, and the watch, backlog, detail and team messages with their types, in `crates/protocol/src/plan.rs`. PT.4 serves them; docs/wire-protocol.md holds their rules. PT.5 adds the tab kind and its open messages.
- [x] **PT.2 A repo's Linear team.** The saved key (`linear_teams` in `state.json`, set or forgotten by `SetRepoLinearTeam`, which sends no reply on success), and the inference (`crates/daemon/src/plan_teams.rs`, `PlanTeams::resolve`). A tie between teams is no team, and an inference is cached ten minutes per repo.
- [x] **PT.3 Board read.** `crates/daemon/src/plan_board.rs`: the paged query, mapping, order, blocked reasons, Done and Backlog, and the wait after a rate limit. An issue in both the open and the done read is listed once, the later `updated_at` winning; a blocker closed as a duplicate is not listed.
- [x] **PT.4a Hub feed.** The Linear hub publishes its key generation and state to the board's owner.
- [x] **PT.4b Watched board.** `crates/daemon/src/plan_hub.rs` and `plan_hub/`: one owner task holds the board; `WatchPlan` answers with `PlanBoard` at once and on each change, a saved team sends every watcher a fresh one, and each issue's `session_ids` join from live sessions.
- [x] **PT.4c Backlog and detail.** `crates/daemon/src/plan_hub/asks.rs` and `crates/daemon/src/plan_board/detail.rs`: the owner task answers `GetPlanBacklog` (a team's Backlog, a copy kept five minutes) and `GetPlanIssue` (one issue's detail, never cached) to the asker alone, and the daemon lists `plan_board`.
- [x] **PT.5 Tab plumbing.** The daemon's tab kind and every client site a new kind touches. `TabContent::Plan`, `OpenPlanTab` and `PlanTabOpened`, the daemon's singleton open (`holds_another_singleton`), the client's `plan_tab.rs` open flow over `TabOpens`, the saved `plan` filters, and a body of one loading line.
- [x] **PT.6 Client model.** `apps/native/src/plan.rs`: the store, filters, grouping, the backlog list, and the lane summary RT-2284 reads. A repo is active with a live session, a Doing issue or an issue a session works on; a picked repo shows even when inactive.
- [x] **PT.7 Board view.** The rail icon, header, columns, cards, empty and error states, with the Backlog column and the No team menu; the client side is `plan_view.rs` and `plan_view/`.
- [x] **PT.8a Docked detail.** The docked issue detail with Go to session and Open in Linear: `plan_detail.rs` and `plan_view/detail.rs`.
- [x] **PT.8b Start and Answer.** Start and Answer in a session, from the detail's actions row: a form for the repo, branch, agent and prompt that spawns into a new worktree and tab: `plan_start.rs` and `plan_view/start.rs`.
- [ ] **PT.9 Docs and live proof.**
