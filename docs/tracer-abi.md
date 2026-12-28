# `rt-tracer` ABI — stability contract

`rt-tracer.exe` is a per-session supervisor binary that owns the PTY master handle and the session's child process (the user's shell, with `claude` typed into it, or `claude` itself when the shell cannot host it). The daemon talks to it over a named pipe using the protocol defined in `crates/tracer-protocol`.

This file documents what changes count as a "bump" and the rollout
expectations for each. **Treat this as a public stability contract** — every
live session is bound to a specific tracer binary version, so the cost of
breaking changes is high.

## Status

Every interactive and plain-shell PTY child is spawned under `rt-tracer` (`crates/daemon/src/tracer_client.rs`); it is the only PTY spawn path. Headless sessions do not use it.

## Message set

### Daemon → tracer (`TracerRequest`)

| variant | purpose |
|---|---|
| `Input { data_b64 }` | bytes to feed into the child's PTY stdin |
| `Resize { cols, rows }` | resize the PTY (xterm `WindowSize`) |
| `Status` | one-shot health probe; reply via `TracerResponse::Status` |
| `Stop` | shut down: kill child, drain ring, exit |

### Tracer → daemon (`TracerResponse`)

| variant | purpose |
|---|---|
| `Output { data_b64 }` | PTY output chunk; replayed on (re)connect |
| `Status { child_pid, child_alive, ring_bytes }` | reply to `Status` |
| `Exited { code }` | child process exited |
| `Error { message }` | async error not tied to a specific request |

On Windows the tracer answers ConPTY's startup cursor query (`ESC[6n`) itself and removes it from the output, so it reaches neither the ring nor an `Output` frame. No frame changes for this.

### Handshake

The daemon sends `TracerHello { version, supported }` as the first message after
the pipe is connected. The tracer replies `TracerWelcome { version, supported }`
echoing the negotiated version. Negotiation is `max(common)` of advertised
sets. An empty intersection closes the pipe.

### Daemon proof

`tracer-protocol` also holds the proof the hook shim (`rt-tracer.exe hook`) asks of a loopback listener before it sends it a hook body or the bearer token. The shim sends `GET /proof` with `X-RT-Challenge: <64 lowercase hex>` (32 random bytes); the daemon answers `204` with `x-rt-proof: <64 lowercase hex>` and no body, and only then does the shim send its `POST /hook/<id>` on the same connection.

The hook relay (`rt-tracer relay`) asks the same proof before it posts, through the same delivery code (`hook::deliver`).

The daemon derives `proof_key = HMAC-SHA256(key = auth_token, msg = DAEMON_PROOF_CONTEXT)` once per run, with `DAEMON_PROOF_CONTEXT = b"rustling-tulip/daemon-proof/v1"`, and the proof is `HMAC-SHA256(proof_key, challenge)`. Both sides call the same functions: `daemon_proof_key`, `daemon_proof`, `verify_daemon_proof` (constant time), `to_lower_hex`, `parse_lower_hex32`, and `parse_daemon_proof_head`, the shim's check of the answer's head (a `204`, exactly one `x-rt-proof`, no body announced).

`daemon-client` asks the same proof before it reuses a daemon, accepts one in its spawn wait, sends it `/shutdown` or stops its pid (`crates/daemon-client/src/proof.rs`); it proves on a second connection after opening the one that carries the token. The native client's loopback connect and `rustling-tulipd pair` open their stream through its `connect_proven`, so `Hello` and the token travel only on a stream opened before the proof.

These are new functions only: no message or type changes, so they are additive and not a `TRACER_VERSION` bump. A change to the context string or the derivation is breaking, since a shim and a daemon from different builds would then never agree; the `v1` in the context names the version.

## What counts as a bump

**NOT a bump** (additive, ride on `#[serde(default)]` + `Unknown` wrapper):

- A new `TracerRequest` variant (older tracers see `InboundTracerRequest::Unknown` and log + drop)
- A new `TracerResponse` variant (older daemons see `InboundTracerResponse::Unknown`)
- A new `#[serde(default)]` field on an existing message
- New enum variants on nested types
- A new optional tracer CLI argument, placed before the program (the daemon passes it only when it has something to say)
- A new tracer log line, which `crates/daemon/src/tracer_log.rs` reads; older readers ignore lines they do not know (the `rt-tracer agent note` line is one)

The tracer's CLI arguments and its log lines are part of the contract beside the messages, and are additive-only.

**IS a bump** (requires `TRACER_VERSION += 1` and adding the previous
version to `SUPPORTED_TRACER_VERSIONS` for one release cycle):

- Renaming a field (existing peers can't find it under the new name)
- Removing a variant (existing peers may emit it)
- Changing semantics of an existing field (e.g. switching `code` from "exit
  status" to "signal number")
- Anything that requires both sides to upgrade in lockstep

## Rollout

Each release ships a single `rt-tracer.exe` bundled alongside `rustling-tulipd`.
The daemon spawns tracers from `<exe_dir>/rt-tracer.exe` (resolved via
`std::env::current_exe`). Live tracers from the previous release stay tied
to their old binary — they don't get hot-upgraded.

When the user installs a new daemon, the new daemon scans the sidecar
registry for live tracer pids and reconnects to the same local socket.
Tracers that don't respond within a short timeout are considered crashed and
their sessions are flipped to abandoned (Phase B.2 path).

## Cross-platform transport

The transport is the `interprocess` crate's local sockets, one code path on
every platform:

- **Windows:** a namespaced name (`rt-tracer-<id>`) that maps to
  `\\.\pipe\rt-tracer-<id>` — byte-identical to the legacy named pipe.
- **macOS/Linux:** a Unix domain socket file under the per-user temp dir, with
  a length-bounded name to stay within the `sun_path` limit.

On Windows the tracer binds its pipe with an explicit security descriptor (`crates/tracer/src/pipe_security.rs`), never the default one: an ordinary tracer's is SYSTEM and the tracer's own user, an elevated tracer's is SYSTEM and Administrators with a High no-read-up, no-write-up label, so nothing below High opens it, and neither carries an Everyone or ANONYMOUS entry. A tracer that cannot read its token or parse the descriptor logs `supervisor: could not build the pipe's security descriptor; ending accept loop` (fields `err`, `pipe`) and never binds, as on a bind failure. The daemon, on spawn and on reattach, also refuses a pipe whose server pid is not the session's tracer pid (`crates/daemon/src/tracer_client.rs`). Both are additive: no message or frame change, and not a `TRACER_VERSION` bump.

A tracer whose pipe is never bound (an invalid name, a descriptor failure or a bind failure, a name already taken included) stops its child through the `Stop` path and exits non-zero with `tracer pipe <name> was never served`, logging `supervisor: the pipe was never served; stopping the child and exiting`. When a spawn fails after the tracer started (connect, server-pid check or handshake), the daemon terminates that tracer through the process handle it was spawned with, never by a pid it reads elsewhere, logging `tracer_client: spawn failed after the tracer started; stopping it`; a reattach failure never stops a tracer. An exit status is not part of the ABI.

`tracer_protocol::socket_name(session_id)` centralizes the format; each side
converts it to an `interprocess` `Name` (`GenericNamespaced` on Windows,
`GenericFilePath` on Unix). The protocol frames themselves are platform-agnostic
JSON — only the transport differs.

## Spike (C.1) — required before C.3

Before the daemon's spawn path is rewritten, five empirical questions need
answers (per `docs/plans/upgrade-survivable-sessions.md`):

1. Does the ConPTY input pipe close cleanly when `claude` is mid-prompt, or
   does the child see garbage? Determines whether the tracer needs to buffer
   pending input across daemon reconnects.
2. Is `portable-pty`'s ConPTY backend usable from a windowless rust binary?
   The tracer is invoked as a background process without an attached console.
3. Does `interprocess::os::windows::named_pipe` support the reconnect
   scenario (server closes, new server claims the same name)?
4. Empirical ring buffer size: how much output does claude emit per minute
   under heavy MCP-tool-call load? Pick 2 MB vs 4 MB after measurement.
5. Two-daemon race: when the user double-clicks the app icon and two daemons
   try to connect to the same tracer pipe, what's the expected outcome?
   Probably first-come-first-served with a clear rejection for the second.

Each of these questions is small enough to answer with a single-day
prototype. The aggregate gates whether the tracer architecture as described
is viable. If any answer comes back "this doesn't work on Windows ConPTY",
the design pivots.
