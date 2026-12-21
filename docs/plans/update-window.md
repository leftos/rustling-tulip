# The update window: stray daemons and the handshake wait (RT-2286, RT-2292, RT-2288)

apply-update stops the installed daemon, swaps the install folder from `.staging`, starts a daemon and waits for its handshake, all under the update mutex. This file holds the design those three items are briefed from; the invariant pass behind it is on RT-2286.

## Facts the design rests on

- Every daemon start runs from the binary cache, so apply-update's process looks (which see only the install folder) never see a stray daemon; only the handshake wait at the end of `restart` can.
- The outcome is recorded (`last-result.json`, and `host-update-result.json` under `--restart-daemon`) before `restart` runs, and the exit code describes the files, not the daemon: a non-zero exit makes the installer skip `DisplayVersion`.

## Decisions (orchestrator, open to the owner)

- **One bundle, wait first.** The handshake wait (`daemon_client::wait_for_daemon_handshake`) accepts any daemon that proves its token, whatever its protocol versions, and returns a result naming what happened (the handshake, no answer within the bound, or a refusal such as an unreadable elevated `daemon.json`) instead of a `bool`.
- **restart knows what to expect.** `run_in` passes `restart` whether the files were applied: expect build `VERSION` when applied, accept any build otherwise (on the failure paths the installed build is the old one by construction, and is never retired).
- **A stray is retired by its own handshake.** When applied and the answering daemon's `build_version` differs from `VERSION`, apply-update prints a line naming both builds, retires that daemon through a new `DaemonStop::retire(&DaemonHandshake)` backed by `daemon_client`'s pinned retire (it proves that token and that pid, so a different daemon is never touched), starts its own daemon once more and waits once more, all before the mutex is released.
- **A stray that remains** keeps exit 0 and `last-result.json` as recorded (ok); only the host result is rewritten ok=false with a message naming the build still running ("updated to V, but a daemon of build Y still runs"), or that it could not be stopped. No further retries.
- **The give-up line is true when printed.** `the installed daemon did not answer within 30 s; starting the app anyway` prints only after a real timeout and only when a relaunch follows, using the exact relaunch decision computed after the wait; otherwise `the installed daemon did not answer within 30 s`. A refusal prints `could not read the installed daemon's handshake: {reason}`.
- **A client never starts a daemon during an update.** `ensure_running`'s slow path, after the reuse re-check and before the template copy and any retire, refuses to start when a process other than itself runs from `{template dir}\.staging` (the check the bridge uses, moved into `daemon-client` and shared by the bridge, the remote-update refusal and the client). A running daemon is still reused. The client retries on its normal backoff. Windows only; `--detach` gets no check, since apply-update's own start is `--detach` from `.staging`.
- **A stray is also looked for when no daemon is started.** A successful update whose stop found no daemon and that starts none (no `--restart-daemon`) looks for a daemon for up to 3 s; one of another build that answers is retired, and the installed daemon started and waited for, as above.

## Case table for restart's handshake

| Case | apply-update does | last-result.json | host-update-result.json | Exit |
|---|---|---|---|---|
| Applied, build V answers | relaunch by the rule | ok | ok | 0 |
| Applied, another build answers, second answer is V | names it, retires it, starts once more | ok | ok | 0 |
| Applied, stray remains after the second wait, or cannot be retired | line, relaunch by the rule | ok | rewritten ok=false naming the build | 0 |
| Applied, no answer in 30 s | give-up line by the relaunch rule | ok | ok | 0 |
| Failure path (stop failed, after the stop, rolled back), any proven daemon answers | accepted, no build check, no retire | the failure | the failure | 2, 3 or 5 |
| Refusal (elevated `daemon.json`) | the refusal line | unchanged | unchanged | unchanged |
