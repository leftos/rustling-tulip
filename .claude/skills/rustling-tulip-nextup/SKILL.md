---
name: rustling-tulip-nextup
description: Profile for the user-level `nextup` skill in the rustling-tulip repo — loaded by `nextup` at its step 0 for this project's plan convention, agents, gates, docs map and landing path. Not a loop of its own; invoke `/nextup`.
---

# rustling-tulip profile for `nextup`

The generic loop is the user-level `nextup` skill; this file supplies only what is rustling-tulip-specific.

siblings: none
linear: rustling-tulip

## Plan and tracker

- The plan lives in Linear: every task is a Linear issue in team RT, per `~/.claude/docs/plan-operations.md`; `docs/plans/MAIN.md` is its generated snapshot, never edited by hand.

  Project order, which is the order the queue is worked: `Session status and screen reading`, `Updates and installer`, `Session lifecycle and daemon CLI`, `Build, test and driver tooling`, `Elevated daemon and security`, `Chat mirror`, `Settings and themes`, `Window, sidebar and tabs`, `Terminal, panes and links`, `Spawn, launch and shells`, `Remote hosts and connections`, `Claude accounts`, `Attention: toasts and Needs you`, `Files, fetch and viewers`, `Phone app`, `Dashboard, Gates and Linear`, `Repos, workspaces and worktrees`, `Agents and subagents`, `macOS and Unix`, `Dictation`, `Docs` and `Backlog`.

  `Build, test and driver tooling` and `Docs` run beside the others rather than waiting their turn, and an issue labelled `needs-design` needs a design pass before it is ready work.

  A bug report, or anything that blocks a project's work, is marked High (or Urgent) priority in the project that owns its files, which puts it first in the queue. Each project's content names its scope and owning files. A new item joins the project whose files or subject it shares; an item no project fits goes to `Backlog`.
- An issue is one item: its title the action, its description the files, who asked and a link to its design file in `docs/plans/` (native client items: `docs/plans/native-client.md`; feature scope: the parity sections in `docs/plans/native-client-parity.md`). Decisions and rulings a brief needs live in that design file or in `docs/`, never in the description. A native feature ticks the parity lines it delivered in `native-client-parity.md` in its own commit.
- A coarse issue (Phase 5, Phase 6, the mobile app's phases, a design that still needs a pass) is a *design* item when its project comes up: split it into brief-sized items (`P<n>.<m>` for the native client), put the split to the user in the decision round before anything is dispatched, and give each part an **add** with `--parent` the coarse issue.
- A review finding the item doesn't fix gets an **add** in the project sharing its files.
- Subplan fate: a design file stays in `docs/plans/` while an open issue or project links it. Once nothing open links it, its durable decisions are promoted into `docs/` (`architecture.md`, `native-client.md`, or a doc of their own) and the design file is deleted in that commit, so under `plan-doc-hygiene` its verdict is promote, then delete. `docs/plans/archive/` holds designs finished before the plan moved to Linear, left as they are; nothing new moves there.
- Feature markers: a project on a feature branch carries `branch: feat/<name>` in its project's content. The first item under it opens the branch and its draft feature PR, and the project gets a tracking issue `Merge feat/<name> (#N)`, last in the project. An item that lands on the branch is **land**ed with the note `on feat/<name>, ships with #N`.
- Pre-loop hooks: `gpui-upstream-check`, which stops at once when its last check is under 7 days old.
- Tracker: **triage** as plan-operations says (GitHub issues reach team RT through Linear's sync; an untriaged one is top-level with no project), each placed in the project that shares its files, else in `Backlog`.
- Pull requests: `gh pr list --repo leftos/rustling-tulip --state open --json number,title,baseRefName`. An unplanned PR gets an **add**, "Review and land PR #N", naming its base branch, its files, whether the checks pass and whether it merges cleanly; a bot's dependency bump goes to `Backlog`.
- Hotspots (two items touching one wait on each other): `crates/protocol/src/{client_message,daemon_message}.rs`, `crates/daemon/src/server.rs` (`dispatch`; a change confined to one `server/<domain>.rs` module conflicts only with items touching that module), and in the native client `apps/native/src/lib.rs` (`RootView`), which every native item mounts into.

## Working mode: ship fast (owner ruling, through Release 2)

The goal is each release as soon as possible, through Release 2; this overrides the user-level loop where they differ.

- **No questions to the owner:** no `AskUserQuestion`, no interview, no decision round put to the owner, branch verdicts included. Every open decision, behaviour and look included, is the orchestrator's: settle it from the docs and code, record it with **settle** `--by orchestrator`, and keep going. The owner polishes once the release is a working daily driver.

  Three questions still go to the owner: where a task asked for in the session goes (`plan-operations.md`, "Release fence"), whether to cut a release ("Releases" below), and the next release's scope after a cut (the **release** operation).

  The no-questions rule covers decisions only. A step that needs the owner's hands or presence (a click over RustDesk, an unlocked console, a sign-in, a hand-test a release waits on) is asked with `AskUserQuestion` the moment it is known, never left as a Blocked issue or a checkpoint line alone.

  **Phone hand checks wait for the end of the mobile app work, and the owner's word closes them (owner ruling).** A check on the owner's iPhone (a TestFlight install, a `docs/remote-hand-checklist.md` section 14 step) is not asked item by item. Each one goes on one running list, the phone's end-of-work checklist in `docs/remote-hand-checklist.md` section 14, which the owner goes through once the mobile app work is done. Building and uploading TestFlight builds is still the orchestrator's.

  The owner is never asked which steps they finished. Once they have been through the list, their feedback, or a "good enough, ship it", closes the whole list: every step counts as checked, each piece of feedback becomes its own issue, and a step they skipped is never chased, since a fault it missed comes back as a bug report.

- **Per item:** the implementer's gates are `cargo fmt --all --check`, `cargo clippy` on the touched crates, and the item's own new or changed tests by name. No reached tests, no full suite, no load-burn, no `--slot critical`.
- **Review:** one `code-review` pass per item. Only real bugs in the item's own change that block the item go back (one fix round). Every other real bug, a pre-existing one or a non-critical one in the change, gets an **add** in `Backlog` (`--kind bug`) and never holds the landing. Hardening, style, coverage wishes and behaviour not asked for are dropped. Nits ride the next change touching their file.
- **Releases (owner ruling):** no release, hotfix included, is cut or published without the owner. Once a milestone set with the owner is complete (every item of `vHotfix`, or of `vNext`, Done), the orchestrator asks with `AskUserQuestion`: the owner runs `/prepare-release` themselves, approves this session running it, or holds. The question says what the release holds and what is still unproven (an owner hand check not done, an unreleased dependency).

  Until the owner answers, nothing of the cut starts: no version bump, tag, signed release build, TestFlight upload for the release or GitHub release. An approval covers that one release. A cut also never comes before every new feature has passed its agent-run smoke test in the real runtime (`prepare-release` Phase 5, a remote feature on a real second machine such as `builder@leftos-buildbox`). A release runs no installer hand test.
- **Full suite:** only at milestones: the end of a project, a push, a feature-branch merge and the release step. A red milestone run becomes the next item.
- **Commits:** prek runs only hygiene and `cargo fmt --check` at commit; clippy runs at pre-push, so a commit is cheap and items commit often.
- **Mocks:** only for a big visual choice (a new view or layout). Small looks are decided by the orchestrator from the existing palette and shown as a `native-shot` at landing.
- **Saved user data survives every update** (CLAUDE.md): a change to a saved file's shape migrates every released shape from `v0.5.1-alpha` on at load, with a test that loads it; every brief that touches a saved format says how the old shape reads.

## Rulings every brief carries

- **Protocol:** additive changes only, the `add-protocol-message` skill's 3-step pattern, no `protocol-version.json` bump for additive changes (CLAUDE.md "When to bump").
- **Both looks (owner ruling):** anything that reads or draws Claude Code's screen is tested with the owner's `ui-themes` mod loaded (`--plugin-dir X:\dev\ui-themes`) and without it. A capture run asks for both looks from the start, and each new reader has fixtures of both (`docs/testing.md`, "captures of both looks").
- **Testable core, thin view:** state that a feature adds (sidebar tree, split tree, tab list, key mapping, span building) lives in plain-Rust modules with unit tests; the GPUI view only renders it and forwards events. The proving command is that module's `cargo nextest run -p <crate> --cargo-profile test-release <filter>`, red first.

## Agents and gates

- Explore: `Explore`. Rust design second opinion: `oracle`.
- Reviewers: `code-review` for every item.
- Gates, each run through the repo's wrapper from the worktree root as `pwsh -NoProfile -File tools/gate.ps1 run --log .tmp/<name>.log --timeout <n> --slot <heavy|light> -- <command>`, never `gate.exe` or a bare `gate` directly (the gate lowers priority, takes a machine-wide slot, logs the whole output and prints the tail; on a machine without gate.exe the wrapper runs the command directly).

  A machine without gate.exe installs it from the gate repo with `pwsh tools/install.ps1`; `--local` keeps a run on this PC. The gate routes `cargo nextest run *` heavy runs to a builder machine; `rt.ps1` gates each of its own cargo commands (so a bare `.\rt.ps1 test` routes too), and agent gates call nextest through the wrapper directly:
  - `cargo fmt --all --check` (light)
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings` (heavy; what `.\rt.ps1 clippy` and prek run)
  - `cargo nextest run -p <crate> --cargo-profile test-release` for each touched crate (heavy); the full suite is `cargo nextest run --workspace --cargo-profile test-release`, then the driver specs with `cargo nextest run -p rustling-tulip-native --cargo-profile test-release --features driver --no-tests warn -E 'test(/^driver::/) | test(/^ui_driver_registry::/) | test(/^ui_driver::/)'`, two gate calls (`.\rt.ps1 test` makes both).

    Never `--release` for tests: that profile's LTO and single codegen unit make every rebuild take minutes. nextest's own `--profile` is not the build profile.
  - `cargo deny check` when `Cargo.toml` or `Cargo.lock` changed (light)
  - the live tier, `pwsh ./rt.ps1 native-e2e` (heavy), and the OS tier, `pwsh ./rt.ps1 native-smoke` (light), when an item's verification names them
- test mode: stable
- stable milestone: Release 1 — v0.1.0-alpha: Claude daily driver
- release step: cutting a versioned release (the first is `v0.1.0-alpha`) from the Linear release pipeline's `vNext`, only after a green full suite (procedure: the `prepare-release` skill).
- test map: `tools/test-map.json` (keys `central`, `ignore`, `rows`: source paths to nextest filtersets), read by `rt.ps1 test -Reached`.

  A landed change's reached tests are `pwsh -NoProfile -File ./rt.ps1 test -Reached -PrintOnly` for the filter (it runs no cargo command; every `rt.ps1` verb that does gates itself), then `pwsh -NoProfile -File tools/gate.ps1 run … -- cargo nextest run --workspace --cargo-profile test-release --no-tests warn -E '<filter>'` so the run routes, and each `reached (features <f>): <filter>` line it prints is its own gate call, `cargo nextest run -p rustling-tulip-native --cargo-profile test-release --features <f> --no-tests warn -E '<filter>'` (a feature filter run without its feature selects nothing and passes silently).

  A central file or an unmapped file runs the full suite. The live and smoke tiers run through `rt.ps1 native-e2e` and `native-smoke`.
- UI that only a person can verify: when a native item's visible result can't be proved by a test, it lands on green gates, and the checkpoint lists it under "hand-test" with what to look at. A **visual fix** (something already landed that looks wrong) is not committed until the user confirms it by hand-testing; edit, ask, then squash (memory: commit-only-after-confirmation).
- Parent-side gate: `git -C <wt> status --short` in the worktree and in the main checkout.

## Traps

- **Probing against the user's live daemon.** Running the native client (or any test daemon) with default dirs attaches to the user's real sessions: the client's `Resize` changes their PTYs, and a probe daemon's startup reap kills every `rt-tracer*` under its binaries dir that its own config dir doesn't reference, so one started with only `RUSTLING_TULIP_CONFIG_DIR` isolated kills the installed app's live sessions machine-wide.

  A spawned daemon sets all of `RUSTLING_TULIP_CONFIG_DIR`, `RUSTLING_TULIP_BINARIES_DIR` and `RUSTLING_TULIP_WORKTREES_DIR` to `.tmp/` dirs (as `rt.ps1 native-e2e` does); a client run against the real daemon attaches only to a throwaway plain-shell session the brief names.
- **GPUI in the workspace makes cold builds heavy.** Once `apps/native` is a member, `cargo clippy --workspace` and `cargo nextest run --workspace` compile GPUI; a fresh worktree's first build does it from scratch. Each worktree keeps its own default `target/` (13–37 GB): a shared `CARGO_TARGET_DIR` mixed up two trees' `protocol` builds. The in-tree `target/` goes when the landing step removes the worktree.
- **No `git stash`** to isolate edits, since parallel agents share the tree: show an error is pre-existing with `git diff -- <file>` instead.
- **No commit in a worktree an implementer is working in.** prek's pre-commit sets the unstaged changes aside while its hooks run and restores them after, so an implementer writing a file in that window can lose the write; a docs commit there waits until the implementer reports.
- **Build and run a live spec in one gated job.** A gated nextest run routes to a builder machine, where no daemon from a separate gated `cargo build` exists, and every live spec fails on "rustling-tulipd.exe not found next to the test binary": run the build and the nextest call as one gated command: `pwsh -NoProfile -File ./rt.ps1 native-e2e -Test <file> -Filter '<filterset>'` does it for one spec.
- **Gate practice in every brief** (CLAUDE.md, the rules after "Nothing calls `gate.exe` directly"): `--cd <worktree>` for a command naming another tree's files, one gate call per step and no `pwsh -Command` chain, `--env NAME=value` instead of `--local` for a variable a test needs, and never a hand-set `GATE_BOX_JOB`.

## Concurrency

- Worktrees: `git worktree add ../rustling-tulip.wt/<slug> -b <slug> <base>` from the main checkout, then `branch.<slug>.base` and `branch.<slug>.landOn` recorded as the user-level `nextup` §3 **Base and target** says (`main` and `main` by default).
- Ceiling: **five** heavy runs (owner ruling); items inside one project often share files, so parallel items come from different projects, or from one project when their file sets are disjoint.
- Depends on, where file lists hide it: the dependencies an issue or its design file names (P4.4b → P4.12c, P4.12b → P4.12c, P4.11 → P4.15b, hook status → the attention feed and the Dashboard); a protocol message one item adds and another item's view consumes.
- Context: read the figure at every landing with `bash ~/.claude/tools/context-usage/context-usage.sh`; refill stops at the user-level `nextup`'s context line.

## Docs map

| What changed | Owning docs |
|---|---|
| Native feature delivered | **land** its issue, delete its section in `docs/plans/native-client.md`, tick the parity lines it covered in `docs/plans/native-client-parity.md`, and record any lasting design decision in `docs/native-client.md` |
| A file, module or flow a task-index row names added, moved or removed | `docs/architecture.md` (Components, Task index) |
| A crate, binary, `rt.ps1` verb, env var or on-disk path added, moved or removed | `CLAUDE.md` (Project shape, Common commands, Environment variables), `docs/on-disk.md`, `docs/README.md` Layout / Build |
| A `rustling-tulipd` subcommand, or how a client starts or retires a daemon | `docs/daemon-cli.md` |
| Session status, recovery, the chat mirror, tracers or the git watcher | `docs/session-runtime.md` |
| How tests run, or which tests a change reaches | `rt.ps1` (`Invoke-Test`), `tools/test-map.json`, `.config/nextest.toml`, `.pre-commit-config.yaml`, this profile's gates; `docs/testing.md`; `docs/architecture.md` Task index |
| Wire protocol | `crates/protocol/src/` doc comments, `docs/wire-protocol.md` when a rule changes |
| Tracer ABI | `docs/tracer-abi.md` |
| A term used in a project-specific sense (a new plan word, a phase name) | `docs/README.md` Glossary |
| A subplan finished | durable decisions promoted into `docs/` (and the feature summary in `docs/architecture.md` "What it does"), then the design file deleted |

## Changelog

The repo keeps `CHANGELOG.md` in its root. Read by the user-level `changelog-and-commit`:

- Every landed item with a user-visible change adds or folds its bullet under `## Unreleased`, in the item's own commit (an item on a feature branch: in its commit there, and the merge carries it).
- Sub-headings, in order: `### Added`, `### Fixed`, `### Changed`. The audience is the app's users: no issue numbers, crate, module or type names.
- The release cut renames `## Unreleased` to `## v<version>` and opens a new empty `## Unreleased` above it (`prepare-release` Phase 3).
- A release section with more than 4 bullets opens with `### Highlights` before `### Added`: up to 4 bullets naming what matters most to users in the release, each in the same bullet style.
- Plan (Step 2b): **land** each item after its commit.

## Landing

- Commit in the worktree (fast-forward it onto its `landOn` branch first if that moved; rerun the gates if that brought in new commits). Commit messages: ≤4-char type tag, imperative, ≤72-char subject, the session's attribution trailers. A stacked item lands after the item under it.
- From the checkout that has `landOn` out (the main checkout for `main`): `git merge --ff-only <slug>`, then `git push origin <landOn>` when `origin/<landOn>` exists (a local session branch is not pushed; it ships with its own branch). Pushing straight to `main` is the user's standing rule for this solo repo. A session running from a worktree offers `/ship` at each push point instead of pushing (user-level `nextup`, "A worktree session offers a ship instead of a push").
- An item under a feature marker (user-level `nextup` §3, "Feature branches") has `landOn` = `feat/<name>`: the `--ff-only` merge runs in the feature worktree (`../rustling-tulip.wt/feat-<name>`) and `git push origin feat/<name>` follows; the item is **land**ed with the note `on feat/<name>, ships with #N`, and the feature PR into `main` merges only through the user-level `ship` on the feature branch. The repo has no CI, so the gates above stand in for the PR's checks.
- **Merge a feature when it is ready (owner ruling):** once every item under a feature marker is landed on its branch and its merge issue has no open blocker, the orchestrator runs `ship` on the feature branch itself, without asking and without waiting for the owner's `/ship`; a ready feature is never held.
- Then, once `git cherry <landOn> <slug> <base sha>` prints no `+` line (user-level `nextup` §4 step 6): `git worktree remove ../rustling-tulip.wt/<slug>` && `git branch -D <slug>`.
- The main checkout hosts at most one implementer, and none while a gate runs there.
