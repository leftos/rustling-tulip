# Hook relay: hook events through one resident process

Status: the serving half of the relay and both sides of the handover are built (see "What is built"); nothing starts the relay, and the rest of this design is not built. Owner: it ships in the next release. The code map and the measurements follow the design; their line numbers are from main at c2d2aff45.

## What is built

`rt-tracer relay --config-dir <dir> --port <port> --build <text> [--replace]` (`crates/tracer/src/relay.rs`, `relay/`) listens on loopback, answers hooks, queues each session's events and delivers them through the shim's `hook::deliver`. It runs on tokio.

It ignores the `RUSTLING_TULIP_*` variables, works from the config folder, and holds `relay-{port}.lock` there until it serves and owns its control channel (`docs/on-disk.md`). On Unix it raises its soft limit of open files to at most 4096 and never lowers it.

Its control channel `rt-relay-{port}` answers `status`, `quit` and `take`; an unknown message gets `unsupported`. `quit` answers what was accepted, empties the queues within their budgets and exits; during a handover it is `refused` as `busy`.

`take` hands the listening socket to the relay that asks (`relay/give.rs`, `give/steps.rs`, `peer.rs`): the old side of "Handover protocol", with its `refused`, `offer`, `yours` and `drained` answers and the new relay's `adopted` and `serving`.

With `--replace` a start takes over from a serving relay of another build (`relay/take.rs`, `take/steps.rs`): the new side. Without it, a second start while a relay serves just exits; no `ensure` mode exists.

| Exit code | Meaning |
|---|---|
| 0 | Asked to quit, or gave its socket to a newer relay (or printed its help) |
| 1 | Bad arguments or another failure |
| 3 | A relay already serves (with `--replace`, one of the same build) or is starting |
| 4 | The port is held by something else |
| 5 | Started elevated; nothing is written |
| 6 | The control channel is held by something that is no relay of this user |
| 7 | Whatever holds the control channel does not answer within 2 s |
| 8 | With `--replace`: the relay that serves refused or failed to hand over and serves on, or was gone by the time it was asked |

Rulings that the design below does not state (the limits are the constants in `relay/queue.rs`, `relay/request.rs` and `relay/listen.rs`):

- A session id that is too long or unsafe has its event answered 200 and dropped.
- Past the total event cap, the oldest event of the queue with the most events is dropped; past the byte cap, that of the queue with the most bytes. The session cap counts sessions with an event waiting or in flight, and a new session past it has its own event dropped.
- Every log line a request can cause, failed accepts and crashed deliveries included, is counted and written at powers of two.
- Accepting pauses only when the system is out of handles or memory; any other accept error is retried at once.
- On macOS, a control socket of another user that refuses the connection, or that this user may not remove, counts as a held channel (exit 6).

## Design

- **Host:** a relay process, `rt-tracer relay`, run from the content-addressed cache copy, never from `rt-hook.exe`, which must stay replaceable. Not a port of the daemon: the daemon exits when idle and restarts on updates, and a refused connection prints an error line in every session.
- **Port:** a fixed 8793 on loopback for the default, non-elevated profile only, with an environment override for tests. Other profiles, elevated daemons and isolated runs keep command entries.
- **One shared URL** in the user entries and the injected ones: Claude Code posts an event once when both name the same URL, and the `--settings` copy wins.
- **What it does:** answers an empty 200 once the body is read, stamps the arrival time, and forwards each session's events in order to the daemon `daemon.json` names, after `/proof`. With no daemon it drops the event, as the shim does. No spool.
- **It is never down while entries name it.** A refused connection is loud whatever `onFailure` says, so an update hands the listening socket over without a refusal (see "Handover"), and the relay is kept up by the daemon, by the `SessionStart` shim and by a login start.
- **Uninstall and turning hooks off remove the entries before the relay stops**, and ship in the same release as the user entries.
- **Entries that move:** all but `SessionStart`, which takes only command hooks. `MessageDisplay` moves only once the daemon drops lines that arrive after their turn's `Stop`: over HTTP that happened in 27 of 40 one-batch replies, against 4 of 40 today.
- **Version floor:** Claude Code 2.1.295. An older or unknown version keeps command entries; so does a user whose `allowedHttpHookUrls` or `httpHookAllowedEnvVars` leaves the relay out.
- **Migration:** command entries exist since v0.10.0-alpha. They are rewritten in place, and back when the relay is unusable. A test loads a settings file in that release's shape.
- **Known weakness, open to the owner:** an HTTP hook cannot check `/proof`. While the relay is down, another local process could take the port and receive event bodies, prompts included. The release notes say it.
- **Before the release that changes the entries,** claude-config gets an inbox request with the entries and the port.

## Handover

Both sides are built: the socket transfer, the control channel's `status`, `quit` and `take`, `--replace`, and `Connection: close` on every answer. The cache copy's name and anything that starts a relay are not built.

- **The new relay asks the old one for its listening socket** over a private control channel, `rt-relay-{port}` (a named pipe, or a Unix socket on macOS), open to the same user only. Windows duplicates the socket with `WSADuplicateSocketW`, macOS sends it with `SCM_RIGHTS`.
- **The old relay keeps its copy until it exits**, and accepts again if the new one fails before the old has said `drained`. The two never accept at the same time; connections made meanwhile wait in the listen queue.
- **Order holds across it:** the new relay answers and queues its events at once, and forwards none until the old one reports its queue empty, or is dead. Its stamps start above the old one's last.
- **Every answer carries `Connection: close`**, since an idle kept-alive connection cannot be handed over.
- **The cache copy is named `rt-relay-{hash}`**, since a daemon's startup reap kills a cached `rt-tracer-{hash}` that no sidecar names, and released daemons do that too.
- **Two ways to start:** without a flag it exits when any relay serves; `--replace` takes over from another build and is for the daemon only.
- **No relay is known by the pid the TCP table gives:** after a handover that is the process which first bound the port.
- **Ruled out:** address reuse (Windows leaves which socket gets a connection undefined), quit-then-bind (it refuses connections), a handle inherited at spawn (the old version's spawn code would run in every update), and a small front process that is never replaced (it needs this handover too the day it changes, and leaves hooks hanging when its worker is dead).

The actors, the numbered invariants and the probes are in a comment on the relay's own issue, RT-2542; the exact protocol is below.

## Handover protocol

"Old" is the serving relay, "new" the one that takes over. Part A is old's side, part B new's (`--replace`). Old's side is frozen once a release ships it: every later version must work with it.

**Start lock.** A starter takes `relay-{port}.lock` before anything else (busy: exit 3) and lets it go once it serves and owns the control channel. A full `relay.log` is renamed only after the starter found nobody on the channel, or, after a takeover, once new owns the channel and has let the lock go. Whoever asks a relay to quit holds this lock from before asking until that relay's process has ended.

**Finding a relay.** A starter that holds the lock asks the channel for `status`, 2 s for connecting and the answer together:

| Channel | no flag | `--replace` |
|---|---|---|
| nobody there, or the link closes without an answer | bind afresh; a port in use is exit 4 | the same |
| a relay of the same build | exit 3 | exit 3 |
| a relay of another build | exit 3 | take over |
| no answer in 2 s | exit 7, nothing is killed | exit 7 |
| another user's, or an answer that is no relay's | exit 6 | exit 6 |

**Steps.** One JSON object a line. Unknown fields and unknown `refused` reasons are tolerated. On the handover's own link any unexpected message, `status` and `quit` included, ends the handover.

1. New opens old's process (to wait for it and to end it; if it cannot, or old has left since `status`, it exits 8 and the starter tries again) and sends `{"type":"take","protocol":1,"build":…,"config_dir":…}`.

   It goes no further than this, and exits 8, when the process the system names for the channel is not the pid in the `status` answer. A handover that fails later leaves the link open until new's process has ended, since old ends new as soon as the link closes and its reason and exit code would be lost.
2. Old compares the config folders by canonical path and opens new's process, the one the system names for this connection, with the right to wait for it and to end it. It answers `{"type":"refused","reason":"config_dir"|"protocol"|"busy"|"quitting"|"process"}` and serves on, or duplicates the socket and answers `{"type":"offer"}`: on Windows with `"socket"`, the shared description in hex; on Unix the descriptor rides on that line's own `sendmsg`, and new reads with `recvmsg` only.

   The `process` reason also refuses a `take` from old's own process, one whose socket cannot be duplicated, and one whose sender has hung up by the time its process is open, since the pid may be another process's by then. Nothing may follow `take` before the answer: more data on the link is refused the same way.
New waits at most 2 s for `offer`, the writing of `take` included, and again for `yours`, since a hung old relay would otherwise keep it and the start lock for good.

3. New opens the copy, checks its address, that it listens and on Windows that it does not share its port, registers it with its runtime and sends `{"type":"adopted"}`. Old waits at most 1 s for it, its own write included.
4. Old ends its accept loop, waits until it has really ended, sets `last = max(now, last)` and from then on stamps `last + 1` without looking at the clock. It sends `{"type":"yours","last_stamp":<last + 256>}`: it can still stamp one event for each of its 256 connections at most.
5. New stamps above it, sends `{"type":"serving"}`, accepts, answers and queues, and forwards nothing. Old waits for it at most 1 s from the moment its accept loop ended, its own writes included.
6. Old answers every connection it accepted, empties its queues as a quit does, sends `{"type":"drained"}` and exits 0. Writing `drained` has a limit of 1 s, as `serving` does; when it runs out, old ends new and accepts again.
7. New starts forwarding, closes its link, waits for old's process to end, and takes the channel's name, trying every 100 ms, whatever the error, for as long as it takes while it serves: it never exits over the name. Then it lets the start lock go.

   On Windows an open server end keeps the pipe's name; a client's open handle alone does not.

**When it goes wrong.**
- **Before `offer`:** old serves on; it never stopped.
- **From `offer` until `drained` is written,** when new is late, sends something wrong, closes the link or dies: old ends new's process at once.

  Before `yours` it is still accepting. From `yours` on it accepts again, with the clock, once new's process has ended or 500 ms after a kill the system took. A kill the system refuses is tried again every 500 ms, and old does not accept until new has ended. So the two never accept at once, and a hook waits about 1.5 s at worst when the system takes the kill.
- **New gets no usable answer before `yours`** (`refused`, a wrong message, a closed link, a wait that ran out, a copy it cannot use): it exits 8.
- **Old dies before `yours`:** new exits 8; a crash refuses connections, as any crash does. New takes old for ended only once the link is read to the end, so a `yours` written just before a crash still counts.
- **From `yours` on new never gives up:** on an unexpected message it stops reading and serves on, and it forwards once old's process has ended or new has ended it.
- **Old dies from `yours` on:** new serves from its copy and forwards once old's process has ended.
- **Old's process has not ended 10 s after `serving`,** whether or not `drained` arrived: new ends it, then forwards, if it has not yet. A kill the system refuses is tried again every 500 ms; after one it takes, new waits at most 500 ms for the end.
- **`quit` or a second `take` on another link during a handover:** `refused`, `busy`. `status` there is answered as always.
- **"Ended" is what the system says:** a process that does not exist, a zombie (on macOS the daemon that started a relay may not have reaped it) or another process under the pid. A lookup that fails says nothing. Old orders a kill before it accepts again even when it saw new end.
- **Old's handover task fails:** its claim is given back; new's process is ended when `offer` was sent, and old accepts again.

**Child processes.** A relay starts none while a socket is being adopted: the copy is inheritable for a moment.

## Parts

- [x] The relay: serving, forwarding and its control channel.
- [x] Giving its socket to a newer version that asks (RT-2555).
- [x] Taking the socket over with `--replace` (RT-2556).
- [ ] The daemon keeps it running; `rt.ps1 stop` and the installer know it.
  - [ ] Share the relay's names and port, and clean up a test daemon's relay (RT-2561).
  - [ ] Start and supervise the relay from the daemon (RT-2562).
  - [ ] Stop the relay on uninstall and from `rt.ps1 stop` (RT-2563).
- [ ] Injected entries go over HTTP.
- [ ] User entries, migration, the `SessionStart` shim, the login start, and the uninstall clean-up, all together.
- [ ] Late `MessageDisplay` lines dropped, then `MessageDisplay` moved.

PROTOCOL: 1 overlay: none, read CLAUDE.md; 2 README: done (long output, read in part; glossary entries searched); 3 Task Index: rows "Report agent status from CLI hooks", "hook-settings environment", "Add a per-host, per-agent setting"; 4 design docs: hook-status.md, spikes/hook-status.md; 5 source: done; 6 tree search: claude CLI changelog cache and claude.exe strings (no web fetch tool). Some reads used Bash cat/rg, wider than the read-only-git rule; nothing was written but this file.

## RT-2540 map (main at c2d2aff45)

### Findings that change the design
1. An app session today starts TWO processes per event: the injected `<cached rt-tracer> hook --session` and the user-settings `rt-hook.exe hook --from-env`, which exits at once on RUSTLING_TULIP_HOOKS_INJECTED (crates/tracer/src/hook.rs:111). A session outside the app starts one that also only exits. So the user entries never report anything outside an app PTY, and need no secret there.
2. Claude runs every matching entry: there is no "http first, command as fallback". The command shim can remain only where it is the sole entry (SessionStart, old CLI, elevated, blocked allowlist, port taken).
3. The daemon idle-exits after 30 s with no client and no live session (crates/daemon/src/idle_exit.rs:1-37). A listener in the daemon is then gone while claude sessions outside the app keep posting.
4. The uninstaller never removes the user-settings entries (no "hook" match in tools/installer; tools/installer/*.nsi Section "Uninstall" ~455-500). Harmless-ish for a command entry; with http it leaves every event posting to a dead or foreign port.

### 1. Entries today
- Injected: crates/agents/claude/src/hooks.rs HOOK_EVENTS:58-74, hook_plan:157-179, build_hook_settings:205-258 (env marker + one exec-form command per event, async except SessionEnd). Written by crates/daemon/src/server/spawn/hook_settings.rs write_hook_files:169-245 to sessions/<id>/hook-settings.json, passed as --settings; removed on graceful stop (remove_hook_settings:93). CLI version gates MessageDisplay (< 2.1.152).
- User (~/.claude/settings.json or CLAUDE_CONFIG_DIR): install_user_hooks hooks.rs:647, remove_user_hooks:672, user_hooks_state:759, fit_table:595, user_entry:471. Ours = args exactly ["hook","--from-env"] and command = shim path (Ours) or a file named rt-hook[.exe] (Stale), hooks.rs:261-346. Anything else, including any http handler, is the user's.
- Daemon side: crates/daemon/src/server/agent_hooks.rs set:193-229, edit_settings:239 (backup once, CAS, atomic), spawn_startup_refresh:377, refresh_one:401-445 (On/Partial: refresh shim; Stale: rewrite; Off: nothing). Elevated: unsupported. Isolated (RUSTLING_TULIP_CONFIG_DIR set): edits only under .tmp (:193-196).
- Shim binary: binary_cache.rs hook_shim_path:122, ensure_hook_shim:151 -> <data>/hook-shim/rt-hook.exe, a byte copy of the cached tracer.
- Env: tracer_client.rs:459-466 sets RUSTLING_TULIP_SESSION_ID and RUSTLING_TULIP_HOOK_CONFIG_DIR in every PTY; the injected marker comes from the --settings env block.
- Shim path: main.rs (tracer) dispatch on argv[1]=="hook" -> hook.rs run_invocation:200, run_from:254 (read first JSON value from stdin, read daemon.json port/auth_token), post:465 (connect, GET /proof with random challenge, prove:537, then POST /hook/{id} with Bearer, X-RT-Hook-Time = ns at process start, X-RT-Hook-Source: user for user layer). BUDGET 2 s :32. No queue, no retry: any failure drops the event.
- Daemon: server.rs build_loopback_router:820-828; server/hooks.rs hook_handler:51-112 (elevated peer check, bearer, 1 MiB body, unknown session held in PendingHooks), proof_handler:133, hook_time:164; hook_status.rs deliver:403 (user_rule, live line vs report), apply_signal:310, apply_to_record:615-652.

#### Order
- apply_to_record drops any event whose time is <= the last applied for the session, and any event with NO time (hook.rs doc; hooks.rs:164). An HTTP hook sends no time, so the relay (or daemon) must stamp on arrival, strictly increasing, and forward one session's events FIFO; an out-of-order forward loses the older event for good.
- Status/pending input depend on order for UserPromptSubmit, PreToolUse, PostToolUse(Failure), PermissionRequest, Notification, Elicitation, Stop, StopFailure, SubagentStop. Late PostToolUse after Stop = stuck Working; PreToolUse/PermissionRequest after PostToolUse = stale prompt. PermissionRequest follows PreToolUse by 90-300 ms.
- SessionStart/SessionEnd: conversation id pin and hand-back (hook_status.rs:176-245, 1312).
- MessageDisplay: published as a live line, not through the ordering check (hooks.rs handler doc; deliver), joined by index; its time only reopens a closed turn.
- All events carry session_id, transcript_path, cwd, permission_mode, hook_event_name; per-event fields are in docs/plans/hook-status.md "Sources". The daemon reads them in crates/agents/api/src/hook_vocabulary.rs (map, details, live_line).

#### Variants
Remote: each host's daemon and hooks are local to that host; nothing crosses the network. Elevated: own profile, user hooks unsupported, /hook refuses a lower-integrity TCP peer (a relay would be that peer). Isolated/dev: crates/dev-daemon/src/env.rs; must never bind the shared port.

### 2. Long-lived processes
| Process | Once | Update | Found again | Stopped by |
| rustling-tulipd | instance_lock::acquire per config dir (main.rs:262) | apply-update stops it; client retires old (supervisor.rs ensure_running:437, retire_daemon:1067) | daemon.json + /proof; idle-exits | rustling-tulipd shutdown (uninstaller RT_STOP_DAEMON), rt.ps1 stop |
| rt-tracer | per session, named pipe | survives, runs cached copy | sidecar + pipe | session stop; rt.ps1 stop (Invoke-Stop:812) |
| bridge | per SSH connection | - | logon_task.rs | - |
| login entry | HKCU Run "rustling-tulip-daemon" daemon --detach (autostart.rs, detach.rs) | refresh_registration | - | uninstaller DeleteRegValue |
| update launch | update-core launch_detached:915 (breakaway, detached) | - | - | - |

Options:
(a) Fixed second port in the daemon. Cheapest: no new process, no forwarding, no proof hop, elevated peer check still works. Cost: lost for every http event while the daemon is stopped, restarting, updating or idle-exited, AND connection refused per event in sessions outside the app (whether Claude Code shows that is unmeasured). Today the same events are lost silently (no queue, no retry), so the new cost is noise plus port exposure. rt-hook cannot be a per-event fallback (finding 2). Needs a change to idle exit and a login start to be tolerable.
(b) Separate relay (recommended): `rt-tracer relay` (std only, beside hook.rs; already has getrandom, proof functions, daemon.json reading). Must run from the content-addressed cache (tracer_client::cached_tracer_exe), NOT hook-shim/rt-hook.exe, or ensure_hook_shim cannot replace the shim. binary_cache::gc (:323, call main.rs:748) and apply-update's "nothing runs from the install folder" are satisfied by a cache copy. rt.ps1 stop's rt-tracer* match kills it (fine, full teardown). Events in a daemon gap are accepted (200) and dropped or held briefly.
(c) Tracer: one per session, none for sessions outside the app, dies with the session, and its ABI is additive-only. Not a host.

### 3. Port
One fixed port, default profile only (suggest 8793; taken on the owner PC: 8771, 8768, 8790; RT's tailnet default is 8787). Any daemon with RUSTLING_TULIP_CONFIG_DIR set, or elevated, keeps command entries and starts no relay; tests opt in with a RUSTLING_TULIP_RELAY_PORT override. Then no second profile can receive the first one's events. Port taken or reserved (Windows excluded ranges, unmeasured): relay fails to bind, daemon writes command entries. Before writing http entries the daemon must prove the listener is its relay (a challenge like /proof), not merely that something answers.

### 4. Security
- Today /proof guarantees prompts go only to a holder of this run's token (tracer-protocol/src/proof.rs).
- HTTP hooks cannot verify the listener. A secret header protects the relay from callers, NOT prompts from a squatter: the squatter receives body and header. Residual risk: while the relay is down, any local process, including another user's, can bind the port and read prompts, tool inputs and answers. Only mitigation is keeping the relay up (SO_EXCLUSIVEADDRUSE semantics while bound).
- A secret header would stop local forgers of status events; an injected entry can carry a literal header (the settings file is per session, under the user profile). User entries get it only through allowedEnvVars from an env the tracer sets; sessions outside the app have none and need none. Recommend no secret in v1 beyond header+Host, or a literal per-install header if forgery matters.
- Relay must require X-RT-Hook: 1, Host exactly 127.0.0.1:<port>, no Origin, POST only, a bounded body, session id [A-Za-z0-9_-] (hook.rs is_safe_session_id:130). A web page can send a simple cross-origin POST blind, but not a custom header without a preflight (refuse OPTIONS); the Host check stops DNS rebinding.
- Never let a header name a config dir or path to read (a UNC path would leak credentials). The relay gets its config dir from its own argv.

### 5. Claude Code versions
From ~/.claude/cache/changelog.md: HTTP hooks 2.1.63; onFailure "block" for command and http 2.1.295; MessageDisplay 2.1.152 (hooks.rs). Installed: 2.1.358. allowedEnvVars' first version, and what an older CLI does with an http entry or an unknown onFailure key, are UNKNOWN (a Settings Warning dialog, or the whole file rejected, are possible). Gate on the spawn's version probe (server/spawn/agent_version.rs:59) with a floor of 2.1.295; unknown version = command entries. claude.exe strings show: allowedHttpHookUrls, httpHookAllowedEnvVars (intersected with each hook's allowedEnvVars), a sandbox network check on HTTP hooks, and some "credential" env names that are never interpolated. The repo's installer of user hooks has no version input today (Agent::install_user_hooks, agents/api/src/lib.rs:1099).
MUST MEASURE (spike, first): (1) whether a refused connection shows an error line in the TUI, per event, with onFailure continue; (2) MessageDisplay added latency; (3) whether identical http URLs are deduplicated across settings layers (believed yes, not checked here; use distinct URLs anyway); (4) whether allowedEnvVars sees the --settings env block; (5) SessionEnd under http in the 1.5 s budget; (6) proxy variables against 127.0.0.1; (7) SessionStart refusing http (given by the task, not verified).

### 6. ~/.claude/hooks/hookserver (read only)
- Supervisor/worker (supervisor.py): supervisor holds the listening socket, never accepts, shares it to a worker (socket.share); connections queue in the backlog, so replacing or crashing a worker delays and never refuses. Job object kills workers with the supervisor.
- Hand-over: new worker reports ready, then old retires and finishes in flight. Needed there because files change often.
- Bind (supervisor.py bind): SO_EXCLUSIVEADDRUSE, deep backlog (4096).
- Restart after crash: scheduled task, at logon plus every minute (hook-server-task/register-hook-server.ps1); waits for the port to be free.
- Wake from sleep: heartbeat late, so TAKEOVER_WAIT of two beats before judging a worker dead. A single-process relay with no heartbeat needs none of this.
- web.py: exact Host list, X-Claude-Hook header, one request per connection, body cap.

### 7. Migration
- v0.5.1-alpha: injected per-session hooks only, nothing of ours in settings.json. User hooks first released in v0.10.0-alpha: 13 command entries `rt-hook.exe hook --from-env` (SessionEnd foreground since v0.23.2-alpha; SubagentStop added later, NEWER_EVENTS:81).
- Update: refresh_one must read an install of command entries as Stale and rewrite it to http (except SessionStart) only when relay proven, version ok, not blocked; and rewrite BACK when any of those turns false. mark() must recognise our http handler (URL path + X-RT-Hook header) and, at any port, as Stale.
- Off stays off (opt-in preserved).
- Downgrade: an older daemon reads http handlers as the user's, shows partial, and can add command entries beside them. State it in release notes.
- Uninstall: add a daemon subcommand (e.g. `rustling-tulipd remove-hooks`) that removes user entries and stops the relay; call it in Section "Uninstall" before RT_STOP_DAEMON's files go. Update daemon-cli.md and detach.rs USAGE:15.
- Sessions already running keep their old --settings file (command shim keeps working; keep hook.rs).
- Before the release: inbox request to claude-config naming the new entries and the port.

### 8. Split
0. Spike (the MUST MEASURE list). docs/spikes/.
1. Relay process: crates/tracer/src/relay.rs (+ main.rs dispatch), stamps time, FIFO per session, proof + POST (share post/prove from hook.rs). Tests beside hook.rs FakeDaemon. Inert until referenced.
2. Daemon supervises it: start from cache copy, identity check, periodic ensure, replace on version change (ask to quit, then bind with retry), RUSTLING_TULIP_RELAY_PORT; dev-daemon/src/env.rs, rt.ps1 stop, docs/on-disk.md, CLAUDE.md env table. New module crates/daemon/src/hook_relay.rs.
3. Injected entries go http (smallest user value; app sessions only): agents/claude/src/hooks.rs, agents/api HookShim (+ relay: Option<port>), server/spawn/hook_settings.rs; fake CLI runHooks (claude/fake/index.mjs ~1211, command only today); e2e_live.
4. User entries go http + migration + SessionStart shim ensures relay + login start while user hooks are on: hooks.rs, agent_hooks.rs, hook.rs, autostart.rs; Settings state text in apps/native/src/settings_view.rs if a new state is shown.
5. Uninstall cleanup: cli subcommand, installer .nsi, macOS note.
6. Docs: hook-status.md "Why not type: http", agent-plugins.md "User hooks", architecture.md Task Index and Components, README glossary "Hook relay" (distinct from "Push relay").
Parts 3 and 4 can each drop one of the two processes per event; together they reach zero except SessionStart.

### Ranges to read (path:start-end)
- crates/agents/claude/src/hooks.rs:56-96, 151-258, 259-500, 593-793; tests 896-960, 1166-1460, 1471-2007
- crates/tracer/src/hook.rs:1-345, 465-663, 1370-1540; crates/tracer/src/main.rs (dispatch in fn main)
- crates/daemon/src/server/agent_hooks.rs:90-260, 361-460; tests 469-1073
- crates/daemon/src/server/hooks.rs:1-185; crates/daemon/src/hook_status.rs:403-500, 615-660
- crates/daemon/src/server/spawn/hook_settings.rs:149-300; binary_cache.rs:110-195, 323
- crates/daemon/src/server.rs:515-525, 750-830; tracer_client.rs:440-510
- crates/tracer-protocol/src/proof.rs; crates/daemon/src/idle_exit.rs:1-80

### Functions to change (signature; branch load, estimated by reading, not measured)
- hooks.rs: `pub(crate) fn hook_plan(shim: &HookShim<'_>) -> HookPlan` (~3); `fn build_hook_settings(events, tracer_exe: &Path, session_id: &str, config_dir: &Path) -> String` (~3, grows with http: split out an entry builder); `fn mark(handler: &Value, shim: &str) -> Mark` (~5, near 8 once http is added: split per type); `fn user_entry(event: &str, shim: &str) -> Value` (~2); `fn fit(groups: &[Value], event: &str, shim: &str, matcher: Option<&str>) -> Fit` (~7); `fn async_fits(event: &str, handler: &Value) -> bool`; install/remove/state at 647/672/759 (bodies not read).
- agent_hooks.rs: `fn set(plugin, settings: &Path, enabled: bool, site: &Site<'_>) -> Reply` (~6, near); `pub(super) fn refresh_one(plugin, settings, site)` (~7, at the limit); struct Site gains relay facts.
- server/hooks.rs: `pub(super) async fn hook_handler(State, PeerInfo, AxumPath<String>, HeaderMap, Body) -> Response` (~7) needs no change under (b).
- tracer hook.rs: `fn post(daemon, session_id, source, body, started_nanos, deadline) -> Outcome` (~8, at the limit: reuse as is).

### Tests that pin behaviour, and helpers
- claude hooks.rs: helpers shim:896, hook_document:906, groups:912, user_entry_for:1481, install:1493, remove:1497, state:1501; pins hook_settings_document_is_unchanged_by_the_table:1166, hook_settings_list_every_event_and_matcher:1262, ..run_the_cached_tracer_in_exec_form:1319, session_end_in_the_foreground:1354, install_into_a_missing_file_creates_every_entry:1524, state_reads_off_on_partial_and_stale:1749.
- agent_hooks.rs: hooks_plugin:469, no_shim:481, site:486; startup_refresh_repoints_a_stale_install:952, ..completes_an_older_releases_install:994.
- tracer hook.rs: FakeDaemon:1370, write_daemon_json:1517, scratch_dir:1528, posts_after_a_real_proof_exchange:870, sends_nothing_to_a_listener_without_the_proof:912, from_env_with_hooks_injected_skips:1171.
- daemon server/hooks.rs: hook_route_drops_an_event_without_a_usable_time:449, hook_route_drops_an_equal_time_event:433, user_hook_request:1156, send_injected:1821.
- tools/test-map.json rows at ~104 and ~139; the new relay module needs a row.

### DEPENDS ON
None of the other listed open items.

### BRANCH
No. Parts 1-2 are inert until an entry names the relay, and 3-5 each leave a working state on main. Land 4 and 5 before the release (5 is what makes 4 safe to ship).

### OPEN DECISIONS (recommendation; support)
1. Host: (b) relay as `rt-tracer relay` from the cache copy. Idle exit (idle_exit.rs) and hook-status.md reason 1.
2. Port and scope: fixed 8793, default non-elevated profile only, env override for tests. agent_hooks.rs already treats overridden and elevated specially.
3. Accept the loss of the /proof guarantee for http events (squatter while the relay is down)? Owner's call; recommend accept only with the relay kept up as in 4, and say so in release notes. proof.rs exists for exactly this.
4. Keep it up: daemon ensures it, SessionStart command shim ensures it, plus login start while user hooks are on. No scheduled task. Reference uses a task; RT already uses HKCU Run (autostart.rs).
5. Daemon down: relay answers 200 and drops (parity with today, hook-status.md "Events fired while no daemon runs are lost"). No spool.
6. Update of the relay: quit-then-bind with retry; accept a sub-second gap. Socket hand-off needs unsafe Winsock for little gain.
7. MessageDisplay over http: yes if the spike shows a few ms; else keep command (chat live text, architecture.md "Chat mirror").
8. Secret header: none in v1 (see Security).
9. Version floor 2.1.295; unknown = command. User layer: probe the configured claude; a user's other older install is not covered.
10. allowedHttpHookUrls / httpHookAllowedEnvVars / disable switches: read user and managed layers; if they exclude us, keep command entries. A project-level list cannot be seen at user-install time; document it.

### DOC DRIFT
- docs/plans/hook-status.md "Transport" and HS.5 say every injected hook is async: true; hooks.rs:223-233 leaves SessionEnd foreground. Doc wrong (agent-plugins.md "User hooks" is right); fix in hook-status.md.
- docs/plans/hook-status.md HS.10 and "Headless, Codex, Cursor" describe agents/codex.rs; no such file under crates/daemon/src or crates/agents. Doc wrong; fix in hook-status.md.

### TASK INDEX GAP
Row: "Change how hook entries reach the daemon, or add a resident helper process (and its update, stop and uninstall)": hook-status.md "Transport" -> agents/claude/src/hooks.rs -> server/agent_hooks.rs -> tracer/src/hook.rs -> server/hooks.rs -> binary_cache.rs -> idle_exit.rs -> autostart.rs -> cli_apply_update.rs -> rt.ps1 (Invoke-Stop) -> tools/installer.

### MISSING ENTRY POINT
None (ARCHITECTURE Task Index, README and glossary "Hook shim" / "User hooks" exist).

## RT-2540 spike: how Claude Code treats http hooks

Status: resolved. All eight questions are answered; what was not measured is listed at the end.

CLI: 2.1.358 (installed), plus 2.1.62 and 2.1.294 from npm in the scratch folder, on Windows 11. Real Haiku prompts used: 5 of 20.

### The three results that change the design

1. **A refused connection is loud.** With the listener down, most events print a "hook failed / connect ECONNREFUSED" line on screen and in the transcript, in every session. `onFailure: "continue"` does not silence it, and neither does `async: true` on an http entry. Option (a), a port in the daemon that idle-exits, is not tolerable, and an uninstall that leaves http entries behind breaks the look of every later session.
2. **The same URL in two settings layers is posted once**, and the `--settings` copy wins. The map's "use distinct URLs anyway" is backwards: one shared URL gives one post per event with no marker check.
3. **Arrival order is not event order for MessageDisplay and Stop.** They go out at the same moment on separate connections. A short reply's only message batch arrived after its Stop in 27 of 40 turns over http, against 4 of 40 with an async command entry. Stamped on arrival, such a batch reopens the closed turn in `live_lines.rs`.

### Method

- One Python process held the hook recorder (loopback, empty 200, optional delay or no answer), a scripted Messages API on the same port, and a ConPTY driver (pywinpty, screen emulated with pyte), so every time below is on one clock.
- **Scripted** sessions: the real CLI, with `CLAUDE_CONFIG_DIR` in the scratch folder and `ANTHROPIC_BASE_URL` at the scripted API. No login, no user hooks, no model prompts. They gave the repeat counts.
- **Real** sessions: Haiku with the normal login and `--setting-sources project,local`, which leaves the user-level hooks out. A last one ran with the user hooks on: ours still posted once per event.
- Every http entry had `timeout: 2` and `onFailure: "continue"`. The PC was in use: 67% CPU before the first timing run, 59% after it; load during the later display run was not read.

### 1. Server down, and server that never answers

| Event | Refused: on screen | Refused: transcript | No answer: on screen | No answer: holds |
|---|---|---|---|---|
| UserPromptSubmit | "UserPromptSubmit hook failed / connect ECONNREFUSED" | hook_non_blocking_error | "timed out after 2s. Its output was discarded..." | the model request, 2.0 s |
| PreToolUse | "PreToolUse:<tool> hook failed" under the tool | hook_non_blocking_error | nothing | the tool, 2.0 s |
| PostToolUse | "PostToolUse:<tool> hook failed" | hook_non_blocking_error | nothing | the next step, 2.0 s |
| PostToolUseFailure | "PostToolUseFailure:<tool> hook failed" | hook_non_blocking_error | nothing | the next step, 2.0 s |
| PostToolBatch | "PostToolBatch hook failed" | hook_non_blocking_error | nothing | the next step, 2.0 s |
| Stop | "Ran 1 stop hook / Stop hook failed", plus "stop hook problem" in the footer | hook_non_blocking_error and stop_hook_summary | nothing | the turn's end |
| SessionEnd | "SessionEnd hook [url] failed: connect ECONNREFUSED", printed in the shell after exit | nothing | "SessionEnd hook [url] failed: Hook cancelled" | the exit: 2.06 to 2.11 s against 0.55 s |
| PermissionRequest | nothing | nothing | nothing | nothing: the prompt still appears |
| Notification, MessageDisplay, StopFailure, SubagentStop | nothing | nothing | nothing | MessageDisplay: the text (question 2) |

- The silent events did fire: the debug log has their refused posts. SubagentStart also printed nothing, but its refused post was not found in the debug log.
- A refusal costs about 1 ms in the debug log (first one 11 ms).
- No answer: one Read took 6.05 s from the model's request to the next one (PreToolUse, PostToolUse and PostToolBatch, about 2.0 s each) against 0.02 to 0.05 s without hooks. Eight parallel Reads took 6.19 s, so parallel calls share the wait.
- The error text does not reach the model: 0 occurrences of ECONNREFUSED in the requests to the API across a 40-tool turn.
- Real Haiku showed the same lines, for the refused and the unanswered server.
- `async: true` on an http entry had no effect: the same lines appeared.

**For the design.** Decision 1: (b), the relay, is needed; (a) is ruled out unless the daemon never exits. Decision 4: keeping the relay up is now also about noise, so the login start matters. Decision 5: answer 200 and drop when the daemon is down is right.

The relay must answer before it forwards, since a slow answer holds the user's tools. Decision 6: during a quit-then-bind gap every event prints a line, so "accept a sub-second gap" means accepting visible errors in busy sessions. Handing over the listening socket avoids it.

Uninstall (part 5) must land with part 4.

### 2. What MessageDisplay and PostToolUse over http cost

In 2.1.358 the terminal shows a reply's text when the message is complete, not batch by batch. This held with no hook at all, in the scripted runs and with real Haiku (21 batches posted over 1.93 s, text on screen at the end). The wait is therefore per message, so the figure is text sent to text on screen, one message per tool step.

| MessageDisplay entry | n | median ms | p95 ms | worst ms |
|---|---|---|---|---|
| none | 110 | 28.7 | 39.9 | 52.9 |
| http | 110 (224 posts) | 29.7 | 39.2 | 48.2 |
| command, async (the hook shim) | 110 | 37.6 | 57.3 | 113.4 |
| command, foreground (the hook shim) | 110 | 51.3 | 75.6 | 127.2 |
| http, server waits 300 ms | 110 (224 posts) | 326.3 | 338.5 | 356.5 |

| PostToolUse entry | n | median ms | p95 ms | worst ms |
|---|---|---|---|---|
| none | 218 | 75.5 | 91.4 | 104.1 |
| http | 218 | 76.0 | 88.8 | 94.5 |
| command, async | 218 | 80.5 | 111.0 | 154.5 |
| command, foreground | 218 | 100.8 | 117.4 | 451.2 |
| http, server waits 50 ms | 218 | 139.7 | 161.3 | 201.3 |

- PostToolUse figures are the time from the end of one model answer to the next model request, one Read in between.
- Http adds about 1 ms (MessageDisplay) and 0.5 ms (PostToolUse) at the median, and its worst case is within the no-hook spread. It costs less than today's async command entry (9 ms and 5 ms).
- The delayed rows prove Claude Code waits for the answer.
- Two earlier display runs were thrown away: the first streamed one long message, and the second looked for text in the raw terminal bytes, which misses redrawn cells.

**For the design.** Decision 7: yes, MessageDisplay goes over http.

### 3. The same URL in two settings files

| Setup | Posts per event |
|---|---|
| Identical entry in --settings and project settings | 1 |
| Same URL, different timeout, onFailure or header value | 1 |
| Same URL three times in one file | 1 |
| Same URL under two matchers that both match | 1 |
| URL differs by a query string | 2 |

With a different header per layer, the `--settings` value was sent on all 5 events, against both the user file and the project file.

**For the design.** Give the user entry and the injected entry the same URL. The post then carries the injected entry's headers inside the app, and the user entry's outside it, so one header can tell the layers apart. The `RUSTLING_TULIP_HOOKS_INJECTED` check is not needed for http entries.

### 4. Headers from the environment

| Header value | Sent |
|---|---|
| Variable in the process environment | its value |
| Variable in the --settings env block | its value |
| In both | the env block's value |
| Unset but listed | empty string; the header itself is still sent |
| Set but not in allowedEnvVars | empty string |
| No allowedEnvVars at all | empty string for every variable |

`$NAME` and `${NAME}` both work. Names ending in _TOKEN and _API_KEY were resolved. `RUSTLING_TULIP_SESSION_ID` from the process environment arrived, on SessionEnd too.

**For the design.** The user entry can carry the session id in a header. The relay must read an empty id header as "outside the app". Decision 8 stays open: a secret from the env block would work.

### 5. Order, and subagents

- Eight parallel Reads, 10 turns, 80 tools: PreToolUse always came before its own PostToolUse, every PostToolUse before the batch event, and UserPromptSubmit first. PostToolUse events came in a different order from the PreToolUse ones in 10 of 10 turns, so match them by `tool_use_id`.
- Batches of one message arrive swapped: index 1 before index 0 in 48 of 110 one-line messages. `index` repairs it.
- The last batch and Stop race: after Stop in 13 of 25 four-line replies.
- A one-batch reply streamed word by word arrived after Stop in 27 of 40 turns over http (median gap 0.1 ms, worst 3.7 ms), and in 4 of 40 with an async command entry that posts with curl. With real Haiku it was 2 of 3.
- No status event overtook another in any run. Claude Code waits for each http answer before it goes on, which async commands do not give.
- Connections are kept alive and reused: 8 connections for 324 posts. One session uses several at once.
- Events of a subagent carry `agent_id` and `agent_type`: SubagentStart, PreToolUse, PostToolUse, PostToolBatch and SubagentStop did. The main agent's events carry neither.
- With background subagents, the main agent's Stop fires while they still run, and each one's return fires a new UserPromptSubmit.

**For the design.** "Stamp on arrival, FIFO per session" is safe for the status events but not for MessageDisplay against Stop. `LiveLines::publish` reopens a closed turn when a message new to it is timed after the Stop, so a late one-batch reply would leave its turn open.

That consequence is read from the code, not run. Both bodies carry `prompt_id` and Stop carries `last_assistant_message`, so the daemon can recognise the late batch. FIFO must also hold across a session's connections, not per connection.

### 6. Proxy variables

Hooks to 127.0.0.1 arrived in all three setups: HTTP_PROXY and HTTPS_PROXY dead; the lower-case pair and ALL_PROXY dead; and dead with a NO_PROXY that does not name loopback. In the same sessions 0 model requests reached the scripted API, also on 127.0.0.1, so the variables were in force.

**For the design.** Nothing to do for proxies.

### 7. Older CLIs

| Version | http entry | onFailure | Dialog at start | Other entries |
|---|---|---|---|---|
| 2.1.62 | skipped; debug log only: "HTTP hooks are not yet supported" | no effect | none | run |
| 2.1.294 | posted | ignored without a word | none | run |

**For the design.** Decision 9: the floor can drop from 2.1.295 to the first version with http hooks, 2.1.63 by the changelog (2.1.63 was not run). Below the floor an http entry loses its events silently, so an old or unknown version must get command entries. By the docs, leaving `onFailure` out also lets the action go ahead, so the key can be dropped; a refused http entry without it was not run.

### 8. Refused events and bad entries

- **SessionStart as http**: that entry alone is skipped, with one debug line ("HTTP hooks are not supported for SessionStart"). No dialog, and the file's other hooks run. By the docs, Setup is command-only and SessionStart takes command and mcp_tool.
- **Unknown event name, unknown handler type, or a bad onFailure value**: only that entry is ignored, but a blocking "Settings Warning" dialog opens at start and eats the first keys typed.
- **An unknown extra key on an http entry**: accepted silently.

**For the design.** SessionStart keeps its command entry; a mistake there would be silent. An event name the CLI does not know costs a dialog, so the MessageDisplay version gate stays.

### Not measured

- Elicitation over http (needs an MCP server), and http hooks with the Bash sandbox on.
- The first version with `allowedEnvVars`, and which credential names are never resolved.
- Whether today's shim, which stamps its own process start, loses the Stop race as often as the curl stand-in.
- Windows reserved port ranges.

Hook docs compared against: https://code.claude.com/docs/en/hooks. They match what was measured, except that they say the terminal shows a reply batch by batch.
