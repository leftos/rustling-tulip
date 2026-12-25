---
name: gpui-upstream-check
description: Use when the rustling-tulip-nextup profile's pre-loop hook names this skill, when the owner asks what is new in upstream gpui or invokes /gpui-upstream-check, or when a gpui bug might already be fixed upstream.
---

# gpui upstream check

The client builds on **our fork** of gpui, `leftos/gpui` branch `rustling-tulip`: an upstream **pin** plus our own commits. Upstream is `zed-industries/gpui`. This skill lists what upstream landed since the last check, sorts it by what reaches this client, and files at most one task.

It reports; it never moves the fork, edits a `Cargo.toml` or runs a build. The update is the filed task's work.

The clone is `X:\dev\_ext\gpui` (remotes `origin` = our fork, `upstream` = zed-industries). Read `X:\dev\_ext\_notes\leftos\gpui\README.md` first: it says what each of our commits is for. The state is `docs/.gpui-upstream.json` here: `checked`, the last upstream commit read, and `date`, the day it was read.

## 1. Is it due?

From the pre-loop hook, stop with one line, `gpui checked <date>, not due`, when `date` is under 7 days ago. Any other invocation always runs.

## 2. List the change set

```bash
G=X:/dev/_ext/gpui; LAST=<checked>
git -C $G fetch upstream
git -C $G rev-list --count --no-merges $LAST..upstream/main
git -C $G log --no-merges --diff-filter=A --name-only --format= $LAST..upstream/main -- release_notes
git -C $G log --no-merges --format='%h %s' $LAST..upstream/main
git -C $G log --no-merges --name-only --format='commit %h %s' $LAST..upstream/main -- crates/gpui crates/gpui_platform crates/gpui_platform_apple crates/gpui_platform_ios crates/gpui_platform_macos crates/gpui_platform_windows crates/gpui_renderer_d3d11 crates/gpui_renderer_metal release_notes
git -C $G cherry -v upstream/main origin/rustling-tulip
```

A count of 0 goes straight to step 5. A failed fetch, or a `checked` commit that is not an ancestor of `upstream/main`, stops the check: report it and leave the state file as it is.

## 3. Sort it

Dispatch one read-only agent (`general-purpose`) with the lists, the notes README's path and this section. It writes `.tmp/gpui-upstream.md`. Upstream adds one file per noteworthy change under `release_notes/{breaking,added,changed,fixed}/`; a commit that adds none is judged by its diff, never by its subject alone.

The last `log` above lists the files each commit touches in the crates the client builds on. Read the diff of every commit there that adds no note (`git -C $G show <sha>`), however plain its subject: step 5 moves `checked` past it, so a change skipped here is never looked at again.

Every added note, and every commit without a note in that list, gets a row in one of these groups:

- **Wanted:** a fix or feature that reaches this client, with the client file or open Linear issue it helps. iOS and touch changes are looked at first.
- **Breaking:** an API or behaviour the client uses that changes, with the client files to edit (`rg` the name in `apps/`).
- **Ours:** a change that makes one of our fork commits unnecessary or conflicts with it. Read the state of each upstream PR the notes README names (`gh pr view <n> --repo zed-industries/gpui --json state,mergedAt`).
- **Not ours:** a count only (Linux, web, GPU backends the client does not use).

A row claims reach only with a client `path:line`; without one it is Not ours. Check the Wanted and Breaking rows' citations before using them.

## 4. File one task

With at least one Wanted, Breaking or Ours row, there is one open issue titled `Update gpui to upstream <short sha>`:

- None open: **add** it to the `Backlog` project (`--kind improvement`), its description the rows of the three groups and the target commit.
- One open: comment the new rows on it and change the sha in its title. Never file a second.

It is Urgent only when a Wanted row fixes a crash or a security fault that this client can reach; say which in the first line. Otherwise it gets no priority.

An open issue that a Wanted row fixes gets a comment naming the upstream commit.

## 5. Record and report

Write `checked` (the full sha of `upstream/main` as listed) and `date` into `docs/.gpui-upstream.json`, and commit that file alone as `docs: record the gpui upstream check`, by the profile's landing path.

Tell the owner in plain words: how many changes, the ones worth having, what would break, and the task's identifier.
