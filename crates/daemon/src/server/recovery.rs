//! Session history and recovery: reattaching orphans at startup, resuming abandoned sessions, recovering ended ones from history, and recovery claims.
use super::connection::ConnCtx;
use super::git::active_sessions_using_worktree;
use super::sessions::rerun_request;
use super::settings::{env_names, register_repo};
use super::spawn::{
    SpawnExtras, check_spawn_request, expected_output_subscribers, spawn_session_with_extras,
};
use super::tabs::rebind_session_panes;
use super::{Hub, StateEvent};
use crate::conversations::discovery::{self, Baseline, Waiter};
use crate::hook_status::PluginLookup;
use crate::orphan::OrphanMeta;
use crate::paths::Dirs;
use crate::screen::rules::rules_for;
use crate::session::{SessionRecord, SessionRegistry, UpdateOrigin, attach_lifecycle};
use crate::{conversations, history, osc_title, pty_state, screen, tracer_client};
use agent_api::{ConversationPlan, ResolvedRows};
use anyhow::anyhow;
use protocol::{
    AgentId, ClientMessage, DaemonMessage, SessionEnd, SessionMember, SessionMode, SessionStatus,
    SpawnRequest, SpawnTarget,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tracing::{info, warn};

/// Handle the history and recovery messages `dispatch` routes here.
pub(super) async fn handle(hub: &Hub, msg: ClientMessage, ctx: &ConnCtx<'_>) -> anyhow::Result<()> {
    let ConnCtx { out_tx, .. } = *ctx;
    match msg {
        ClientMessage::ResumeAbandoned { session_id } => {
            resume_abandoned(hub, &session_id).await?;
        }
        ClientMessage::DiscardAbandoned { session_id } => {
            dismiss_abandoned(hub, &session_id)?;
        }
        ClientMessage::ResumeAllAbandoned => {
            resume_all_abandoned(hub, out_tx).await;
        }
        ClientMessage::ListEnvNames { request_id } => {
            let names = env_names().await;
            let _ = out_tx.send(DaemonMessage::EnvNames { names, request_id });
        }
        ClientMessage::ListSessionHistory { request_id } => {
            let items = session_history_items(hub).await;
            let _ = out_tx.send(DaemonMessage::SessionHistory { request_id, items });
        }
        ClientMessage::RecoverSessions { request_id, items } => {
            let results = recover_sessions(hub, &items, out_tx).await;
            let _ = out_tx.send(DaemonMessage::RecoverResult {
                request_id,
                results,
            });
        }
        _ => warn!("recovery::handle: dispatch routed a message this module does not handle"),
    }
    Ok(())
}

/// The session ids being recovered or resumed right now.
#[derive(Clone, Default)]
pub struct RecoveryClaims(Arc<std::sync::Mutex<std::collections::HashSet<String>>>);

impl RecoveryClaims {
    /// Claims `id` for one recovery; None while another holds it. The claim
    /// ends when the returned guard drops, on every exit path.
    pub(crate) fn claim(&self, id: &str) -> Option<RecoveryClaim> {
        if !crate::sync::lock(&self.0).insert(id.to_owned()) {
            return None;
        }
        Some(RecoveryClaim {
            claims: self.clone(),
            id: id.to_owned(),
        })
    }
}

/// One held claim from [`RecoveryClaims::claim`].
pub(crate) struct RecoveryClaim {
    claims: RecoveryClaims,
    id: String,
}

impl Drop for RecoveryClaim {
    fn drop(&mut self) {
        crate::sync::lock(&self.claims.0).remove(&self.id);
    }
}

/// The error a recovery or Resume gets while another holds the session.
const ALREADY_RECOVERING: &str = "already being recovered";

/// Reattach orphan sessions (alive but detached) and abandoned sessions
/// (dead: a daemon crash, a reboot or a killed process tree ended them)
/// before any clients connect so the
/// initial state snapshot already includes them.
///
/// Post-C.3: orphans whose sidecar carries `tracer_pid` + `tracer_pipe` get
/// wired up to the still-running rt-tracer via pipe, restoring full IO.
/// A reattach failure (tracer died between liveness check and pipe open,
/// or another daemon claimed the pipe first) routes the session to the
/// abandoned bucket so the user can Resume from B.2's UI. Legacy sidecars
/// (no tracer fields) fall through to the read-only orphan path — pre-C.3
/// children can't survive the daemon anyway, so this branch is only ever
/// taken by sidecars from a downgrade scenario.
pub(super) async fn reattach_orphans(
    sessions: &Arc<SessionRegistry>,
    dirs: &Dirs,
    outlets: &Outlets,
    orphans: Vec<OrphanMeta>,
    abandoned: Vec<OrphanMeta>,
) {
    let total_start = std::time::Instant::now();
    let orphan_count = orphans.len();
    let abandoned_count = abandoned.len();
    info!(orphan_count, abandoned_count, "reattach_orphans: begin");
    // Reattach concurrently. Each orphan's tracer connect can block up to the
    // per-tracer reattach budget, so a sequential loop made boot time scale
    // with the number of unreachable tracers (N × budget) and stalled the
    // handshake — a single dead tracer would delay every session. All
    // reattaches still complete before the caller binds the listener, so the
    // "clients only see fully-wired sessions" invariant holds; the registry
    // mutations inside each task are independently locked.
    let mut tasks = Vec::with_capacity(orphans.len());
    for meta in orphans {
        tasks.push(tokio::spawn(reattach_one(
            Arc::clone(sessions),
            dirs.clone(),
            outlets.clone(),
            meta,
        )));
    }
    let mut restarts = Vec::new();
    for task in tasks {
        match task.await {
            Ok(Some(restart)) => restarts.push(restart),
            Ok(None) => {}
            Err(err) => warn!(?err, "reattach_orphans: reattach task failed to join"),
        }
    }
    for meta in abandoned {
        sessions.insert_abandoned(&meta);
    }
    // Every sidecar's record is in the registry only now, so a discovery
    // pass excludes every conversation id a sibling's sidecar holds.
    for restart in restarts {
        let session_id = restart.session_id.clone();
        if restart_discovery(sessions, restart) {
            discovery::start_poller(sessions, dirs.clone(), session_id);
        }
    }
    info!(
        orphan_count,
        abandoned_count,
        elapsed_ms = u64::try_from(total_start.elapsed().as_millis()).unwrap_or(u64::MAX),
        "reattach_orphans: done"
    );
}

/// Whether a reattached session's status runs on the shell's watcher: a plain
/// shell, or an agent typed into its shell at spawn.
fn runs_shell_watcher(meta: &OrphanMeta) -> bool {
    meta.mode == SessionMode::PlainShell || meta.agent_in_shell
}

/// A reattached session whose conversation discovery restarts once every
/// orphan is in the registry.
struct DiscoveryRestart {
    session_id: String,
    baseline: Baseline,
}

/// Where a reattached session's status watcher hands what it reads: the
/// attention events and the chat mirror.
#[derive(Clone)]
pub(super) struct Outlets {
    pub(super) attention_tx: mpsc::UnboundedSender<pty_state::AttentionEvent>,
    pub(super) chat: crate::chat_mirror::ChatMirror,
}

/// Reattach a single orphan to its still-running tracer, or route it to the
/// abandoned bucket if the tracer is unreachable. Runs as its own task so a
/// slow/dead tracer doesn't serialize the others (see `reattach_orphans`).
/// Answers the discovery restart a reattached session needs, which the
/// caller starts after every reattach has joined.
async fn reattach_one(
    sessions: Arc<SessionRegistry>,
    dirs: Dirs,
    outlets: Outlets,
    meta: OrphanMeta,
) -> Option<DiscoveryRestart> {
    let session_start = std::time::Instant::now();
    let (Some(pipe), Some(tracer_pid)) = (meta.tracer_pipe.as_deref(), meta.tracer_pid) else {
        sessions.insert_orphan(&meta);
        return None;
    };
    match tracer_client::reattach(
        &meta.session_id,
        pipe,
        tracer_pid,
        expected_output_subscribers(meta.mode),
    )
    .await
    {
        Ok(pty) => {
            info!(
                session_id = %meta.session_id,
                tracer_pid,
                elapsed_ms = u64::try_from(session_start.elapsed().as_millis()).unwrap_or(u64::MAX),
                "tracer reattach succeeded"
            );
            let pending = sessions.insert_reattached(&meta, Arc::clone(&pty));
            let snap_tx =
                attach_lifecycle(&sessions, meta.session_id.clone(), &pty, Some(dirs.clone()));
            // Only a shell's classifier reads input volume.
            let shell_watcher = runs_shell_watcher(&meta);
            let shell_input = shell_watcher.then(mpsc::unbounded_channel::<usize>);
            let fresh = screen::Screen::new(screen::REATTACH_COLS, screen::REATTACH_ROWS);
            // The sidecar's title stands in until the replay or the stream paints one.
            fresh.seed_title(meta.terminal_title.as_deref());
            let screen: screen::SharedScreen = Arc::new(Mutex::new(fresh));
            let (restored, agent) = {
                let mut guard = crate::sync::lock(pending.arc());
                guard.scrollback_snapshot_req = Some(snap_tx);
                if let Some((in_tx, _)) = &shell_input {
                    guard.input_notifier = Some(in_tx.clone());
                }
                guard.screen = Some(Arc::clone(&screen));
                (guard.status, guard.agent.clone())
            };
            pty.resize(screen::REATTACH_COLS, screen::REATTACH_ROWS);
            if let Some((_, in_rx)) = shell_input {
                pty_state::watch_plain_shell(
                    &sessions,
                    meta.session_id.clone(),
                    pty_state::ShellStreams {
                        output: pty.output.subscribe_lossless(),
                        input_pulses: in_rx,
                        screen,
                        rules: rules_for(&agent),
                        chat: outlets.chat.tap(&meta.session_id, &agent),
                    },
                    outlets.attention_tx.clone(),
                    restored,
                    pty_state::ShellLaunch::Plain,
                );
            } else {
                pty_state::watch(
                    &sessions,
                    meta.session_id.clone(),
                    pty_state::AgentStreams {
                        output: pty.output.subscribe_lossless(),
                        screen,
                        rules: rules_for(&agent),
                        chat: outlets.chat.tap(&meta.session_id, &agent),
                    },
                    outlets.attention_tx.clone(),
                );
            }
            osc_title::watch(
                &sessions,
                meta.session_id.clone(),
                pty.output.subscribe(),
                shell_watcher,
            );
            pending.publish();
            reattach_baseline(&meta, agent_registry::plugin).map(|baseline| DiscoveryRestart {
                session_id: meta.session_id.clone(),
                baseline,
            })
        }
        Err(err) => {
            warn!(
                ?err,
                session_id = %meta.session_id,
                tracer_pid,
                elapsed_ms = u64::try_from(session_start.elapsed().as_millis()).unwrap_or(u64::MAX),
                "tracer reattach failed; routing to abandoned"
            );
            sessions.insert_abandoned(&meta);
            None
        }
    }
}

/// The baseline a reattached session's conversation discovery restarts
/// from: an interactive session whose sidecar holds no conversation id and
/// whose plugin (found through `plugins`) discovers its conversation after
/// launch. Its launch is the session's start time and the baseline is
/// empty, so a conversation created while no daemon watched is still found;
/// the folder is the one it started in. `None` for every other session.
fn reattach_baseline(meta: &OrphanMeta, plugins: PluginLookup) -> Option<Baseline> {
    if meta.mode != SessionMode::Interactive || meta.conversation_id.is_some() {
        return None;
    }
    let config = meta.spawn_config.as_ref()?;
    let selection = config.agent.as_ref()?;
    let Some(plugin) = plugins(&selection.agent) else {
        warn!(
            session_id = %meta.session_id,
            "no agent plugin `{}` is registered; the reattached session's conversation is not looked for",
            selection.agent.0
        );
        return None;
    };
    if !matches!(
        plugin.conversation_plan(&selection.options, None),
        ConversationPlan::DiscoverAfterLaunch
    ) {
        return None;
    }
    let Some(folder) = history::start_folder(&meta.members, Some(config)) else {
        warn!(
            session_id = %meta.session_id,
            "the reattached session names no start folder; its conversation is not looked for"
        );
        return None;
    };
    Some(Baseline {
        ids: HashSet::new(),
        plugin,
        rows: conversations::lookup_rows(&config.extra_env),
        folder: PathBuf::from(folder),
        launched_at: meta.started_at,
    })
}

/// Register `restart`'s waiter, once every reattached and abandoned sidecar
/// is in the registry, when its session is still running with no
/// conversation id. A session that ended or gained an id before then gets
/// none. Answers whether one was registered, so the caller starts its
/// poller.
fn restart_discovery(sessions: &SessionRegistry, restart: DiscoveryRestart) -> bool {
    let waiting = sessions.get(&restart.session_id).is_some_and(|rec| {
        let rec = crate::sync::lock(&rec);
        !matches!(rec.status, SessionStatus::Stopped | SessionStatus::Error)
            && rec.conversation_id.is_none()
    });
    if !waiting {
        info!(
            session_id = %restart.session_id,
            "discovery: the reattached session ended or holds a conversation; not looking for one"
        );
        return false;
    }
    discovery::register(sessions, Waiter::new(restart.session_id, restart.baseline));
    true
}

/// Resume an abandoned session: read its sidecar (spawn config +
/// `last_prompt`), spawn a session with the same config — continuing the
/// session's own agent conversation when its transcript is still there, else
/// replaying the captured first prompt — then hand the new session the old
/// one's name, look and sidebar place, remove the abandoned placeholder from
/// the registry and delete its on-disk sidecar.
///
/// The new session gets a new id (`spawn_session` generates one);
/// [`finish_resume`] rebinds every pane that pointed at the old id and moves
/// the id in each container's session order, so the resume lands in the slot
/// it left.
pub(super) async fn resume_abandoned(hub: &Hub, session_id: &str) -> anyhow::Result<()> {
    resume_abandoned_for(hub, session_id, None).await
}

/// [`resume_abandoned`], the new session's first update carrying `origin`,
/// the request that asked for the resume, when it named one.
pub(super) async fn resume_abandoned_for(
    hub: &Hub,
    session_id: &str,
    origin: Option<UpdateOrigin>,
) -> anyhow::Result<()> {
    let spawn = move |req: SpawnRequest, busy_excluded: bool, extras: SpawnExtras| {
        let origin = origin.clone();
        async move {
            spawn_session_with_extras(hub, req, origin, busy_excluded, extras)
                .await
                .map(|snap| snap.id)
        }
    };
    resume_abandoned_with(hub, session_id, spawn).await
}

/// The most predecessors a session names; the newest are kept.
const RESUMED_FROM_CAP: usize = 8;

/// The lineage a session replacing `old` carries: `old`'s own, then `old`.
fn lineage_of(old: &SessionRecord) -> Vec<String> {
    let mut lineage = old.resumed_from.clone();
    lineage.push(old.id.clone());
    lineage.drain(..lineage.len().saturating_sub(RESUMED_FROM_CAP));
    lineage
}

/// The extras of a spawn replacing `id`: its lineage and its members' start
/// commits while it is an abandoned session, and none otherwise, since
/// nothing else is replaced in place.
fn replacing_extras(hub: &Hub, id: &str) -> SpawnExtras {
    let (resumed_from, start_shas) = hub.sessions.get(id).map_or_else(Default::default, |rec| {
        let rec = crate::sync::lock(&rec);
        if rec.is_abandoned {
            (lineage_of(&rec), history::start_shas_of(&rec.members))
        } else {
            Default::default()
        }
    });
    SpawnExtras {
        resumed_from,
        start_shas,
        ..SpawnExtras::default()
    }
}

/// [`resume_abandoned`], starting the session with `spawn`, which returns the
/// new session's id.
async fn resume_abandoned_with<F, Fut>(hub: &Hub, session_id: &str, spawn: F) -> anyhow::Result<()>
where
    F: Fn(SpawnRequest, bool, SpawnExtras) -> Fut,
    Fut: Future<Output = anyhow::Result<String>>,
{
    let _claim = hub
        .recovering
        .claim(session_id)
        .ok_or_else(|| anyhow!("session {session_id} is {ALREADY_RECOVERING}"))?;
    let (req, busy_excluded) = resume_request(hub, session_id).await?;
    let extras = replacing_extras(hub, session_id);
    let new_id = spawn(req, busy_excluded, extras).await?;
    finish_resume(hub, session_id, &new_id);
    Ok(())
}

/// The request that resumes the abandoned session `id`, and the busy
/// exclusion it keeps: the session's own conversation continued when its
/// transcript is still there, else a fresh start replaying the first prompt
/// (what a plain shell always gets). A conversation that can no longer be
/// resumed never refuses the Resume the user asked for, and neither does a
/// worktree that is gone (the unpinned request recreates it) or one a live
/// session holds (the unpinned spawn refuses it, as it always did).
async fn resume_request(hub: &Hub, id: &str) -> anyhow::Result<(SpawnRequest, bool)> {
    let (fallback, busy_excluded) = {
        let rec = hub
            .sessions
            .get(id)
            .ok_or_else(|| anyhow!("unknown session: {id}"))?;
        abandoned_resume_request(&crate::sync::lock(&rec))?
    };
    match rerun_request(hub, id).await {
        Ok(rerun)
            if rerun.request.resume_conversation.is_some()
                && pinned_worktrees_exist(&rerun.request.target)
                && !pinned_worktree_in_use(hub, id, &rerun.request.target) =>
        {
            let mut req = rerun.request;
            req.initial_prompt = None;
            Ok((req, busy_excluded))
        }
        Ok(_) => Ok((fallback, busy_excluded)),
        Err(err) => {
            warn!(session_id = %id, ?err, "resume: no rerun request, starting fresh");
            Ok((fallback, busy_excluded))
        }
    }
}

/// Whether every worktree path `target` pins still exists as a directory.
/// A pinned spawn of a folder that is gone refuses ("no longer readable"),
/// where the unpinned request recreates the worktree the session left.
fn pinned_worktrees_exist(target: &SpawnTarget) -> bool {
    match target {
        SpawnTarget::Single {
            existing_worktree: Some(path),
            ..
        } => Path::new(path).is_dir(),
        SpawnTarget::Workspace {
            existing_worktrees, ..
        } => existing_worktrees
            .iter()
            .all(|pin| Path::new(&pin.path).is_dir()),
        _ => true,
    }
}

/// The request that resumes the abandoned `rec`, replaying its first prompt,
/// and the busy exclusion the resumed session keeps.
fn abandoned_resume_request(rec: &SessionRecord) -> anyhow::Result<(SpawnRequest, bool)> {
    let session_id = &rec.id;
    if !rec.is_abandoned {
        return Err(anyhow!(
            "session {session_id} is not abandoned; refusing to resume"
        ));
    }
    let Some(stored) = &rec.spawn_config else {
        return Err(anyhow!(
            "session {session_id} has no stored spawn config; cannot resume"
        ));
    };
    let mut req = stored.to_clone_request();
    req.initial_prompt.clone_from(&rec.last_prompt);
    Ok((req, rec.busy_excluded))
}

/// After a successful Resume spawn of the abandoned `old_id` as `new_id`:
/// rebind any pane that pointed at the abandoned session to the fresh one,
/// in every client layout, so the resume reattaches to its original slot
/// instead of orphaning into the sidebar as an unbound session; give the
/// fresh session the name, the look and the sidebar place the abandoned one
/// held; remove the abandoned placeholder and its sidecar (if the spawn
/// failed, the placeholder stays so the user can try again); and mark its
/// history entry recovered, so it stops counting as a session to recover.
fn finish_resume(hub: &Hub, old_id: &str, new_id: &str) {
    rebind_session_panes(hub, old_id, new_id);
    carry_identity(hub, old_id, new_id);
    keep_session_order(hub, old_id, new_id);
    discard_abandoned(hub, old_id);
    mark_history_recovered(hub, old_id);
}

/// Give the spawned `new_id` the name and the look of the abandoned `old_id`
/// it resumed, as `RenameSession` and `SetSessionAppearance` set them. An old
/// record with no user rename, or a new one the registry does not hold,
/// leaves the new record's own default label.
fn carry_identity(hub: &Hub, old_id: &str, new_id: &str) {
    let Some((user_label, appearance)) = hub.sessions.get(old_id).map(|rec| {
        let rec = crate::sync::lock(&rec);
        (rec.user_label.clone(), rec.appearance.clone())
    }) else {
        return;
    };
    hub.sessions.update(new_id, |guard| {
        guard.user_label.clone_from(&user_label);
        guard.label = user_label
            .clone()
            .unwrap_or_else(|| guard.default_label.clone());
        guard.appearance.clone_from(&appearance);
    });
}

/// Put `new_id` in `old_id`'s place in every container's session order, and
/// tell the clients, so a resumed or recovered session keeps the sidebar slot
/// it held. A failed save is logged and never fails the respawn.
fn keep_session_order(hub: &Hub, old_id: &str, new_id: &str) {
    let changed = match crate::registry::replace_session_in_order(&hub.state, old_id, new_id) {
        Ok(changed) => changed,
        Err(err) => {
            warn!(?err, %old_id, %new_id, "keeping the session order: state.mutate failed");
            return;
        }
    };
    for (container_id, ordered_ids) in changed {
        let _ = hub.state_events.send(StateEvent::SessionsReordered {
            container_id,
            ordered_ids,
        });
    }
}

/// Resume, one at a time and with no client, the sessions the last run lost
/// with no end recorded (`ids`): each one that is an abandoned interactive
/// agent session whose own conversation can be continued in the folders it
/// ran in is respawned continuing that conversation, in its panes. Any other
/// stays abandoned, for Recover. Returns how many were resumed and how many
/// were left, and keeps them in `Hub::start_resume`.
pub(super) async fn auto_resume(
    hub: Hub,
    ids: Vec<String>,
    in_flight: ResumeInFlight,
) -> (usize, usize) {
    let spawn = |req: SpawnRequest, busy_excluded: bool, extras: SpawnExtras| {
        let hub = &hub;
        async move {
            spawn_session_with_extras(hub, req, None, busy_excluded, extras)
                .await
                .map(|snap| snap.id)
        }
    };
    auto_resume_with(&hub, ids, spawn, in_flight).await
}

/// `Hub::resume_in_flight`, held true from [`ResumeInFlight::start`] until
/// the guard drops: when the resume ends, panics or is aborted.
pub(super) struct ResumeInFlight(Arc<AtomicBool>);

impl ResumeInFlight {
    pub(super) fn start(flag: &Arc<AtomicBool>) -> Self {
        flag.store(true, Ordering::SeqCst);
        Self(Arc::clone(flag))
    }
}

impl Drop for ResumeInFlight {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// [`auto_resume`], starting each session with `spawn`, which returns the
/// new session's id.
async fn auto_resume_with<F, Fut>(
    hub: &Hub,
    ids: Vec<String>,
    spawn: F,
    in_flight: ResumeInFlight,
) -> (usize, usize)
where
    F: Fn(SpawnRequest, bool, SpawnExtras) -> Fut,
    Fut: Future<Output = anyhow::Result<String>>,
{
    let _in_flight = in_flight;
    let (mut resumed, mut left) = (0, 0);
    for id in ids {
        match auto_resume_one(hub, &id, &spawn).await {
            Ok(Some(new_id)) => {
                info!(session_id = %id, %new_id, "auto-resume at start: resumed");
                resumed += 1;
            }
            Ok(None) => {}
            Err(reason) => {
                info!(session_id = %id, %reason, "auto-resume at start: left for Recover");
                left += 1;
            }
        }
    }
    info!(resumed, left, "auto-resume at start finished");
    *crate::sync::lock(&hub.start_resume) = Some((resumed, left));
    if resumed > 0 || left > 0 {
        let _ = hub.state_events.send(StateEvent::ResumeReport {
            resumed: u32::try_from(resumed).unwrap_or(u32::MAX),
            left_in_recover: u32::try_from(left).unwrap_or(u32::MAX),
        });
    }
    (resumed, left)
}

/// Auto-resume the lost session `id`: the new session's id, `None` when a
/// recovery or a Resume already holds it or it is already gone (resumed,
/// recovered or dismissed), or why it stays abandoned.
async fn auto_resume_one<F, Fut>(hub: &Hub, id: &str, spawn: &F) -> Result<Option<String>, String>
where
    F: Fn(SpawnRequest, bool, SpawnExtras) -> Fut,
    Fut: Future<Output = anyhow::Result<String>>,
{
    let Some(_claim) = hub.recovering.claim(id) else {
        info!(session_id = %id, "auto-resume at start: skipped, a recovery or Resume holds it");
        return Ok(None);
    };
    if hub.sessions.get(id).is_none() {
        info!(session_id = %id, "auto-resume at start: skipped, the session is already gone");
        return Ok(None);
    }
    let (req, busy_excluded) = auto_resume_request(hub, id).await?;
    let extras = replacing_extras(hub, id);
    let new_id = spawn(req, busy_excluded, extras)
        .await
        .map_err(|err| format!("spawn failed: {err:#}"))?;
    finish_resume(hub, id, &new_id);
    Ok(Some(new_id))
}

/// The request that continues the lost session `id`'s own conversation in the
/// folders it ran in, and the busy exclusion it keeps; or why it can't.
async fn auto_resume_request(hub: &Hub, id: &str) -> Result<(SpawnRequest, bool), String> {
    let (busy_excluded, members) = {
        let rec = hub
            .sessions
            .get(id)
            .ok_or_else(|| "no such session".to_owned())?;
        let rec = crate::sync::lock(&rec);
        if let Some(reason) = auto_resume_refusal(&rec) {
            return Err(reason.to_owned());
        }
        (rec.busy_excluded, rec.members.clone())
    };
    let rerun = rerun_request(hub, id)
        .await
        .map_err(|err| format!("{err:#}"))?;
    if rerun.unpinned {
        return Err("its worktrees could not be pinned to the folders they ran in".to_owned());
    }
    if rerun.request.resume_conversation.is_none() {
        return Err("its conversation's transcript was not found".to_owned());
    }
    if !in_place_checkouts_on_branch(&rerun.request.target, &members).await {
        return Err("its checkout is on another branch".to_owned());
    }
    if pinned_worktree_in_use(hub, id, &rerun.request.target) {
        return Err("its worktree is in use by another session".to_owned());
    }
    Ok((rerun.request, busy_excluded))
}

/// Whether an in-place `target` needs no checkout: every member's folder is
/// already on the branch the spawn would check out. A worktree or standalone
/// target needs none.
async fn in_place_checkouts_on_branch(target: &SpawnTarget, members: &[SessionMember]) -> bool {
    let (SpawnTarget::Single {
        use_worktree: false,
        branch_name: branch,
        ..
    }
    | SpawnTarget::Workspace {
        use_worktree: false,
        branch_name: branch,
        ..
    }) = target
    else {
        return true;
    };
    if members.is_empty() {
        return false;
    }
    for member in members {
        let current = crate::git::current_branch(Path::new(&member.worktree_path)).await;
        if !matches!(current, Ok(Some(ref name)) if name == branch) {
            return false;
        }
    }
    true
}

/// Whether a live session other than `id` holds a worktree `target` pins.
fn pinned_worktree_in_use(hub: &Hub, id: &str, target: &SpawnTarget) -> bool {
    let pinned: Vec<&str> = match target {
        SpawnTarget::Single {
            existing_worktree: Some(path),
            ..
        } => vec![path.as_str()],
        SpawnTarget::Workspace {
            existing_worktrees, ..
        } => existing_worktrees
            .iter()
            .map(|pin| pin.path.as_str())
            .collect(),
        _ => Vec::new(),
    };
    pinned
        .into_iter()
        .any(|path| !active_sessions_using_worktree(hub, path, Some(id)).is_empty())
}

/// Why the record `rec` is no session to resume unattended, if it is not.
fn auto_resume_refusal(rec: &SessionRecord) -> Option<&'static str> {
    if !rec.is_abandoned {
        return Some("not abandoned");
    }
    if rec.mode != SessionMode::Interactive {
        return Some("not an interactive session");
    }
    if !agent_registry::plugin(&rec.agent).is_some_and(|plugin| plugin.descriptor().caps.resume) {
        return Some("the agent cannot resume");
    }
    if rec.spawn_config.is_none() {
        return Some("no stored spawn config");
    }
    if rec.conversation_id.is_none() {
        return Some("no recorded conversation");
    }
    None
}

/// Resume every session currently flagged as abandoned. Iterates the
/// registry snapshot (taken upfront to avoid mutating it while iterating),
/// calls `resume_abandoned` for each, and emits an `Error` message per
/// failure so the user can see which ones didn't make it. Successful
/// resumes are handled by `resume_abandoned` itself (the spawn broadcasts
/// the new session's `SessionUpdated`, and it consumes the sidecar).
async fn resume_all_abandoned(hub: &Hub, out_tx: &mpsc::UnboundedSender<DaemonMessage>) {
    let abandoned_ids: Vec<String> = hub
        .sessions
        .snapshots()
        .into_iter()
        .filter(|s| s.is_abandoned)
        .map(|s| s.id)
        .collect();
    info!(
        count = abandoned_ids.len(),
        "resume_all_abandoned: starting bulk resume"
    );
    for id in abandoned_ids {
        if let Err(err) = resume_abandoned(hub, &id).await {
            warn!(session_id = %id, ?err, "bulk resume: per-session failure");
            let _ = out_tx.send(DaemonMessage::Error {
                message: format!("resume {id}: {err}"),
                request_id: None,
                code: Some(protocol::error_codes::RESUME_FAILED.to_owned()),
            });
        }
    }
}

/// Record in the session history that `session_id` ended for `end`. The first
/// record for a session wins; see [`history::write_if_absent`].
pub(super) fn record_end(hub: &Hub, session_id: &str, end: SessionEnd) {
    history::record_session_end(&hub.sessions, &hub.dirs, session_id, end);
}

/// The session history as the client lists it, read off the async runtime.
/// A session still in the Abandoned group is listed too: recovering it from
/// the history removes it from that group.
async fn session_history_items(hub: &Hub) -> Vec<protocol::SessionHistoryItem> {
    let dirs = hub.dirs.clone();
    let repos = hub.state.with_persisted(|s| s.repos.clone());
    tokio::task::spawn_blocking(move || {
        history::history_items(
            &dirs,
            &repos,
            &|entry| conversations::lookup_rows(history::recorded_env(entry)),
            agent_registry::plugin,
        )
    })
    .await
    .unwrap_or_else(|err| {
        warn!(?err, "building the session history failed");
        Vec::new()
    })
}

/// Broadcast the session history to every client whenever it changes while
/// the daemon runs: a session ending, or one being recovered.
pub(super) fn start_history_broadcaster(hub: &Hub) {
    let hub = hub.clone();
    let mut changes = history::subscribe_changes();
    tokio::spawn(async move {
        while changes.changed().await.is_ok() {
            let items = session_history_items(&hub).await;
            let _ = hub.state_events.send(StateEvent::SessionHistory(items));
        }
    });
}

/// Recover each item in order: plan it from its history entry, register its
/// repo when asked, spawn it, and mark the entry recovered. A failed item
/// doesn't stop the others; each gets its own result.
async fn recover_sessions(
    hub: &Hub,
    items: &[protocol::RecoverItem],
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
) -> Vec<protocol::RecoverItemResult> {
    let mut results = Vec::with_capacity(items.len());
    for item in items {
        let outcome = recover_one(hub, item, out_tx).await;
        if let Err(error) = &outcome {
            warn!(history_id = %item.history_id, %error, "recover_sessions: item failed");
        }
        let (session_id, error) = match outcome {
            Ok(id) => (Some(id), None),
            Err(error) => (None, Some(error)),
        };
        results.push(protocol::RecoverItemResult {
            history_id: item.history_id.clone(),
            session_id,
            error,
        });
    }
    results
}

async fn recover_one(
    hub: &Hub,
    item: &protocol::RecoverItem,
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
) -> Result<String, String> {
    let spawn = move |req: SpawnRequest, busy_excluded: bool, extras: SpawnExtras| async move {
        spawn_session_with_extras(hub, req, None, busy_excluded, extras)
            .await
            .map(|snap| snap.id)
    };
    recover_one_with(hub, item, out_tx, spawn).await
}

/// [`recover_one`], starting the session with `spawn`, which returns the new
/// session's id.
async fn recover_one_with<F, Fut>(
    hub: &Hub,
    item: &protocol::RecoverItem,
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
    spawn: F,
) -> Result<String, String>
where
    F: Fn(SpawnRequest, bool, SpawnExtras) -> Fut,
    Fut: Future<Output = anyhow::Result<String>>,
{
    let _claim = hub
        .recovering
        .claim(&item.history_id)
        .ok_or_else(|| ALREADY_RECOVERING.to_owned())?;
    let entry = history::read_one(&hub.dirs, &item.history_id)
        .ok_or_else(|| format!("no history entry {}", item.history_id))?;
    let busy_excluded = {
        let live = hub.sessions.get(&item.history_id);
        let guard = live.as_ref().map(|rec| crate::sync::lock(rec));
        recovery_busy_excluded(guard.as_deref(), &entry)
    };
    let (repos, workspaces) = hub
        .state
        .with_persisted(|s| (s.repos.clone(), s.workspaces.clone()));
    let planned_item = item.clone();
    // Planning looks up transcripts on disk.
    let mut plan = tokio::task::spawn_blocking(move || {
        let registered = history::Registered {
            repos: &repos,
            workspaces: &workspaces,
        };
        let rows = conversations::lookup_rows(history::recorded_env(&entry));
        history::plan_recovery(
            &entry,
            &planned_item,
            &registered,
            agent_registry::plugin,
            |agent, folder, id| recovery_conversation_exists(agent, folder, id, &rows),
        )
    })
    .await
    .map_err(|err| format!("planning the recovery failed: {err}"))??;
    // A row the recovery would spawn with that can't be resolved — an unset env
    // variable, or a saved secret no longer in the store — or that couldn't be
    // sealed, or a provider key that isn't set, refuses it here, on the request
    // the plan will spawn and before the registration and branch lookup below:
    // registering a repo writes `state.json` and broadcasts `Repos`, and a
    // recovery that then failed would leave a repo the user never asked for
    // behind a spawn that never happened. Planning only reads.
    check_spawn_request(&plan.request).map_err(|failure| format!("{failure}"))?;
    if let Some(path) = plan.register_repo.clone() {
        let repo = register_repo(hub, &path, None, out_tx)
            .await
            .map_err(|err| format!("registering {path}: {err:#}"))?;
        plan.bind_registered_repo(&repo.id);
    }
    if let Some(folder) = plan.placeholder_branch_folder() {
        let current = crate::git::current_branch(Path::new(folder)).await;
        plan.name_branch(history::branch_or_placeholder(current));
    }
    let extras = SpawnExtras {
        hook_agent: plan.hook_agent,
        resume_conversation: plan.resume_conversation,
        hook_options: plan.hook_options,
        resumed_from: replacing_extras(hub, &item.history_id).resumed_from,
        start_shas: plan.start_shas,
    };
    let new_id = spawn(plan.request, busy_excluded, extras)
        .await
        .map_err(|err| format!("{err:#}"))?;
    finish_recovery(hub, &item.history_id, &new_id);
    Ok(new_id)
}

/// The busy exclusion a recovered session starts with. A session still in
/// the Abandoned group (`live`) may have been toggled after its history entry
/// was written, so its flag wins; otherwise the entry's.
fn recovery_busy_excluded(live: Option<&SessionRecord>, entry: &protocol::HistoryEntry) -> bool {
    match live {
        Some(rec) if rec.is_abandoned => rec.busy_excluded,
        _ => entry.busy_excluded,
    }
}

/// Whether `agent` still holds conversation `id` for `folder`, looked up with
/// the session's `rows`.
pub(super) fn recovery_conversation_exists(
    agent: &AgentId,
    folder: &str,
    id: &str,
    rows: &ResolvedRows,
) -> bool {
    let Some(plugin) = agent_registry::plugin(agent) else {
        warn!(
            "no agent plugin `{}` is registered; its conversation is taken as gone",
            agent.0
        );
        return false;
    };
    conversations::exists(plugin, Path::new(folder), id, rows)
}

/// The first of `candidates` whose conversation `agent` still holds for
/// `folder`, looked up with the session's `rows`. It reads the disk, so
/// callers run it off the record lock.
pub(super) fn first_existing_conversation(
    agent: &AgentId,
    folder: &str,
    candidates: Vec<String>,
    rows: &ResolvedRows,
) -> Option<String> {
    candidates
        .into_iter()
        .find(|id| recovery_conversation_exists(agent, folder, id, rows))
}

/// After a successful recovery spawn of `history_id` as `new_id`: mark the
/// history entry recovered and, when that session still sits in the
/// Abandoned group, hand its panes to `new_id` in every client layout, give
/// the new session the name, the look and the sidebar place the abandoned one
/// held, and remove it from there. Its history entry already exists, so the
/// removal writes no second end.
fn finish_recovery(hub: &Hub, history_id: &str, new_id: &str) {
    mark_history_recovered(hub, history_id);
    let still_abandoned = hub
        .sessions
        .get(history_id)
        .is_some_and(|rec| crate::sync::lock(&rec).is_abandoned);
    if still_abandoned {
        rebind_session_panes(hub, history_id, new_id);
        carry_identity(hub, history_id, new_id);
        keep_session_order(hub, history_id, new_id);
        discard_abandoned(hub, history_id);
    }
}

/// Stamp the history entry for `session_id` recovered now, logging a failure
/// instead of returning it: the recovery itself already succeeded.
pub(super) fn mark_history_recovered(hub: &Hub, session_id: &str) {
    if let Err(err) = history::mark_recovered(&hub.dirs, session_id, chrono::Utc::now()) {
        warn!(?err, history_id = %session_id, "failed to mark history entry recovered");
    }
}

/// The user's Dismiss of an abandoned session: its start-up loss entry
/// becomes `StoppedByUser`, so it stops counting as a session to recover, and
/// the session is discarded.
fn dismiss_abandoned(hub: &Hub, session_id: &str) -> anyhow::Result<()> {
    let _claim = hub
        .recovering
        .claim(session_id)
        .ok_or_else(|| anyhow!("This session is being resumed."))?;
    if let Err(err) = history::dismiss_start_up_loss(&hub.dirs, session_id) {
        warn!(?err, %session_id, "failed to record the dismissed session as stopped");
    }
    discard_abandoned(hub, session_id);
    Ok(())
}

/// Remove an abandoned session from the registry + delete its sidecar.
/// Used both as the cleanup step after a successful Resume and as the
/// user-initiated "Dismiss" action for sessions they don't want to
/// recover. Clients hear of the removal from the registry, which tells them
/// after the session that replaced this one was published.
pub(super) fn discard_abandoned(hub: &Hub, session_id: &str) {
    record_end(hub, session_id, SessionEnd::StoppedByUser);
    hub.sessions.delete_sidecar(session_id);
    hub.sessions.delete_session_dir(session_id);
    hub.sessions.remove(session_id);
    hub.live_lines.forget(session_id);
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::env_secrets;
    use crate::server::spawn::check_spawn_request_with;
    use crate::server::test_support::{
        CLAUDE_HOME_LOCK, MISSING_SECRET_ID, ScratchClaudeHome, UNSET_REF, deepseek_key,
        deepseek_options, deepseek_spawn, dispatch_all, dispatch_one, env, env_ref_repo_hub,
        env_spawn, git_init, git_ok, idle_record, secret_ref, snapshot_of, spawnless_test_hub,
        test_hub,
    };
    use crate::session::SessionEvent;
    use chrono::Utc;
    use protocol::{SessionMember, SpawnTarget};
    use std::path::PathBuf;
    use tokio::sync::broadcast;

    #[test]
    fn a_reattached_agent_in_shell_session_runs_the_plain_shell_watcher() {
        let meta = |mode| {
            crate::orphan::meta_from_record(
                "s1".to_owned(),
                4242,
                "s1".to_owned(),
                protocol::SessionKind::Standalone,
                mode,
                Vec::new(),
                Utc::now(),
                None,
                Some("claude".to_owned()),
                Some(agent_registry::default_agent()),
                None,
                None,
                None,
                Some(4242),
                Some(r"\\.\pipe\rt-tracer-s1".to_owned()),
                None,
                None,
            )
            .expect("build meta")
        };
        let mut hosted = meta(SessionMode::Interactive);
        assert!(
            !runs_shell_watcher(&hosted),
            "an agent that is the PTY child runs the agent watcher"
        );
        hosted.agent_in_shell = true;
        assert!(
            runs_shell_watcher(&hosted),
            "an agent inside its shell runs the shell's watcher"
        );
        assert!(runs_shell_watcher(&meta(SessionMode::PlainShell)));
    }

    /// A plugin that discovers its conversation after launch.
    static DISCOVERING_AGENT: std::sync::LazyLock<agent_api::test_agent::TestAgent> =
        std::sync::LazyLock::new(|| {
            agent_api::test_agent::TestAgent::new(agent_api::ConversationPlan::DiscoverAfterLaunch)
        });

    /// A plugin that mints its conversation id before launch.
    static MINTING_AGENT: std::sync::LazyLock<agent_api::test_agent::TestAgent> =
        std::sync::LazyLock::new(|| {
            agent_api::test_agent::TestAgent::new(agent_api::ConversationPlan::Minted(
                "minted-1".to_owned(),
            ))
        });

    #[expect(clippy::unnecessary_wraps, reason = "a PluginLookup answers an Option")]
    fn discovering_plugin(_agent: &AgentId) -> Option<&'static dyn agent_api::AgentPlugin> {
        Some(&*DISCOVERING_AGENT)
    }

    #[expect(clippy::unnecessary_wraps, reason = "a PluginLookup answers an Option")]
    fn minting_plugin(_agent: &AgentId) -> Option<&'static dyn agent_api::AgentPlugin> {
        Some(&*MINTING_AGENT)
    }

    /// The folder the reattached session `s1` started in.
    const START_FOLDER: &str = r"C:\work\started-here";

    /// The sidecar of a reattached interactive session `s1` of the test
    /// agent, started in [`START_FOLDER`] and since moved elsewhere, holding
    /// no conversation id.
    fn test_agent_meta() -> OrphanMeta {
        let config = protocol::SpawnConfig {
            target: SpawnTarget::Standalone {
                cwd: Some(START_FOLDER.to_owned()),
                add_dirs: Vec::new(),
            },
            mode: SessionMode::Interactive,
            dangerously_skip_permissions: false,
            agent: Some(protocol::AgentSelection {
                agent: AgentId("test-agent".to_owned()),
                options: protocol::OptionValues::from([
                    (
                        "mode".to_owned(),
                        protocol::OptionValue::Text("fast".to_owned()),
                    ),
                    ("sandbox".to_owned(), protocol::OptionValue::Bool(false)),
                ]),
            }),
            extra_args: Vec::new(),
            extra_env: Vec::new(),
        };
        crate::orphan::meta_from_record(
            "s1".to_owned(),
            4242,
            "s1".to_owned(),
            protocol::SessionKind::Standalone,
            SessionMode::Interactive,
            Vec::new(),
            chrono::DateTime::from_timestamp(1_700_000_000, 0).expect("a valid time"),
            None,
            Some("test-agent".to_owned()),
            Some(AgentId("test-agent".to_owned())),
            Some(config),
            None,
            Some(r"C:\work\moved-here".to_owned()),
            Some(4242),
            Some(r"\\.\pipe\rt-tracer-s1".to_owned()),
            None,
            None,
        )
        .expect("build meta")
    }

    #[tokio::test]
    async fn a_reattached_discover_after_launch_session_restarts_discovery() {
        let meta = test_agent_meta();
        let baseline = reattach_baseline(&meta, discovering_plugin).expect("a baseline");
        assert!(baseline.ids.is_empty(), "the baseline is empty");
        assert_eq!(
            baseline.launched_at, meta.started_at,
            "launched at the start"
        );
        assert_eq!(
            baseline.folder,
            PathBuf::from(START_FOLDER),
            "the folder it started in, not its current one"
        );
        assert_eq!(
            history::start_folder(&meta.members, meta.spawn_config.as_ref()).as_deref(),
            Some(START_FOLDER)
        );

        let dirs = history::test_support::scratch_dirs("reattach-restarts-discovery");
        let registry = SessionRegistry::new(dirs.clone());
        registry.insert(history::test_support::record(
            "s1",
            SessionMode::Interactive,
        ));
        assert!(restart_discovery(&registry, restart_of(&meta)));
        let waiter = registry
            .discovery()
            .waiter("s1")
            .expect("a registered waiter");
        assert!(waiter.baseline().is_empty());
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn a_reattached_session_with_a_conversation_id_starts_no_discovery() {
        let mut meta = test_agent_meta();
        meta.conversation_id = Some("known-1".to_owned());
        assert!(reattach_baseline(&meta, discovering_plugin).is_none());
    }

    #[test]
    fn a_reattached_session_whose_plugin_mints_ids_starts_no_discovery() {
        let meta = test_agent_meta();
        assert!(reattach_baseline(&meta, minting_plugin).is_none());
    }

    /// The deferred restart of [`test_agent_meta`]'s session `s1`.
    fn restart_of(meta: &OrphanMeta) -> DiscoveryRestart {
        DiscoveryRestart {
            session_id: meta.session_id.clone(),
            baseline: reattach_baseline(meta, discovering_plugin).expect("a baseline"),
        }
    }

    /// Once every reattach has joined, a sibling's sidecar id is in the
    /// registry, so the restarted waiter of `s1` never claims it, even
    /// though it was active after `s1` started.
    #[tokio::test]
    async fn discovery_restarts_only_after_every_orphan_is_in_the_registry() {
        let dirs = history::test_support::scratch_dirs("reattach-restart-after-join");
        let registry = SessionRegistry::new(dirs.clone());
        let meta = test_agent_meta();
        DISCOVERING_AGENT.set_found(
            START_FOLDER,
            vec![agent_api::FoundConversation {
                id: "held-by-b".to_owned(),
                last_active: meta.started_at + chrono::TimeDelta::minutes(1),
                title: None,
            }],
        );
        registry.insert(history::test_support::record(
            "s1",
            SessionMode::Interactive,
        ));
        let mut sibling = history::test_support::record("s2", SessionMode::Interactive);
        sibling.conversation_id = Some("held-by-b".to_owned());
        registry.insert(sibling);

        assert!(restart_discovery(&registry, restart_of(&meta)));
        let waiter = registry
            .discovery()
            .waiter("s1")
            .expect("a registered waiter");
        discovery::pass(
            &registry,
            &dirs,
            &waiter,
            meta.started_at + chrono::TimeDelta::hours(1),
            discovery::PassBy::Poller,
        );
        let session = registry.get("s1").expect("s1 is registered");
        assert_eq!(
            crate::sync::lock(&session).conversation_id,
            None,
            "an id a sibling holds is never claimed"
        );
        assert!(
            registry.discovery().waiter("s1").is_some(),
            "s1 still waits for its own conversation"
        );
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A session that ended, or left the registry, before every reattach
    /// joined gets no waiter.
    #[tokio::test]
    async fn a_session_that_ended_before_the_join_gets_no_waiter() {
        let dirs = history::test_support::scratch_dirs("reattach-ended-before-join");
        let registry = SessionRegistry::new(dirs.clone());
        let meta = test_agent_meta();
        assert!(
            !restart_discovery(&registry, restart_of(&meta)),
            "a session no longer in the registry"
        );
        let mut ended = history::test_support::record("s1", SessionMode::Interactive);
        ended.status = protocol::SessionStatus::Stopped;
        registry.insert(ended);
        assert!(
            !restart_discovery(&registry, restart_of(&meta)),
            "a session that stopped"
        );
        assert!(registry.discovery().waiter("s1").is_none());
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    /// A recovered shell reattached after a restart still maps its hooks with
    /// the agent it typed its resume into; a shell without one maps none.
    #[tokio::test]
    async fn a_reattached_recovered_shell_maps_hooks_with_its_hook_agent() {
        use crate::history::test_support::fake_pty;
        use crate::server::build_loopback_router;
        use crate::server::test_support::{hook_request, snapshot_of};
        use tower::ServiceExt as _;
        let (hub, _scratch) = test_hub("reattached-shell-hook-agent");
        let mut exits = Vec::new();
        for (id, hook_agent) in [
            ("hooked", Some(agent_registry::default_agent())),
            ("bare", None),
        ] {
            let mut meta = crate::orphan::meta_from_record(
                id.to_owned(),
                4242,
                id.to_owned(),
                protocol::SessionKind::Standalone,
                SessionMode::PlainShell,
                Vec::new(),
                Utc::now(),
                None,
                Some("pwsh".to_owned()),
                Some(agent_registry::default_agent()),
                None,
                None,
                None,
                Some(4242),
                Some(format!(r"\\.\pipe\rt-tracer-{id}")),
                None,
                None,
            )
            .expect("build meta");
            meta.hook_agent = hook_agent;
            let (pty, exit_tx) = fake_pty();
            exits.push(exit_tx);
            hub.sessions.insert_reattached(&meta, pty).publish();
            let response = build_loopback_router(hub.clone())
                .oneshot(hook_request(
                    id,
                    Some("test-token"),
                    Some("100"),
                    r#"{"hook_event_name":"UserPromptSubmit"}"#,
                ))
                .await
                .expect("router answers");
            assert_eq!(response.status(), axum::http::StatusCode::NO_CONTENT);
        }
        assert_eq!(
            snapshot_of(&hub, "hooked").status,
            protocol::SessionStatus::Working,
            "the hook agent's plugin mapped the prompt"
        );
        assert_eq!(
            snapshot_of(&hub, "bare").status,
            protocol::SessionStatus::Idle,
            "a shell without a hook agent maps nothing"
        );
        drop(exits);
    }
    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong reply fails the test loudly")]
    async fn list_env_names_replies_with_names_and_no_values() {
        const NAME: &str = "RT_TEST_LIST_ENV_NAMES_7C21";
        const SENTINEL: &str = "rt-sentinel-value-5d9a0e";
        // SAFETY: the name is unique to this test and nothing else reads or
        // writes it; std serializes environment access on Windows.
        unsafe { std::env::set_var(NAME, SENTINEL) };
        let (hub, _scratch) = test_hub("list-env-names");
        let reply = dispatch_one(
            &hub,
            ClientMessage::ListEnvNames {
                request_id: Some("r1".to_owned()),
            },
        )
        .await;
        // SAFETY: as above.
        unsafe { std::env::remove_var(NAME) };
        let json = serde_json::to_string(&reply).expect("the reply serializes");
        let DaemonMessage::EnvNames { names, request_id } = reply else {
            panic!("expected env_names, got {reply:?}");
        };
        assert_eq!(request_id.as_deref(), Some("r1"));
        let entry = names
            .iter()
            .find(|entry| entry.name == NAME)
            .expect("the process variable is listed");
        assert!(entry.scopes.contains(&protocol::EnvScope::Process));
        assert!(!json.contains(SENTINEL), "no value on the wire");
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong reply fails the test loudly")]
    async fn history_lists_abandoned_tracer_lost_session() {
        use crate::history::test_support::record;
        let (hub, _scratch) = spawnless_test_hub("history-abandoned");
        write_history(&hub, "gone", SessionMode::PlainShell, false);
        write_history(&hub, "abandoned", SessionMode::PlainShell, false);
        write_history(&hub, "stopped", SessionMode::PlainShell, false);
        let mut abandoned = record("abandoned", SessionMode::PlainShell);
        abandoned.is_abandoned = true;
        abandoned.status = protocol::SessionStatus::Stopped;
        hub.sessions.insert(abandoned);
        let mut stopped = record("stopped", SessionMode::PlainShell);
        stopped.status = protocol::SessionStatus::Stopped;
        hub.sessions.insert(stopped);
        let reply =
            dispatch_one(&hub, ClientMessage::ListSessionHistory { request_id: None }).await;
        let DaemonMessage::SessionHistory { items, .. } = reply else {
            panic!("expected session_history, got {reply:?}");
        };
        let mut ids: Vec<&str> = items.iter().map(|i| i.entry.session_id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["abandoned", "gone", "stopped"]);
        let abandoned_item = items
            .iter()
            .find(|i| i.entry.session_id == "abandoned")
            .expect("abandoned listed");
        assert_eq!(abandoned_item.entry.end, SessionEnd::TracerLost);
    }

    /// Insert `id` as an abandoned session with an unrecovered `TracerLost`
    /// history entry, as a tracer loss leaves it.
    fn insert_abandoned_with_history(hub: &Hub, id: &str) {
        write_history(hub, id, SessionMode::Interactive, false);
        let mut rec = crate::history::test_support::record(id, SessionMode::Interactive);
        rec.is_abandoned = true;
        rec.status = protocol::SessionStatus::Stopped;
        hub.sessions.insert(rec);
    }

    #[tokio::test]
    async fn recovering_abandoned_entry_removes_abandoned_session() {
        let (hub, _scratch) = spawnless_test_hub("recover-abandoned");
        insert_abandoned_with_history(&hub, "lost");
        let mut events = hub.sessions.subscribe();
        finish_recovery(&hub, "lost", "fresh");
        assert!(
            hub.sessions.get("lost").is_none(),
            "left the Abandoned group"
        );
        assert_eq!(removals(&mut events), ["lost"]);
        let entry = history::read_one(&hub.dirs, "lost").expect("entry kept");
        assert!(entry.recovered_at.is_some(), "marked recovered");
        assert_eq!(entry.end, SessionEnd::TracerLost, "no second end written");
    }

    #[tokio::test]
    async fn dismissing_a_start_up_loss_records_stopped_by_user() {
        let (hub, _scratch) = spawnless_test_hub("dismiss-start-up-loss");
        crate::history::test_support::write_meta_for(&hub.dirs, "lost");
        let meta = crate::orphan::load_meta(&hub.dirs, "lost").expect("load meta");
        let ids = history::record_lost_at_start(&hub.dirs, std::slice::from_ref(&meta), Utc::now());
        assert_eq!(ids, vec!["lost".to_owned()]);
        let lost = history::read_one(&hub.dirs, "lost").expect("start-up entry");
        hub.sessions.insert_abandoned(&meta);
        dismiss_abandoned(&hub, "lost").expect("nothing holds it");
        assert!(hub.sessions.get("lost").is_none(), "dismissed");
        let entry = history::read_one(&hub.dirs, "lost").expect("entry kept");
        assert_eq!(entry.end, SessionEnd::StoppedByUser);
        assert_eq!(entry.ended_at, lost.ended_at, "the loss time is kept");
        assert_eq!(entry.recovered_at, None);
    }

    #[tokio::test]
    async fn resume_abandoned_marks_history_recovered() {
        let (hub, _scratch) = spawnless_test_hub("resume-marks-recovered");
        insert_abandoned_with_history(&hub, "lost");
        finish_resume(&hub, "lost", "fresh");
        assert!(hub.sessions.get("lost").is_none(), "placeholder removed");
        let entry = history::read_one(&hub.dirs, "lost").expect("entry kept");
        assert!(entry.recovered_at.is_some(), "a resume counts as recovery");
        assert_eq!(entry.end, SessionEnd::TracerLost);
    }

    #[tokio::test]
    async fn abandoned_resume_request_returns_the_records_busy_flag() {
        let (hub, scratch) = spawnless_test_hub("resume-busy-excluded");
        insert_abandoned_with_history(&hub, "lost");
        let target = SpawnTarget::Standalone {
            cwd: Some(scratch.path().to_string_lossy().into_owned()),
            add_dirs: Vec::new(),
        };
        let stored = protocol::SpawnConfig::from_request(&env_spawn(
            target,
            SessionMode::Interactive,
            Vec::new(),
            None,
        ));
        hub.sessions.update("lost", |rec| {
            rec.spawn_config = Some(stored);
            rec.busy_excluded = true;
        });
        let rec = hub.sessions.get("lost").expect("lost is registered");
        let (_request, busy_excluded) =
            abandoned_resume_request(&crate::sync::lock(&rec)).expect("lost can resume");
        assert!(busy_excluded, "the resumed session keeps the flag");
    }

    #[tokio::test]
    async fn resume_abandoned_keeps_a_deepseek_provider() {
        let (hub, scratch) = spawnless_test_hub("resume-deepseek");
        insert_abandoned_with_history(&hub, "lost");
        let target = SpawnTarget::Standalone {
            cwd: Some(scratch.path().to_string_lossy().into_owned()),
            add_dirs: Vec::new(),
        };
        let stored = protocol::SpawnConfig::from_request(&deepseek_spawn(
            target,
            SessionMode::Interactive,
            Vec::new(),
            None,
        ));
        hub.sessions
            .update("lost", |rec| rec.spawn_config = Some(stored));
        let rec = hub.sessions.get("lost").expect("lost is registered");
        let (request, _) =
            abandoned_resume_request(&crate::sync::lock(&rec)).expect("lost can resume");
        assert_eq!(
            request.agent.map(|selection| selection.options),
            Some(deepseek_options())
        );
    }

    /// `container`'s persisted session order.
    fn order_of(hub: &Hub, container: &str) -> Option<Vec<String>> {
        hub.state
            .with_persisted(|s| s.session_order.get(container).cloned())
    }

    /// `list` as owned ids.
    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    /// Record the session order `order` for `container`.
    fn seed_session_order(hub: &Hub, container: &str, order: &[&str]) {
        let order = ids(order);
        hub.state
            .mutate(|s| {
                s.session_order.insert(container.to_owned(), order);
            })
            .expect("seed the session order");
    }

    /// Give `id` the name and look the user chose for it.
    fn rename_and_recolour(hub: &Hub, id: &str) {
        hub.sessions.update(id, |rec| {
            rec.user_label = Some("mine".to_owned());
            rec.label = "mine".to_owned();
            rec.appearance.accent_color = Some("#38bdf8".to_owned());
        });
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong spawn fails the test loudly")]
    async fn resume_abandoned_continues_the_conversation() {
        let (_home_lock, home) = claude_home_scratch("resume-continues").await;
        let (hub, scratch) = spawnless_test_hub("resume-continues");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(
            &hub,
            "lost",
            standalone(&folder),
            Some(RECOVERY_CONVERSATION),
        );
        hub.sessions.update("lost", |rec| {
            rec.busy_excluded = true;
            rec.last_prompt = Some("first".to_owned());
        });
        let spawned = Spawned::default();

        resume_abandoned_with(&hub, "lost", recording_spawn(&spawned))
            .await
            .expect("the resume spawns");

        {
            let spawned = crate::sync::lock(&spawned);
            let [(request, busy_excluded)] = spawned.as_slice() else {
                panic!("expected one spawn, got {}", spawned.len());
            };
            assert_eq!(
                request.resume_conversation.as_deref(),
                Some(RECOVERY_CONVERSATION),
                "a manual Resume continues the session's own conversation"
            );
            assert!(
                request.initial_prompt.is_none(),
                "no prompt is replayed into a continued conversation"
            );
            assert!(*busy_excluded, "the resumed session keeps the flag");
        }
        assert!(hub.sessions.get("lost").is_none(), "placeholder removed");
        let entry = history::read_one(&hub.dirs, "lost").expect("entry kept");
        assert!(entry.recovered_at.is_some(), "a resume counts as recovery");
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong spawn fails the test loudly")]
    async fn resume_abandoned_without_a_transcript_replays_the_first_prompt() {
        let (_home_lock, _home) = claude_home_scratch("resume-no-transcript").await;
        let (hub, scratch) = spawnless_test_hub("resume-no-transcript");
        let folder = scratch.path().to_string_lossy().into_owned();
        insert_abandoned_claude(
            &hub,
            "lost",
            standalone(&folder),
            Some(RECOVERY_CONVERSATION),
        );
        hub.sessions
            .update("lost", |rec| rec.last_prompt = Some("first".to_owned()));
        let spawned = Spawned::default();

        resume_abandoned_with(&hub, "lost", recording_spawn(&spawned))
            .await
            .expect("the resume still spawns");

        let spawned = crate::sync::lock(&spawned);
        let [(request, _)] = spawned.as_slice() else {
            panic!("expected one spawn, got {}", spawned.len());
        };
        assert_eq!(
            request.resume_conversation, None,
            "a conversation with no transcript is not continued"
        );
        assert_eq!(
            request.initial_prompt.as_deref(),
            Some("first"),
            "the first prompt is replayed, as it was before"
        );
    }

    /// A `ResumeSession` of an abandoned session takes the abandoned
    /// resume, not a rerun, and a failure of it echoes the request id,
    /// which a `ResumeAbandoned` cannot carry.
    #[tokio::test]
    async fn resume_session_resumes_an_abandoned_session_with_its_request_id() {
        let (_home_lock, _home) = claude_home_scratch("resume-session-abandoned").await;
        let (hub, scratch) = spawnless_test_hub("resume-session-abandoned");
        let folder = scratch.path().to_string_lossy().into_owned();
        insert_abandoned_claude(&hub, "lost", standalone(&folder), None);

        let reply = dispatch_one(
            &hub,
            ClientMessage::ResumeSession {
                session_id: "lost".to_owned(),
                request_id: Some("req-5".to_owned()),
            },
        )
        .await;

        assert!(
            matches!(
                &reply,
                DaemonMessage::Error { request_id: Some(id), code: Some(code), .. }
                    if id == "req-5" && code == protocol::error_codes::RESUME_FAILED
            ),
            "the spawnless hub fails the abandoned resume: {reply:?}"
        );
        assert!(
            is_abandoned(&hub, "lost"),
            "a failed resume keeps the placeholder"
        );
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong spawn fails the test loudly")]
    async fn resume_abandoned_for_a_plain_shell_still_starts_fresh() {
        let (hub, scratch) = spawnless_test_hub("resume-plain-shell");
        let folder = scratch.path().to_string_lossy().into_owned();
        insert_abandoned_claude(&hub, "lost", standalone(&folder), None);
        hub.sessions.update("lost", |rec| {
            rec.mode = SessionMode::PlainShell;
            rec.last_prompt = Some("ls".to_owned());
        });
        let spawned = Spawned::default();

        resume_abandoned_with(&hub, "lost", recording_spawn(&spawned))
            .await
            .expect("a plain shell resumes too");

        let spawned = crate::sync::lock(&spawned);
        let [(request, _)] = spawned.as_slice() else {
            panic!("expected one spawn, got {}", spawned.len());
        };
        assert_eq!(
            request.resume_conversation, None,
            "a shell has no conversation"
        );
        assert_eq!(request.initial_prompt.as_deref(), Some("ls"));
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong spawn fails the test loudly")]
    async fn resume_abandoned_with_its_worktree_deleted_starts_fresh() {
        let (_home_lock, home) = claude_home_scratch("resume-worktree-gone").await;
        let (hub, scratch, _repo) = env_ref_repo_hub("resume-worktree-gone");
        let folder = scratch
            .path()
            .join("worktree")
            .to_string_lossy()
            .into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(&hub, "lost", worktree_target(), Some(RECOVERY_CONVERSATION));
        set_member(&hub, "lost", "wt/x", &folder);
        hub.sessions
            .update("lost", |rec| rec.last_prompt = Some("first".to_owned()));
        let spawned = Spawned::default();

        resume_abandoned_with(&hub, "lost", recording_spawn(&spawned))
            .await
            .expect("a Resume whose worktree is gone still spawns");

        let spawned = crate::sync::lock(&spawned);
        let [(request, _)] = spawned.as_slice() else {
            panic!("expected one spawn, got {}", spawned.len());
        };
        assert_eq!(
            request.resume_conversation, None,
            "a pinned folder that no longer exists is not pinned"
        );
        assert_eq!(
            request.initial_prompt.as_deref(),
            Some("first"),
            "the unpinned request, which recreates the worktree, as before"
        );
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong spawn fails the test loudly")]
    async fn resume_abandoned_whose_worktree_a_live_session_holds_uses_the_unpinned_request() {
        let (_home_lock, home) = claude_home_scratch("resume-worktree-in-use").await;
        let (hub, scratch, _repo) = env_ref_repo_hub("resume-worktree-in-use");
        let folder = scratch
            .path()
            .join("worktree")
            .to_string_lossy()
            .into_owned();
        std::fs::create_dir_all(&folder).expect("create the worktree folder");
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(&hub, "lost", worktree_target(), Some(RECOVERY_CONVERSATION));
        set_member(&hub, "lost", "wt/x", &folder);
        hub.sessions
            .update("lost", |rec| rec.last_prompt = Some("first".to_owned()));
        hub.sessions.insert(history::test_support::record(
            "live",
            SessionMode::Interactive,
        ));
        set_member(&hub, "live", "wt/x", &folder);
        let spawned = Spawned::default();

        resume_abandoned_with(&hub, "lost", recording_spawn(&spawned))
            .await
            .expect("a Resume of a held worktree still spawns");

        let spawned = crate::sync::lock(&spawned);
        let [(request, _)] = spawned.as_slice() else {
            panic!("expected one spawn, got {}", spawned.len());
        };
        assert_eq!(
            request.resume_conversation, None,
            "a worktree a live session holds is not pinned"
        );
        assert_eq!(
            request.initial_prompt.as_deref(),
            Some("first"),
            "the unpinned request, whose spawn refuses the held worktree, as before"
        );
    }

    #[tokio::test]
    async fn finish_resume_keeps_user_label_and_appearance() {
        let (hub, _scratch) = spawnless_test_hub("resume-keeps-identity");
        insert_abandoned_with_history(&hub, "lost");
        rename_and_recolour(&hub, "lost");
        hub.sessions.insert(idle_record("fresh"));

        finish_resume(&hub, "lost", "fresh");

        let rec = hub.sessions.get("fresh").expect("fresh is registered");
        let rec = crate::sync::lock(&rec);
        assert_eq!(
            rec.user_label.as_deref(),
            Some("mine"),
            "the resume keeps the name the user gave it"
        );
        assert_eq!(rec.label, "mine");
        assert_eq!(
            rec.appearance.accent_color.as_deref(),
            Some("#38bdf8"),
            "and the look"
        );
    }

    #[tokio::test]
    async fn finish_resume_leaves_the_default_label_when_the_old_had_no_rename() {
        let (hub, _scratch) = spawnless_test_hub("resume-default-label");
        insert_abandoned_with_history(&hub, "lost");
        hub.sessions.insert(idle_record("fresh"));

        finish_resume(&hub, "lost", "fresh");

        let rec = hub.sessions.get("fresh").expect("fresh is registered");
        let rec = crate::sync::lock(&rec);
        assert_eq!(rec.user_label, None, "there was no rename to keep");
        assert_eq!(
            rec.label, "fresh",
            "the resumed session's own default label"
        );
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong broadcast fails the test loudly")]
    async fn finish_resume_swaps_the_id_in_session_order() {
        let (hub, _scratch) = spawnless_test_hub("resume-keeps-place");
        insert_abandoned_with_history(&hub, "lost");
        seed_session_order(&hub, "r1", &["a", "lost", "b"]);
        seed_session_order(&hub, "r2", &["x", "y"]);
        let mut events = hub.state_events.subscribe();

        finish_resume(&hub, "lost", "fresh");

        assert_eq!(order_of(&hub, "r1"), Some(ids(&["a", "fresh", "b"])));
        assert_eq!(order_of(&hub, "r2"), Some(ids(&["x", "y"])));
        let reordered: Vec<StateEvent> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        let [
            StateEvent::SessionsReordered {
                container_id,
                ordered_ids,
            },
        ] = reordered.as_slice()
        else {
            panic!("expected one reorder, got {reordered:?}");
        };
        assert_eq!(container_id, "r1", "only the container that listed it");
        assert_eq!(ordered_ids, &["a", "fresh", "b"]);
    }

    #[tokio::test]
    async fn finish_recovery_keeps_user_label_and_appearance() {
        let (hub, _scratch) = spawnless_test_hub("recover-keeps-identity");
        insert_abandoned_with_history(&hub, "lost");
        rename_and_recolour(&hub, "lost");
        hub.sessions.insert(idle_record("fresh"));

        finish_recovery(&hub, "lost", "fresh");

        let rec = hub.sessions.get("fresh").expect("fresh is registered");
        let rec = crate::sync::lock(&rec);
        assert_eq!(
            rec.user_label.as_deref(),
            Some("mine"),
            "the recovery keeps the name the user gave it"
        );
        assert_eq!(rec.label, "mine");
        assert_eq!(
            rec.appearance.accent_color.as_deref(),
            Some("#38bdf8"),
            "and the look"
        );
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong broadcast fails the test loudly")]
    async fn finish_recovery_swaps_the_id_in_session_order() {
        let (hub, _scratch) = spawnless_test_hub("recover-keeps-place");
        insert_abandoned_with_history(&hub, "lost");
        seed_session_order(&hub, "r1", &["a", "lost", "b"]);
        seed_session_order(&hub, "r2", &["x", "y"]);
        let mut events = hub.state_events.subscribe();

        finish_recovery(&hub, "lost", "fresh");

        assert_eq!(order_of(&hub, "r1"), Some(ids(&["a", "fresh", "b"])));
        assert_eq!(order_of(&hub, "r2"), Some(ids(&["x", "y"])));
        let reordered: Vec<StateEvent> = std::iter::from_fn(|| events.try_recv().ok()).collect();
        let [
            StateEvent::SessionsReordered {
                container_id,
                ordered_ids,
            },
        ] = reordered.as_slice()
        else {
            panic!("expected one reorder, got {reordered:?}");
        };
        assert_eq!(container_id, "r1", "only the container that listed it");
        assert_eq!(ordered_ids, &["a", "fresh", "b"]);
    }

    #[tokio::test]
    async fn finish_recovery_from_history_only_leaves_the_fresh_record_alone() {
        let (hub, _scratch) = spawnless_test_hub("recover-history-only");
        write_history(&hub, "lost", SessionMode::Interactive, false);
        hub.sessions.insert(idle_record("fresh"));

        finish_recovery(&hub, "lost", "fresh");

        let rec = hub.sessions.get("fresh").expect("fresh is registered");
        let rec = crate::sync::lock(&rec);
        assert_eq!(rec.user_label, None, "a history entry holds no rename");
        assert_eq!(rec.label, "fresh", "so the fresh record's own label stands");
        assert!(
            rec.appearance.accent_color.is_none(),
            "and a history entry holds no look"
        );
    }

    /// The request `how` recovers `entry` with, resuming `conversation`,
    /// planned against an empty registry with every conversation present.
    fn planned_recovery(
        entry: &protocol::HistoryEntry,
        how: protocol::RecoverAs,
        conversation: Option<&str>,
    ) -> SpawnRequest {
        let item = protocol::RecoverItem {
            history_id: entry.session_id.clone(),
            conversation_id: conversation.map(str::to_owned),
            how,
        };
        let registered = history::Registered {
            repos: &[],
            workspaces: &[],
        };
        history::plan_recovery(
            entry,
            &item,
            &registered,
            agent_registry::plugin,
            |_, _, _| true,
        )
        .expect("the recovery plans")
        .request
    }

    #[test]
    fn the_recovery_pre_check_sees_the_provider_that_will_spawn() {
        let folder = r"D:\deepseek-proj";
        let mut rec = history::test_support::record("ds", SessionMode::Interactive);
        rec.members = vec![SessionMember {
            repo_id: String::new(),
            repo_name: String::new(),
            branch: "main".to_owned(),
            worktree_path: folder.to_owned(),
            start_sha: None,
        }];
        let anthropic = history::entry_from_record(&rec, SessionEnd::TracerLost, Utc::now());
        let mut recorded = anthropic.clone();
        recorded.spawn_config = Some(protocol::SpawnConfig::from_request(&deepseek_spawn(
            SpawnTarget::Standalone {
                cwd: Some(folder.to_owned()),
                add_dirs: Vec::new(),
            },
            SessionMode::Interactive,
            Vec::new(),
            None,
        )));
        let mut imported = anthropic.clone();
        imported.options = Some(deepseek_options());
        let register = protocol::RecoverAs::RegisterRepoThenAgent {
            path: folder.to_owned(),
        };
        for entry in [&recorded, &imported] {
            for how in [protocol::RecoverAs::Agent, register.clone()] {
                let request = planned_recovery(entry, how.clone(), Some(RECOVERY_CONVERSATION));
                let failure = check_spawn_request_with(&request, |_| None)
                    .expect_err("a DeepSeek recovery needs the key");
                assert_eq!(
                    failure.title, "Couldn't start the DeepSeek session",
                    "{how:?}"
                );
                assert!(
                    check_spawn_request_with(&request, deepseek_key).is_ok(),
                    "{how:?}"
                );
            }
        }
        // A shell recovery spawns a plain shell with no provider, so it needs
        // no key.
        for conversation in [Some(RECOVERY_CONVERSATION), None] {
            let how = if conversation.is_some() {
                protocol::RecoverAs::ShellResume
            } else {
                protocol::RecoverAs::Shell
            };
            let shell = planned_recovery(&anthropic, how, conversation);
            assert_eq!(shell.mode, SessionMode::PlainShell);
            assert!(
                check_spawn_request_with(&shell, |_| None).is_ok(),
                "{conversation:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_end_path_writes_the_busy_flag_into_the_history_entry() {
        let (hub, _scratch) = spawnless_test_hub("recover-busy-excluded");
        let mut rec = history::test_support::record("s1", SessionMode::Interactive);
        rec.busy_excluded = true;
        hub.sessions.insert(rec);
        record_end(&hub, "s1", SessionEnd::TracerLost);
        let entry = history::test_support::wait_for_entry(&hub.dirs, "s1").await;
        assert!(
            entry.busy_excluded,
            "the end path writes the flag recovery reads"
        );
    }

    #[test]
    fn recovery_takes_the_busy_flag_from_a_still_abandoned_session_else_the_entry() {
        let mut entry = history::entry_from_record(
            &history::test_support::record("lost", SessionMode::Interactive),
            SessionEnd::TracerLost,
            Utc::now(),
        );
        entry.busy_excluded = true;
        let mut abandoned = history::test_support::record("lost", SessionMode::Interactive);
        abandoned.is_abandoned = true;
        assert!(
            !recovery_busy_excluded(Some(&abandoned), &entry),
            "a toggle on the abandoned leaf after the entry was written wins"
        );
        abandoned.busy_excluded = true;
        entry.busy_excluded = false;
        assert!(recovery_busy_excluded(Some(&abandoned), &entry));

        let mut live = history::test_support::record("lost", SessionMode::Interactive);
        live.busy_excluded = true;
        assert!(
            !recovery_busy_excluded(Some(&live), &entry),
            "a session that is not abandoned is not the one being recovered"
        );
        entry.busy_excluded = true;
        assert!(
            recovery_busy_excluded(None, &entry),
            "with no session left, the entry's flag"
        );
    }

    #[tokio::test]
    async fn recovering_abandoned_entry_rebinds_its_panes() {
        let (hub, _scratch) = spawnless_test_hub("recover-rebinds");
        insert_abandoned_with_history(&hub, "lost");
        seed_pane_layout(&hub, "lost");
        finish_recovery(&hub, "lost", "fresh");
        assert_eq!(
            shown_panes(&hub),
            [Some("fresh".to_owned())],
            "the pane follows"
        );
    }

    /// Store a client layout whose one tab shows `session_id` in its pane.
    fn seed_pane_layout(hub: &Hub, session_id: &str) {
        let tab = crate::tabs::make_tab(
            None,
            crate::tabs::PaneBinding::session(Some(session_id.to_owned()), None),
            &[],
        );
        hub.state
            .mutate_all_layouts(|layouts| {
                layouts.insert(
                    "client".to_owned(),
                    crate::state::ClientLayout {
                        name: None,
                        tabs: vec![tab],
                    },
                );
            })
            .expect("seed a layout");
    }

    /// The session each tab of the layout [`seed_pane_layout`] stored shows.
    fn shown_panes(hub: &Hub) -> Vec<Option<String>> {
        hub.state
            .mutate_all_layouts(|layouts| {
                layouts["client"]
                    .tabs
                    .iter()
                    .filter_map(|tab| match &tab.content {
                        protocol::TabContent::Grid {
                            grid: protocol::GridNode::Pane { session_id, .. },
                        } => Some(session_id.clone()),
                        _ => None,
                    })
                    .collect()
            })
            .expect("read the layout")
    }

    /// The sessions removed in `events`, in order.
    fn removals(events: &mut broadcast::Receiver<SessionEvent>) -> Vec<String> {
        std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                SessionEvent::Removed(id) => Some(id),
                _ => None,
            })
            .collect()
    }

    /// The lineage of each snapshot of `fresh` in `events`, in order.
    fn lineages_of_fresh(events: &mut broadcast::Receiver<SessionEvent>) -> Vec<Vec<String>> {
        std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                SessionEvent::Updated(snapshot, _) if snapshot.id == "fresh" => {
                    Some(snapshot.resumed_from)
                }
                _ => None,
            })
            .collect()
    }

    /// A stand-in for `spawn_session` that registers the new session `fresh`
    /// with the lineage its extras carry, as a real spawn does.
    fn lineage_spawn(
        hub: &Hub,
    ) -> impl Fn(SpawnRequest, bool, SpawnExtras) -> std::future::Ready<anyhow::Result<String>>
    {
        let hub = hub.clone();
        move |_req, _busy_excluded, extras| {
            let mut fresh = idle_record("fresh");
            fresh.resumed_from = extras.resumed_from;
            hub.sessions.insert(fresh);
            std::future::ready(Ok("fresh".to_owned()))
        }
    }

    #[tokio::test]
    async fn resume_stamps_the_lineage_on_every_snapshot() {
        let (_home_lock, home) = claude_home_scratch("resume-lineage").await;
        let (hub, scratch) = spawnless_test_hub("resume-lineage");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(
            &hub,
            "lost",
            standalone(&folder),
            Some(RECOVERY_CONVERSATION),
        );
        hub.sessions
            .update("lost", |rec| rec.resumed_from = ids(&["older"]));
        let mut events = hub.sessions.subscribe();

        resume_abandoned_with(&hub, "lost", lineage_spawn(&hub))
            .await
            .expect("the resume spawns");

        let lineages = lineages_of_fresh(&mut events);
        assert!(lineages.len() >= 2, "born, then renamed: {lineages:?}");
        for lineage in lineages {
            assert_eq!(lineage, ids(&["older", "lost"]));
        }
    }

    #[tokio::test]
    async fn auto_resume_stamps_the_lineage() {
        let (_home_lock, home) = claude_home_scratch("auto-resume-lineage").await;
        let (hub, scratch) = spawnless_test_hub("auto-resume-lineage");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(
            &hub,
            "lost",
            standalone(&folder),
            Some(RECOVERY_CONVERSATION),
        );
        let mut events = hub.sessions.subscribe();
        let in_flight = ResumeInFlight::start(&hub.resume_in_flight);

        let counts = auto_resume_with(
            &hub,
            vec!["lost".to_owned()],
            lineage_spawn(&hub),
            in_flight,
        )
        .await;

        assert_eq!(counts, (1, 0));
        let lineages = lineages_of_fresh(&mut events);
        assert!(!lineages.is_empty(), "fresh was published");
        for lineage in lineages {
            assert_eq!(lineage, ids(&["lost"]));
        }
    }

    /// The lineage the session recovered from history entry `shell` is born
    /// with, `live` being the record still there under that id, if any.
    async fn recovered_lineage(tag: &str, live: Option<bool>) -> Vec<String> {
        let (hub, _scratch) = spawnless_test_hub(tag);
        write_history(&hub, "shell", SessionMode::PlainShell, false);
        if let Some(is_abandoned) = live {
            let mut rec = history::test_support::record("shell", SessionMode::PlainShell);
            rec.is_abandoned = is_abandoned;
            hub.sessions.insert(rec);
        }
        let item = protocol::RecoverItem {
            history_id: "shell".to_owned(),
            conversation_id: None,
            how: protocol::RecoverAs::Shell,
        };
        let (out_tx, _out_rx) = mpsc::unbounded_channel();
        let new_id = recover_one_with(&hub, &item, &out_tx, lineage_spawn(&hub))
            .await
            .expect("the recovery spawns");
        snapshot_of(&hub, &new_id).resumed_from
    }

    #[tokio::test]
    async fn recover_stamps_the_lineage_only_while_the_old_session_is_abandoned() {
        assert_eq!(
            recovered_lineage("recover-lineage-abandoned", Some(true)).await,
            ids(&["shell"])
        );
        assert!(
            recovered_lineage("recover-lineage-live", Some(false))
                .await
                .is_empty(),
            "a live record of that id is not replaced"
        );
        assert!(
            recovered_lineage("recover-lineage-history", None)
                .await
                .is_empty(),
            "a history entry alone leaves nothing to replace"
        );
    }

    /// The start sha of the session that replaces one whose member, in a git
    /// repo, started at commit A, after a commit B: replaced from the live
    /// abandoned record (`via_history` false) or recovered from its history
    /// entry alone. The stand-in spawn stamps its member as a spawn does.
    async fn respawned_start_sha(tag: &str, via_history: bool) -> (Option<String>, String) {
        let (hub, scratch) = spawnless_test_hub(tag);
        let repo = scratch.path().join("repo");
        std::fs::create_dir_all(&repo).expect("create the repo folder");
        git_init(&repo);
        git_ok(&repo, &["commit", "--allow-empty", "-m", "A"]);
        let start = git_ok(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
        let folder = repo.to_string_lossy().into_owned();
        let member = SessionMember {
            repo_id: "r1".to_owned(),
            repo_name: "repo".to_owned(),
            branch: "main".to_owned(),
            worktree_path: folder.clone(),
            start_sha: Some(start.clone()),
        };
        if via_history {
            let mut record = history::test_support::record("lost", SessionMode::PlainShell);
            record.members = vec![member];
            let entry = history::entry_from_record(&record, SessionEnd::TracerLost, Utc::now());
            history::write_if_absent(&hub.dirs, &entry).expect("write history entry");
        } else {
            insert_abandoned_claude(&hub, "lost", standalone(&folder), None);
            hub.sessions.update("lost", |rec| {
                rec.mode = SessionMode::PlainShell;
                rec.members = vec![member];
            });
        }
        git_ok(&repo, &["commit", "--allow-empty", "-m", "B"]);
        let spawn = |_req: SpawnRequest, _busy_excluded: bool, extras: SpawnExtras| {
            let hub = hub.clone();
            let folder = folder.clone();
            async move {
                let mut fresh = idle_record("fresh");
                fresh.members = vec![SessionMember {
                    repo_id: "r1".to_owned(),
                    repo_name: "repo".to_owned(),
                    branch: "main".to_owned(),
                    start_sha: crate::server::spawn::member_start_sha(
                        &extras.start_shas,
                        "r1",
                        Path::new(&folder),
                    )
                    .await,
                    worktree_path: folder,
                }];
                hub.sessions.insert(fresh);
                Ok("fresh".to_owned())
            }
        };
        if via_history {
            let item = protocol::RecoverItem {
                history_id: "lost".to_owned(),
                conversation_id: None,
                how: protocol::RecoverAs::Shell,
            };
            let (out_tx, _out_rx) = mpsc::unbounded_channel();
            recover_one_with(&hub, &item, &out_tx, spawn)
                .await
                .expect("the recovery spawns");
        } else {
            resume_abandoned_with(&hub, "lost", spawn)
                .await
                .expect("the resume spawns");
        }
        (
            snapshot_of(&hub, "fresh").members[0].start_sha.clone(),
            start,
        )
    }

    #[tokio::test]
    async fn a_respawn_keeps_the_start_sha() {
        let (resumed, start) = respawned_start_sha("respawn-start-sha", false).await;
        assert_eq!(resumed.as_deref(), Some(start.as_str()), "a resume keeps A");
        let (recovered, start) = respawned_start_sha("recover-start-sha", true).await;
        assert_eq!(
            recovered.as_deref(),
            Some(start.as_str()),
            "a recovery keeps A"
        );
    }

    #[test]
    fn a_chain_of_resumes_keeps_the_newest_eight_oldest_first() {
        let mut lineage = Vec::new();
        for n in 0..10 {
            let mut rec = history::test_support::record(&format!("s{n}"), SessionMode::Interactive);
            rec.resumed_from = lineage;
            lineage = lineage_of(&rec);
        }
        assert_eq!(
            lineage,
            ids(&["s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9"])
        );
    }

    #[tokio::test]
    async fn discard_abandoned_sends_nothing_on_the_requesters_channel() {
        let (hub, _scratch) = spawnless_test_hub("discard-no-send");
        insert_abandoned_with_history(&hub, "lost");
        let mut events = hub.sessions.subscribe();

        let sent = dispatch_all(
            &hub,
            ClientMessage::DiscardAbandoned {
                session_id: "lost".to_owned(),
            },
        )
        .await;

        assert!(sent.is_empty(), "{sent:?}");
        assert_eq!(
            removals(&mut events),
            ["lost"],
            "the registry tells everyone"
        );
    }

    #[tokio::test]
    async fn the_new_session_is_published_before_the_old_one_is_removed() {
        let (_home_lock, home) = claude_home_scratch("resume-order").await;
        let (hub, scratch) = spawnless_test_hub("resume-order");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(
            &hub,
            "lost",
            standalone(&folder),
            Some(RECOVERY_CONVERSATION),
        );
        let mut events = hub.sessions.subscribe();

        resume_abandoned_with(&hub, "lost", lineage_spawn(&hub))
            .await
            .expect("the resume spawns");

        let order: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                SessionEvent::Updated(snapshot, _) if snapshot.id == "fresh" => Some("fresh"),
                SessionEvent::Removed(id) if id == "lost" => Some("removed"),
                _ => None,
            })
            .collect();
        assert_eq!(order.first(), Some(&"fresh"), "{order:?}");
        assert_eq!(order.last(), Some(&"removed"), "{order:?}");
        assert_eq!(
            order.iter().filter(|step| **step == "removed").count(),
            1,
            "{order:?}"
        );
    }

    /// What a test's stand-in for `spawn_session` was asked to start.
    type Spawned = Arc<Mutex<Vec<(SpawnRequest, bool)>>>;

    /// A stand-in for `spawn_session` that records each request in `spawned`
    /// and reports a new session `fresh`.
    fn recording_spawn(
        spawned: &Spawned,
    ) -> impl Fn(SpawnRequest, bool, SpawnExtras) -> std::future::Ready<anyhow::Result<String>>
    {
        let spawned = Arc::clone(spawned);
        move |req, busy_excluded, _extras| {
            crate::sync::lock(&spawned).push((req, busy_excluded));
            std::future::ready(Ok("fresh".to_owned()))
        }
    }

    /// A stand-in for `spawn_session` that records each request in `spawned`,
    /// registers the new session `fresh` as a real spawn does, so the
    /// resume's own updates reach it, and reports its id.
    fn recording_spawn_registering(
        hub: &Hub,
        spawned: &Spawned,
    ) -> impl Fn(SpawnRequest, bool, SpawnExtras) -> std::future::Ready<anyhow::Result<String>>
    {
        let spawned = Arc::clone(spawned);
        let hub = hub.clone();
        move |req, busy_excluded, _extras| {
            crate::sync::lock(&spawned).push((req, busy_excluded));
            hub.sessions.insert(idle_record("fresh"));
            std::future::ready(Ok("fresh".to_owned()))
        }
    }

    /// Auto-resume `ids` with [`recording_spawn`] recording into `spawned`.
    async fn auto_resume_recording(hub: &Hub, ids: &[&str], spawned: &Spawned) -> (usize, usize) {
        let ids = ids.iter().map(|id| (*id).to_owned()).collect();
        let in_flight = ResumeInFlight::start(&hub.resume_in_flight);
        auto_resume_with(hub, ids, recording_spawn(spawned), in_flight).await
    }

    /// An in-place target on `branch` in registered repo `r1`.
    fn in_place(branch: &str) -> SpawnTarget {
        SpawnTarget::Single {
            repo_id: "r1".to_owned(),
            branch_name: branch.to_owned(),
            base_branch: None,
            use_worktree: false,
            checkout_strategy: None,
            worktree_reuse: protocol::WorktreeReusePolicy::Reuse,
            existing_worktree: None,
        }
    }

    /// A worktree target on `wt/x` in repo `r1`.
    fn worktree_target() -> SpawnTarget {
        SpawnTarget::Single {
            repo_id: "r1".to_owned(),
            branch_name: "wt/x".to_owned(),
            base_branch: None,
            use_worktree: true,
            checkout_strategy: None,
            worktree_reuse: protocol::WorktreeReusePolicy::Reuse,
            existing_worktree: None,
        }
    }

    /// `id` ran as repo `r1`'s member on `branch` in `folder`.
    fn set_member(hub: &Hub, id: &str, branch: &str, folder: &str) {
        hub.sessions.update(id, |rec| {
            rec.members = vec![SessionMember {
                repo_id: "r1".to_owned(),
                repo_name: "r1".to_owned(),
                branch: branch.to_owned(),
                worktree_path: folder.to_owned(),
                start_sha: None,
            }];
        });
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong spawn fails the test loudly")]
    async fn auto_resume_skips_in_place_target_on_another_branch() {
        let (_home_lock, home) = claude_home_scratch("auto-resume-in-place").await;
        let (hub, _scratch, repo) = env_ref_repo_hub("auto-resume-in-place");
        let folder = repo.to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(
            &hub,
            "elsewhere",
            in_place("feature"),
            Some(RECOVERY_CONVERSATION),
        );
        set_member(&hub, "elsewhere", "feature", &folder);
        insert_abandoned_claude(&hub, "here", in_place("main"), Some(RECOVERY_CONVERSATION));
        set_member(&hub, "here", "main", &folder);
        let spawned = Spawned::default();

        let counts = auto_resume_recording(&hub, &["elsewhere", "here"], &spawned).await;

        assert_eq!(counts, (1, 1));
        let spawned = crate::sync::lock(&spawned);
        let [(request, _)] = spawned.as_slice() else {
            panic!("expected one spawn, got {}", spawned.len());
        };
        assert!(
            matches!(&request.target, SpawnTarget::Single { branch_name, .. } if branch_name == "main"),
            "only the checkout already on its branch resumes: {:?}",
            request.target
        );
        assert!(is_abandoned(&hub, "elsewhere"), "no unattended checkout");
    }

    #[tokio::test]
    async fn auto_resume_skips_a_worktree_in_use() {
        let (_home_lock, home) = claude_home_scratch("auto-resume-in-use").await;
        let (hub, scratch, _repo) = env_ref_repo_hub("auto-resume-in-use");
        let folder = scratch
            .path()
            .join("worktree")
            .to_string_lossy()
            .into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(&hub, "lost", worktree_target(), Some(RECOVERY_CONVERSATION));
        set_member(&hub, "lost", "wt/x", &folder);
        hub.sessions.insert(history::test_support::record(
            "live",
            SessionMode::Interactive,
        ));
        set_member(&hub, "live", "wt/x", &folder);
        let spawned = Spawned::default();

        let counts = auto_resume_recording(&hub, &["lost"], &spawned).await;

        assert_eq!(counts, (0, 1));
        assert!(
            crate::sync::lock(&spawned).is_empty(),
            "nothing was spawned"
        );
        assert!(is_abandoned(&hub, "lost"), "it stays abandoned");
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "the stand-in spawn panics on purpose")]
    async fn resume_in_flight_clears_when_the_task_panics() {
        let (_home_lock, home) = claude_home_scratch("auto-resume-panics").await;
        let (hub, scratch) = spawnless_test_hub("auto-resume-panics");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(
            &hub,
            "lost",
            standalone(&folder),
            Some(RECOVERY_CONVERSATION),
        );
        let in_flight = ResumeInFlight::start(&hub.resume_in_flight);
        let task_hub = hub.clone();
        let panicking = |_req: SpawnRequest,
                         _busy_excluded: bool,
                         _extras: SpawnExtras|
         -> std::future::Ready<anyhow::Result<String>> {
            panic!("the spawn panics")
        };

        let joined = tokio::spawn(async move {
            auto_resume_with(&task_hub, vec!["lost".to_owned()], panicking, in_flight).await
        })
        .await;

        assert!(joined.is_err(), "the task panicked");
        assert!(
            !hub.resume_in_flight.load(Ordering::SeqCst),
            "the hold-off ends"
        );
    }

    #[tokio::test]
    async fn auto_resume_counts_a_vanished_record_as_neither() {
        let (hub, _scratch) = spawnless_test_hub("auto-resume-vanished");
        let spawned = Spawned::default();

        let counts = auto_resume_recording(&hub, &["gone"], &spawned).await;

        assert_eq!(counts, (0, 0), "a session already handled is not left");
        assert!(
            crate::sync::lock(&spawned).is_empty(),
            "nothing was spawned"
        );
    }

    #[tokio::test]
    async fn dismiss_refused_while_auto_resume_holds_the_claim() {
        let (hub, _scratch) = spawnless_test_hub("dismiss-claimed");
        insert_abandoned_with_history(&hub, "lost");
        let _held = hub.recovering.claim("lost").expect("auto-resume claims it");
        let mut events = hub.sessions.subscribe();

        let err = dismiss_abandoned(&hub, "lost").expect_err("the Dismiss is refused");

        assert_eq!(err.to_string(), "This session is being resumed.");
        assert!(is_abandoned(&hub, "lost"), "nothing was discarded");
        assert!(removals(&mut events).is_empty(), "no removal was sent");
        let entry = history::read_one(&hub.dirs, "lost").expect("entry kept");
        assert_eq!(entry.end, SessionEnd::TracerLost, "no stop was recorded");
    }

    fn standalone(folder: &str) -> SpawnTarget {
        SpawnTarget::Standalone {
            cwd: Some(folder.to_owned()),
            add_dirs: Vec::new(),
        }
    }

    /// Insert `id` as an abandoned interactive Claude session started from
    /// `target`, with conversation `conversation` and an unrecovered
    /// `TracerLost` entry, as a reboot leaves it.
    fn insert_abandoned_claude(
        hub: &Hub,
        id: &str,
        target: SpawnTarget,
        conversation: Option<&str>,
    ) {
        insert_abandoned_with_history(hub, id);
        let stored = protocol::SpawnConfig::from_request(&env_spawn(
            target,
            SessionMode::Interactive,
            Vec::new(),
            None,
        ));
        hub.sessions.update(id, |rec| {
            rec.agent = agent_registry::default_agent();
            rec.spawn_config = Some(stored);
            rec.conversation_id = conversation.map(str::to_owned);
        });
    }

    fn is_abandoned(hub: &Hub, id: &str) -> bool {
        hub.sessions
            .get(id)
            .is_some_and(|rec| crate::sync::lock(&rec).is_abandoned)
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong spawn fails the test loudly")]
    async fn auto_resume_continues_conversation_and_rebinds_panes() {
        let (_home_lock, home) = claude_home_scratch("auto-resume-continues").await;
        let (hub, scratch) = spawnless_test_hub("auto-resume-continues");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(
            &hub,
            "lost",
            standalone(&folder),
            Some(RECOVERY_CONVERSATION),
        );
        hub.sessions.update("lost", |rec| rec.busy_excluded = true);
        seed_pane_layout(&hub, "lost");
        let spawned = Spawned::default();

        let counts = auto_resume_recording(&hub, &["lost"], &spawned).await;

        assert_eq!(counts, (1, 0));
        {
            let spawned = crate::sync::lock(&spawned);
            let [(request, busy_excluded)] = spawned.as_slice() else {
                panic!("expected one spawn, got {}", spawned.len());
            };
            assert_eq!(
                request.resume_conversation.as_deref(),
                Some(RECOVERY_CONVERSATION),
                "the session's own conversation continues"
            );
            assert!(*busy_excluded, "the resumed session keeps the flag");
        }
        assert_eq!(
            shown_panes(&hub),
            [Some("fresh".to_owned())],
            "the pane follows"
        );
        assert!(hub.sessions.get("lost").is_none(), "placeholder removed");
        let entry = history::read_one(&hub.dirs, "lost").expect("entry kept");
        assert!(entry.recovered_at.is_some(), "marked recovered");
        assert_eq!(*crate::sync::lock(&hub.start_resume), Some((1, 0)));
        assert!(
            !hub.resume_in_flight.load(Ordering::SeqCst),
            "the hold-off ends"
        );
    }

    /// A session whose exit the daemon sees while the host shuts down keeps
    /// its sidecar with no entry, so the next start records it lost and
    /// auto-resumes it.
    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong spawn fails the test loudly")]
    async fn a_session_ended_during_host_shutdown_is_auto_resumed_at_next_start() {
        let (_home_lock, home) = claude_home_scratch("shutdown-auto-resume").await;
        let (hub, scratch) = spawnless_test_hub("shutdown-auto-resume");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);

        let (pty, _exit_tx) = crate::history::test_support::fake_pty();
        let mut rec = crate::history::test_support::record("lost", SessionMode::Interactive);
        rec.spawn_config = Some(protocol::SpawnConfig::from_request(&env_spawn(
            standalone(&folder),
            SessionMode::Interactive,
            Vec::new(),
            None,
        )));
        rec.conversation_id = Some(RECOVERY_CONVERSATION.to_owned());
        crate::history::test_support::insert_live(&hub.sessions, &hub.dirs, rec, &pty);
        crate::history::test_support::write_meta_for(&hub.dirs, "lost");

        crate::session::handle_exit_with(
            &hub.sessions,
            "lost",
            crate::pty::PtyExit::TracerLost,
            Some(&hub.dirs),
            true,
        );
        assert!(
            history::read_one(&hub.dirs, "lost").is_none(),
            "the exit itself writes no entry"
        );

        let meta = crate::orphan::load_meta(&hub.dirs, "lost").expect("the sidecar is kept");
        let ids = history::record_lost_at_start(&hub.dirs, std::slice::from_ref(&meta), Utc::now());
        assert_eq!(ids, ["lost"], "the next start records it lost");

        let spawned = Spawned::default();
        let counts = auto_resume_recording(&hub, &["lost"], &spawned).await;

        assert_eq!(counts, (1, 0), "the lost session is resumed");
        let spawned = crate::sync::lock(&spawned);
        let [(request, _)] = spawned.as_slice() else {
            panic!("expected one spawn, got {}", spawned.len());
        };
        assert_eq!(
            request.resume_conversation.as_deref(),
            Some(RECOVERY_CONVERSATION),
            "its own conversation continues"
        );
    }

    /// A shell that handles the logoff and exits with a code of its own is
    /// still a session lost to the shutdown: its sidecar says so, so the
    /// next start records it lost and resumes it whatever its tracer log
    /// ends with.
    #[tokio::test]
    async fn a_shutdown_exit_with_code_zero_is_auto_resumed_at_next_start() {
        let (_home_lock, home) = claude_home_scratch("shutdown-code-zero").await;
        let (hub, scratch) = spawnless_test_hub("shutdown-code-zero");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);

        let (pty, _exit_tx) = crate::history::test_support::fake_pty();
        let mut rec = crate::history::test_support::record("lost", SessionMode::Interactive);
        rec.spawn_config = Some(protocol::SpawnConfig::from_request(&env_spawn(
            standalone(&folder),
            SessionMode::Interactive,
            Vec::new(),
            None,
        )));
        rec.conversation_id = Some(RECOVERY_CONVERSATION.to_owned());
        crate::history::test_support::insert_live(&hub.sessions, &hub.dirs, rec, &pty);
        crate::history::test_support::write_meta_for(&hub.dirs, "lost");
        write_tracer_exit(&hub.dirs, "lost", 0);

        crate::session::handle_exit_with(
            &hub.sessions,
            "lost",
            crate::pty::PtyExit::Code(0),
            Some(&hub.dirs),
            true,
        );

        let meta = crate::orphan::load_meta(&hub.dirs, "lost").expect("the sidecar is kept");
        assert!(
            meta.ended_during_host_shutdown,
            "the kept sidecar says the host shut down"
        );
        let ids = history::record_lost_at_start(&hub.dirs, std::slice::from_ref(&meta), Utc::now());
        assert_eq!(
            ids,
            ["lost"],
            "the exit code in the tracer log does not make it a true end"
        );
        let entry = history::read_one(&hub.dirs, "lost").expect("entry written at start");
        assert_eq!(entry.end, SessionEnd::TracerLost);
        assert!(!entry.end_time_known, "the loss has no known end time");

        let spawned = Spawned::default();
        let counts = auto_resume_recording(&hub, &["lost"], &spawned).await;

        assert_eq!(counts, (1, 0), "the lost session is resumed");
    }

    /// A tracer log for `id` whose child exited with `code`, as the tracer
    /// writes it.
    fn write_tracer_exit(dirs: &Dirs, id: &str, code: i32) {
        let at = Utc::now().format("%Y-%m-%dT%H:%M:%S%.6fZ");
        let log = format!(
            "{at}  INFO rt_tracer: rt-tracer starting session_id={id} cwd=D:\\ cols=120 rows=32 argc=2\n\
             {at}  INFO rt_tracer::supervisor: supervisor: child exited; shutting down exit_code={code}\n"
        );
        let logs = dirs.config.join("logs");
        std::fs::create_dir_all(&logs).expect("create logs dir");
        std::fs::write(logs.join(format!("tracer-{id}.log")), log).expect("write tracer log");
    }

    #[tokio::test]
    async fn the_resume_broadcasts_its_report_when_it_finishes() {
        let (_home_lock, home) = claude_home_scratch("resume-report-broadcast").await;
        let (hub, scratch) = spawnless_test_hub("resume-report-broadcast");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(
            &hub,
            "lost",
            standalone(&folder),
            Some(RECOVERY_CONVERSATION),
        );
        let mut events = hub.state_events.subscribe();
        let spawned = Spawned::default();

        let counts = auto_resume_recording(&hub, &["lost"], &spawned).await;

        assert_eq!(counts, (1, 0));
        let reports: Vec<(u32, u32)> = std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                StateEvent::ResumeReport {
                    resumed,
                    left_in_recover,
                } => Some((resumed, left_in_recover)),
                _ => None,
            })
            .collect();
        assert_eq!(
            reports,
            [(1, 0)],
            "a client connected while the resume ran hears how it went"
        );
    }

    #[tokio::test]
    async fn auto_resume_keeps_name_look_and_place() {
        let (_home_lock, home) = claude_home_scratch("auto-resume-keeps-identity").await;
        let (hub, scratch) = spawnless_test_hub("auto-resume-keeps-identity");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(
            &hub,
            "lost",
            standalone(&folder),
            Some(RECOVERY_CONVERSATION),
        );
        rename_and_recolour(&hub, "lost");
        seed_session_order(&hub, "r1", &["a", "lost"]);
        let spawned = Spawned::default();
        let in_flight = ResumeInFlight::start(&hub.resume_in_flight);

        let counts = auto_resume_with(
            &hub,
            vec!["lost".to_owned()],
            recording_spawn_registering(&hub, &spawned),
            in_flight,
        )
        .await;

        assert_eq!(counts, (1, 0));
        let rec = hub.sessions.get("fresh").expect("fresh is registered");
        let rec = crate::sync::lock(&rec);
        assert_eq!(
            rec.user_label.as_deref(),
            Some("mine"),
            "auto-resume keeps the name the user gave it"
        );
        assert_eq!(rec.appearance.accent_color.as_deref(), Some("#38bdf8"));
        drop(rec);
        assert_eq!(
            order_of(&hub, "r1"),
            Some(ids(&["a", "fresh"])),
            "and its sidebar place"
        );
    }

    #[tokio::test]
    async fn auto_resume_skips_plain_shell_and_missing_transcript() {
        let (_home_lock, home) = claude_home_scratch("auto-resume-skips").await;
        let (hub, scratch) = spawnless_test_hub("auto-resume-skips");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(
            &hub,
            "shell",
            standalone(&folder),
            Some(RECOVERY_CONVERSATION),
        );
        hub.sessions
            .update("shell", |rec| rec.mode = SessionMode::PlainShell);
        let unwritten = "11111111-2222-3333-4444-555555555555";
        insert_abandoned_claude(&hub, "fresh-claude", standalone(&folder), Some(unwritten));
        let spawned = Spawned::default();

        let counts = auto_resume_recording(&hub, &["shell", "fresh-claude"], &spawned).await;

        assert_eq!(counts, (0, 2));
        assert!(
            crate::sync::lock(&spawned).is_empty(),
            "nothing was spawned"
        );
        for id in ["shell", "fresh-claude"] {
            assert!(is_abandoned(&hub, id), "{id} stays abandoned");
            let entry = history::read_one(&hub.dirs, id).expect("entry kept");
            assert_eq!(entry.recovered_at, None, "{id} stays in Recover");
            assert!(
                hub.recovering.claim(id).is_some(),
                "{id}'s claim was released"
            );
        }
    }

    #[tokio::test]
    async fn auto_resume_skips_worktree_target_that_cannot_be_pinned() {
        let (_home_lock, home) = claude_home_scratch("auto-resume-unpinned").await;
        let (hub, scratch) = spawnless_test_hub("auto-resume-unpinned");
        let folder = scratch
            .path()
            .join("worktree")
            .to_string_lossy()
            .into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        let unregistered_repo = SpawnTarget::Single {
            repo_id: "r1".to_owned(),
            branch_name: "wt/x".to_owned(),
            base_branch: None,
            use_worktree: true,
            checkout_strategy: None,
            worktree_reuse: protocol::WorktreeReusePolicy::Reuse,
            existing_worktree: None,
        };
        insert_abandoned_claude(&hub, "lost", unregistered_repo, Some(RECOVERY_CONVERSATION));
        hub.sessions.update("lost", |rec| {
            rec.members = vec![SessionMember {
                repo_id: "r1".to_owned(),
                repo_name: "r1".to_owned(),
                branch: "wt/x".to_owned(),
                worktree_path: folder.clone(),
                start_sha: None,
            }];
        });
        let spawned = Spawned::default();

        let counts = auto_resume_recording(&hub, &["lost"], &spawned).await;

        assert_eq!(counts, (0, 1));
        assert!(
            crate::sync::lock(&spawned).is_empty(),
            "nothing was spawned"
        );
        assert!(is_abandoned(&hub, "lost"), "it stays abandoned");
    }

    #[tokio::test]
    async fn auto_resume_holds_claim_against_user_resume() {
        let (_home_lock, home) = claude_home_scratch("auto-resume-claimed").await;
        let (hub, scratch) = spawnless_test_hub("auto-resume-claimed");
        let folder = scratch.path().to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        insert_abandoned_claude(
            &hub,
            "lost",
            standalone(&folder),
            Some(RECOVERY_CONVERSATION),
        );
        let held = hub
            .recovering
            .claim("lost")
            .expect("the user's Resume claims it");
        let spawned = Spawned::default();

        let counts = auto_resume_recording(&hub, &["lost"], &spawned).await;

        assert_eq!(counts, (0, 0), "the user's Resume owns it");
        assert!(
            crate::sync::lock(&spawned).is_empty(),
            "nothing was spawned"
        );
        assert!(is_abandoned(&hub, "lost"), "left to the user's Resume");
        drop(held);
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong reply fails the test loudly")]
    async fn concurrent_recover_and_resume_claim_once() {
        let claims = RecoveryClaims::default();
        let first = claims.claim("x").expect("the first claim wins");
        assert!(claims.claim("x").is_none(), "a second claim loses");
        assert!(claims.claim("y").is_some(), "claims are per id");
        drop(first);
        assert!(claims.claim("x").is_some(), "a dropped claim frees the id");

        let (hub, _scratch) = spawnless_test_hub("recover-claims");
        insert_abandoned_with_history(&hub, "lost");
        let _held = hub.recovering.claim("lost").expect("claim");
        let resumed = resume_abandoned(&hub, "lost").await;
        let err = resumed.expect_err("a Resume while a recovery holds it fails");
        assert!(err.to_string().contains(ALREADY_RECOVERING), "{err}");
        let reply = dispatch_one(
            &hub,
            ClientMessage::RecoverSessions {
                request_id: None,
                items: vec![protocol::RecoverItem {
                    history_id: "lost".to_owned(),
                    conversation_id: None,
                    how: protocol::RecoverAs::Agent,
                }],
            },
        )
        .await;
        let DaemonMessage::RecoverResult { results, .. } = reply else {
            panic!("expected recover_result, got {reply:?}");
        };
        assert_eq!(results[0].error.as_deref(), Some(ALREADY_RECOVERING));
        assert!(hub.sessions.get("lost").is_some(), "nothing was spawned");
    }

    /// Write a history entry for `id` in `mode`, recovered or not.
    fn write_history(hub: &Hub, id: &str, mode: SessionMode, recovered: bool) {
        let mut entry = history::entry_from_record(
            &crate::history::test_support::record(id, mode),
            SessionEnd::TracerLost,
            chrono::Utc::now(),
        );
        entry.primary_cwd = Some(hub.dirs.config.to_string_lossy().into_owned());
        entry.recovered_at = recovered.then(chrono::Utc::now);
        history::write_if_absent(&hub.dirs, &entry).expect("write history entry");
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong reply fails the test loudly")]
    async fn list_session_history_replies_with_its_request_id() {
        let (hub, _scratch) = spawnless_test_hub("list-history");
        write_history(&hub, "shell", SessionMode::PlainShell, false);
        write_history(&hub, "headless", SessionMode::Headless, false);
        let reply = dispatch_one(
            &hub,
            ClientMessage::ListSessionHistory {
                request_id: Some("r1".to_owned()),
            },
        )
        .await;
        let DaemonMessage::SessionHistory { request_id, items } = reply else {
            panic!("expected session_history, got {reply:?}");
        };
        assert_eq!(request_id.as_deref(), Some("r1"));
        let ids: Vec<&str> = items.iter().map(|i| i.entry.session_id.as_str()).collect();
        assert_eq!(ids, ["shell"]);
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong reply fails the test loudly")]
    async fn recover_sessions_reports_each_failure_in_order() {
        let (hub, _scratch) = spawnless_test_hub("recover-errors");
        write_history(&hub, "done", SessionMode::Interactive, true);
        let items = ["missing", "done", "done"]
            .into_iter()
            .zip([
                protocol::RecoverAs::Agent,
                protocol::RecoverAs::Shell,
                protocol::RecoverAs::Unknown,
            ])
            .map(|(id, how)| protocol::RecoverItem {
                history_id: id.to_owned(),
                conversation_id: None,
                how,
            })
            .collect();
        let reply = dispatch_one(
            &hub,
            ClientMessage::RecoverSessions {
                request_id: Some("r2".to_owned()),
                items,
            },
        )
        .await;
        let DaemonMessage::RecoverResult {
            request_id,
            results,
        } = reply
        else {
            panic!("expected recover_result, got {reply:?}");
        };
        assert_eq!(request_id.as_deref(), Some("r2"));
        let outcome: Vec<(&str, Option<&str>, Option<&str>)> = results
            .iter()
            .map(|r| {
                (
                    r.history_id.as_str(),
                    r.session_id.as_deref(),
                    r.error.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            outcome,
            [
                ("missing", None, Some("no history entry missing")),
                ("done", None, Some("already recovered")),
                ("done", None, Some("already recovered")),
            ]
        );
        assert!(
            hub.sessions.snapshots().is_empty(),
            "a refused item spawns nothing"
        );
    }

    #[tokio::test]
    #[expect(clippy::panic, reason = "a wrong reply fails the test loudly")]
    async fn recovery_under_test_hub_cannot_spawn() {
        let (hub, _scratch) = spawnless_test_hub("recover-cannot-spawn");
        write_history(&hub, "shell", SessionMode::PlainShell, false);
        let reply = dispatch_one(
            &hub,
            ClientMessage::RecoverSessions {
                request_id: None,
                items: vec![protocol::RecoverItem {
                    history_id: "shell".to_owned(),
                    conversation_id: None,
                    how: protocol::RecoverAs::Shell,
                }],
            },
        )
        .await;
        let DaemonMessage::RecoverResult { results, .. } = reply else {
            panic!("expected recover_result, got {reply:?}");
        };
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].session_id, None);
        let error = results[0].error.as_deref().unwrap_or_default();
        assert!(error.contains("cache dir"), "{error}");
        assert!(hub.sessions.snapshots().is_empty(), "nothing was spawned");
        let entry = history::read_one(&hub.dirs, "shell").expect("entry kept");
        assert_eq!(entry.recovered_at, None, "a failed recovery is not marked");
    }

    /// The conversation the recovery-ordering entries record, with a transcript
    /// Claude reads as still holding it.
    const RECOVERY_CONVERSATION: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

    /// The env lock and a scratch Claude home, for an async test.
    async fn claude_home_scratch(
        label: &str,
    ) -> (tokio::sync::MutexGuard<'static, ()>, ScratchClaudeHome) {
        let guard = CLAUDE_HOME_LOCK.lock().await;
        (guard, ScratchClaudeHome::new(label))
    }

    /// A history entry for an unregistered Claude session that ran in `folder`
    /// with `row` as its recorded env, which Claude still holds
    /// [`RECOVERY_CONVERSATION`] for there.
    fn unregistered_claude_entry(hub: &Hub, id: &str, folder: &str, row: (&str, String)) {
        let mut record = history::test_support::record(id, SessionMode::Interactive);
        record.agent = agent_registry::default_agent();
        record.members = vec![SessionMember {
            repo_id: "r1".to_owned(),
            repo_name: "r1".to_owned(),
            branch: "main".to_owned(),
            worktree_path: folder.to_owned(),
            start_sha: None,
        }];
        let (key, value) = row;
        let request = env_spawn(
            SpawnTarget::Standalone {
                cwd: Some(folder.to_owned()),
                add_dirs: Vec::new(),
            },
            SessionMode::Interactive,
            env(&[(key, &value)]),
            None,
        );
        record.spawn_config = Some(protocol::SpawnConfig::from_request(&request));
        let mut entry = history::entry_from_record(&record, SessionEnd::TracerLost, Utc::now());
        entry.primary_cwd = Some(folder.to_owned());
        history::write_if_absent(&hub.dirs, &entry).expect("write history entry");
    }

    /// Recover `id` as `RegisterRepoThenAgent` — the recovery that registers a
    /// repo — and return the item's error.
    #[expect(clippy::panic, reason = "a wrong reply fails the test loudly")]
    async fn recover_registering(hub: &Hub, id: &str, folder: &str) -> String {
        let reply = dispatch_one(
            hub,
            ClientMessage::RecoverSessions {
                request_id: None,
                items: vec![protocol::RecoverItem {
                    history_id: id.to_owned(),
                    conversation_id: Some(RECOVERY_CONVERSATION.to_owned()),
                    how: protocol::RecoverAs::RegisterRepoThenAgent {
                        path: folder.to_owned(),
                    },
                }],
            },
        )
        .await;
        let DaemonMessage::RecoverResult { results, .. } = reply else {
            panic!("expected recover_result, got {reply:?}");
        };
        results[0].error.clone().expect("the recovery failed")
    }

    /// The registration a refused recovery must not have made: nothing in the
    /// registry, no broadcast, and `state.json` byte-identical.
    fn assert_nothing_registered(
        hub: &Hub,
        before: Option<&[u8]>,
        events: &mut broadcast::Receiver<StateEvent>,
    ) {
        assert!(
            hub.state.with_persisted(|s| s.repos.is_empty()),
            "no repo was registered"
        );
        assert_eq!(
            std::fs::read(&hub.dirs.state_file).ok().as_deref(),
            before,
            "state.json is untouched"
        );
        assert!(
            matches!(
                events.try_recv(),
                Err(broadcast::error::TryRecvError::Empty)
            ),
            "no state event was broadcast"
        );
    }

    #[tokio::test]
    async fn recovering_with_a_missing_secret_registers_nothing() {
        let (_lock, _secrets_dir) =
            env_secrets::test_support::scratch_async("recover-missing-secret").await;
        let (_home_lock, home) = claude_home_scratch("recover-missing-secret").await;
        let (hub, scratch) = spawnless_test_hub("recover-missing-secret");
        let folder = scratch.path().join("repo");
        std::fs::create_dir_all(&folder).expect("create the folder");
        git_init(&folder);
        git_ok(&folder, &["commit", "--allow-empty", "-m", "seed"]);
        let folder = folder.to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        unregistered_claude_entry(
            &hub,
            "gone",
            &folder,
            ("EXAMPLE_API_KEY", secret_ref(MISSING_SECRET_ID)),
        );
        let before = std::fs::read(&hub.dirs.state_file).ok();
        let mut events = hub.state_events.subscribe();

        let error = recover_registering(&hub, "gone", &folder).await;
        assert!(error.contains("`EXAMPLE_API_KEY`"), "{error}");
        assert!(error.contains("A saved secret is missing"), "{error}");
        assert_nothing_registered(&hub, before.as_deref(), &mut events);
    }

    #[tokio::test]
    async fn recovering_with_an_unset_env_reference_registers_nothing() {
        let (_lock, _secrets_dir) =
            env_secrets::test_support::scratch_async("recover-unset-env").await;
        let (_home_lock, home) = claude_home_scratch("recover-unset-env").await;
        let (hub, scratch) = spawnless_test_hub("recover-unset-env");
        let folder = scratch.path().join("repo");
        std::fs::create_dir_all(&folder).expect("create the folder");
        git_init(&folder);
        git_ok(&folder, &["commit", "--allow-empty", "-m", "seed"]);
        let folder = folder.to_string_lossy().into_owned();
        home.write_transcript(&folder, RECOVERY_CONVERSATION);
        unregistered_claude_entry(&hub, "gone", &folder, ("K", UNSET_REF.to_owned()));
        let before = std::fs::read(&hub.dirs.state_file).ok();
        let mut events = hub.state_events.subscribe();

        let error = recover_registering(&hub, "gone", &folder).await;
        assert!(error.contains("`RT_TEST_UNSET_ENV_REF_4C1D`"), "{error}");
        assert!(error.contains("isn't set"), "{error}");
        assert_nothing_registered(&hub, before.as_deref(), &mut events);
    }

    #[tokio::test]
    async fn recover_finds_the_conversation_under_the_entrys_own_claude_home() {
        // The daemon's CLAUDE_CONFIG_DIR points at an empty scratch home.
        let (_home_lock, _daemon_home) = claude_home_scratch("recover-row-home").await;
        let (hub, scratch) = spawnless_test_hub("recover-row-home");
        let folder = scratch.path().join("repo").to_string_lossy().into_owned();
        let row_home = scratch.path().join("row-home");
        let project = row_home
            .join("projects")
            .join(agent_claude::encode_project_dir(&folder));
        std::fs::create_dir_all(&project).expect("create the transcript folder");
        std::fs::write(
            project.join(format!("{RECOVERY_CONVERSATION}.jsonl")),
            "{}\n",
        )
        .expect("write the transcript");
        let mut record = history::test_support::record("gone", SessionMode::Interactive);
        record.agent = agent_registry::default_agent();
        record.conversation_id = Some(RECOVERY_CONVERSATION.to_owned());
        let request = env_spawn(
            SpawnTarget::Standalone {
                cwd: Some(folder.clone()),
                add_dirs: Vec::new(),
            },
            SessionMode::Interactive,
            env(&[("CLAUDE_CONFIG_DIR", &row_home.to_string_lossy())]),
            None,
        );
        record.spawn_config = Some(protocol::SpawnConfig::from_request(&request));
        let mut entry = history::entry_from_record(&record, SessionEnd::TracerLost, Utc::now());
        entry.primary_cwd = Some(folder.clone());
        history::write_if_absent(&hub.dirs, &entry).expect("write history entry");

        let items = session_history_items(&hub).await;

        let item = items
            .iter()
            .find(|item| item.entry.session_id == "gone")
            .expect("the entry is listed");
        let ids: Vec<&str> = item.candidates.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, [RECOVERY_CONVERSATION]);
    }
}
