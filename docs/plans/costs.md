# Costs: the subscription share and the Costs tab

The design for RT-479: ops-tower's subscription-share model, with API list prices as a muted second figure, a total in the Dashboard header and a Costs tab. Mock: [canvases/ops-tower-absorb/ot-costs/index.html](./canvases/ops-tower-absorb/ot-costs/index.html), lane A (owner choice). ops-tower's ledgers are not imported: the figures start when this ships.

## The model

- **Share of a rise.** Each trusted 7-day usage reading of a saved account is compared with that account's previous one. In the same window (reset times within a minute of each other) the rise is the difference in percentage points; across a reset the whole new percentage counts; the first reading is a baseline. A rise is priced as `rise / 100 × monthly price × 7 / days in the month` (ops-tower `src/accounts/history.rs` `claude_share_usd`) and added to the current UTC hour of the share ledger.
- **Monthly price.** Taken from the account's saved credential, reading only its plan fields, never a token: a `claudeAiOauth.rateLimitTier` naming Max 20x (`default_claude_max_20x`) is $200 and Max 5x (`default_claude_max_5x`) $100; otherwise `subscriptionType` `pro` is $20 (a Pro credential's tier is `default_claude_ai`); anything else is $200 (ops-tower's constant). A plan changed after the login was saved keeps its saved fields until the account is logged in again. The Costs tab names the price used per account.
- **Weights.** A scan of the agent's transcripts weighs each assistant message by its API list price (the plugin's price table, a streamed message counted once at its largest usage) and adds it to its UTC hour, keyed by working folder and conversation.
- **Split.** Each hour's share is divided across that hour's (repo, conversation) keys by weight. An hour with share and no weights goes to `Not matched to a repository`.
- **API figure.** The sum of the weights is the API-equivalent figure, shown muted beside the share.

## Where each piece lives

- The share maths, the price tiers, the transcript scan and the price table are agent-specific, so they live in the Claude plugin (`crates/agents/claude`) behind the agent seam; the daemon runs them as services and never names the agent (`tools/check-agent-names.ps1`).
- **Poller.** While any account is saved, the accounts driver keeps polling with no client connected, every 5 minutes (a client connected keeps today's cadence). Usage reads spend nothing on the subscription, and a parked poller would lose rises.
- **Scan.** A method of the plugin's accounts service, so it runs wherever that service runs (never in an elevated daemon); the daemon calls it every 5 minutes on a blocking thread. `scan_usage` and `usage_weights` on `AccountsService` (`agent_api::accounts`) have default bodies, so a plugin without the scan reports none. It walks the agent home's `projects/**/*.jsonl` and reads each transcript from its saved offset to its last complete line, weighing each assistant message by API list price (a message id counts once, at its largest usage, remembered across scans), subagent transcripts counted under their parent conversation. A scan holds `usage-weights.lock` throughout; one that finds it held, or that sees shutdown begin, writes nothing. The daemon's scan loop (`crates/daemon/src/accounts/usage_scan.rs`, `USAGE_SCAN_EVERY`) runs it at start and every 5 minutes, with or without clients, and logs a failure at warn once per run of failures. The first scan, with no saved state, counts from the start of its current UTC hour; earlier lines are skipped.
- **Costs report.** `crates/daemon/src/costs/`: `mod.rs` assembles it from the hub off the runtime, reading the share ledger through `AccountsService::share_ledger` (`agent_api::accounts`: `ShareLedger`, `AccountPrice`, the ledger's hours read-only and each saved OAuth account priced from its saved credential); `report.rs` is the pure builder; `repo_of.rs` maps a working folder to a repo. `server/costs.rs` calls it for `GetCosts`.
- **Repo of a transcript line.** The scan keeps each line's `cwd`; the costs report (C.3) maps it to a repo: its `cwd`: the registered repo whose folder or one of whose worktrees holds it, else the main checkout folder name of the git repo holding it, else `Not matched to a repository`.
- **Session of a conversation.** The session whose record names that conversation id; a conversation no session names shows as `Other sessions` in the By session table.

## On disk

New files, each written atomically, a corrupt file renamed aside to `.broken-<secs>.json` and never overwritten (see `docs/on-disk.md` once built):

- `share-ledger.json`, in the account store root beside the saved accounts it prices (`RUSTLING_TULIP_ACCOUNTS_DIR`; an elevated daemon never opens it): `schemaVersion`, per account the last reading (pct, resets_at), and `hours`: UTC hour → dollars. Kept for 400 days.
- `usage-weights.json` and `usage-weights-state.json`, in the account store root beside `share-ledger.json`: `usage-weights.json` holds `schemaVersion`, `generation` and `hours` (UTC hour → `[{cwd, conversation, usd}]`), kept for 400 days; the state holds `schemaVersion`, `generation`, `since`, `offsets` (path relative to the projects folder → bytes) and `recent` (path → `[id, usd]` pairs). The weights are written first, then the state, each atomically with the same generation; a torn or corrupt pair is renamed aside and the scan restarts. A transcript's state is dropped only when its file is gone.

Both are new formats, so no migration applies.

## Days

Hours are stored in UTC. The tiles, the bars and the By day table bucket them into local days, matching the Dashboard header's `Today` and the day ledger. An hour counts in the local day its start falls in.

**Subscriptions per day** is the sum of the saved accounts' monthly prices divided by the days in the current UTC month; a tile's `% of subscriptions` divides its share by that figure times its days (the All tile shows none), and the bars draw it as the dashed line. History is priced at each account's current price.

**Partly counted** holds when a range starts before counting did: the later of the share ledger's first hour and the weights' first hour. Share in an hour with no weights goes to `Not matched to a repository` and, in By session, to `Other sessions`.

## Wire

`GetCosts {}` and `Costs { … }`, additive, behind a `costs` feature in `Welcome.features`: tiles (Today, 7 d, 30 d, All, each share and API), 30 daily bars, By repository, By day, By session for each of Today, 7 d and 30 d, the price used per account, and `partly_counted` (an account without readings for part of the range, or the scan behind). The Costs tab is a `TabContent::Costs` variant, opened by `OpenCostsTab` and answered by `CostsTabOpened`; an older client reads it as `Unknown`.

## Client

- The header's `Today` shows the share, with `API-equiv` muted beside it, once the host lists `costs` and a report has arrived; a click opens the Costs tab. A host without the feature keeps today's `API-equiv` figure. Landed with C.5; see `docs/native-client.md` "Costs".
- The Costs tab (C.5) draws the mock's lane A for This PC: the four tiles, the 30-day bars with the dashed subscriptions line, the three tables, the Partly counted banner. The This PC / All hosts switch (C.7, see "All hosts") sums each connected host's report, skipping what an earlier host counted (a host without `costs` is named as not counted); see `docs/native-client.md` "Costs".

## All hosts

C.7's host side, delivered: two hosts can bill the same login (one account signed in on both), so summing every host's report would count its share twice. Each host's share ledger therefore also keeps the dollars per (identity, UTC hour), the identity being the plugin's stable id for the login (the Claude store record's uuid). A report lists the identities it `counted` as `CostsCounted { identity, subscription, spans }`, a span being an inclusive `{first, last}` pair of UTC hour starts; `subscription` is true only for identities of accounts the host still saves and did not skip, and each identity's spans are runs of its counted hours, broken around a skipped span (an identity no longer saved is listed with `subscription: false`). The client asks the hosts in turn and passes each later host a `skip` of the same shape from what the earlier ones counted; the host leaves an identity's share out of every hour inside any of its spans, whether or not it had share in that exact hour, and drops its accounts' subscription only when the entry has `subscription: true` (repeated entries OR the flag and concatenate the spans; an empty identity is dropped). Spans, not whole identities, because hosts overlap only for the stretch both polled: a login that host B polled alone yesterday still counts there. Spans, not exact hours, because each host prices a login's usage into the hour of its own poll, so a host that slept puts a night's rise into its wake hour: exact-hour matching double-counts it, while the cumulative 7-day rise makes a span's owner count the stretch once. What remains: up to one poll interval at a span's edges, and a remove-then-re-add gap inside a span. On the host, because only it knows which of its hours and dollars belong to an identity, and the ledger stays the one place the figure is made. Rejected: client-side dedupe of finished reports, since a report holds sums by repository and day with no identity to subtract. The client part (the This PC / All hosts switch, RT-2342) landed: `apps/native/src/costs_round.rs` runs the round and the merge.

## DeepSeek

DeepSeek dispatch spend comes from the dispatch log's `runs.jsonl` (ops-tower `src/costs/run_log.rs`), read by the plugin from beside the live-run folder the daemon watches (so an isolated daemon reads only its own), one line per finished run keyed by its run folder (parallel runs can share a stamp), keyed by repo and local day, and shown as its own column.

The plugin (`AccountsService::dispatch_spend`, `crates/agents/claude/src/accounts/dispatch_spend.rs`) reads the `runs.jsonl` beside the live-run folder the daemon follows, so an isolated daemon reads only its own. It keeps runs of its provider's backends with a cost above 0, takes the first 15 characters of the stamp as the local start time, keys a run by its run folder (else stamp and session id, else stamp), counts a run without a repo as Not matched to a repository, and labels the spend with the provider's name; with no folder there is no label and no runs. The report carries `dispatch_usd` on tiles, bars, By repository rows and By day rows, and a `dispatch_label`. When a label and spend exist the Costs tab shows tiles as share plus dispatch ("share $x · {label} $y", then "API $z"), stacks the provider on the share in the chart, adds "{label} 30 d" to By repository and a provider column to By day; percentages of the subscriptions stay share-only, and so does the Dashboard header. A failed read warns "costs: the dispatched runs' spend could not be read" and leaves the spend out.

## Parts

- [x] C.1 Share ledger and background poller
- [x] C.2 Transcript weight scan
- [x] C.3 Costs report builder
- [x] C.4 Wire message and daemon handler
- [x] C.5 Header total and Costs tab
- [x] C.6 DeepSeek spend from runs.jsonl
- [x] C.7 All hosts switch
- Follow-up, blocked by RT-56: the Daily briefing row, priced as ops-tower's `src/briefing/price.rs` does.
