//! The fake daemon that answers the shot's client and its performance helpers.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context as _, Result, anyhow};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{DateTime, Utc};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use protocol::{
    AgentCommandEntry, ChatScreen, ClientMessage, ComposerState, DaemonMessage, GridNode,
    SplitDirection,
};
use rustling_tulip_native::target::Target;
use rustling_tulip_native::{
    Connection, HandshakeInfo, NATIVE_PROTOCOL_VERSIONS, NetCommand, NetEvent,
};
use serde_json::json;

use crate::accounts::shot_accounts;
use crate::chat::{
    btw_screen, chat_model, chat_reply, chat_work, model_picker_screen, permission_screen,
    phone_chat_reply, question_screen, summary_reply,
};
use crate::consts::{
    BOX_SESSION, PHONE_SHEET_SESSION, PHONE_TERMINAL_SESSION, SHOT_RUN, SHOT_SUBAGENT,
};
use crate::costs::{costs_opened, shot_costs};
use crate::dashboard::{dashboard_facts, dashboard_tracks, phone_session_facts};
use crate::dispatch::{shot_dispatch_runs, shot_run_transcript, shot_subagent_transcript};
use crate::fixture::{Fixture, pane, parse_message};
use crate::gate_log::{gate_log_matches, gate_log_view, tab_list};
use crate::gates::{
    shot_gate_reply, shot_gate_state, shot_host_gate_state, shot_reserved_gate_state,
};
use crate::phone_data::{
    phone_linear_context, phone_linear_issues, scrollback_screen, shot_dir_listing, shot_host_info,
};
use crate::plan::{plan_opened, shot_backlog, shot_plan, shot_plan_detail};
use crate::remote::RemoteFixture;
use crate::repo_data::{
    branches, commits, dashboard_opened, file_snapshot, repo_status, shot_session_detail,
    shot_shell_choices, stashes, viewer_opened,
};
use crate::rows::{grid_tab, shot_linear, shows_linear};
use crate::settings::{shot_linear_test, shot_settings_status, shot_summary_test};
use crate::texts::FOOTER_LOG_TEXT;
use crate::view::View;

/// The port and pid the fake handshake reports.
const FAKE_PORT: u16 = 4242;

const FAKE_PID: u32 = 1;

/// Bytes in the GiB the `perf` shot's samples count in.
const SHOT_GIB: u64 = 1_073_741_824;

/// A `Perf` push of a machine at `cpu` percent with `used` of `total` bytes
/// of memory in use.
fn shot_perf(now: DateTime<Utc>, cpu: f32, used: u64, total: u64) -> DaemonMessage {
    DaemonMessage::Perf {
        sample: protocol::PerfSample {
            at: now,
            interval_ms: 2000,
            machine: protocol::MachineSample {
                cpu_percent: Some(cpu),
                mem_used_bytes: used,
                mem_total_bytes: total,
            },
        },
    }
}

/// The features the fake local daemon lists for `view`.
fn local_features(view: View) -> Vec<String> {
    let mut features = vec![
        protocol::FEATURE_AGENT_COMMANDS.to_owned(),
        protocol::FEATURE_FILE_TAIL.to_owned(),
        protocol::FEATURE_DEFAULT_SHELL.to_owned(),
        protocol::FEATURE_AGENT_USER_HOOKS.to_owned(),
        protocol::FEATURE_ACCOUNTS.to_owned(),
        protocol::FEATURE_ACCOUNT_SPEND_CREDITS.to_owned(),
    ];
    // Only the gates shots list the gate feature, so the other views keep
    // no Gates item or footer pill.
    if matches!(view, View::Gates | View::GatesHosts | View::GatesReserved) {
        features.push(protocol::FEATURE_GATE_STATE.to_owned());
    }
    if matches!(view, View::GateLog | View::GateLogFind) {
        features.extend(
            [
                protocol::FEATURE_GATE_STATE,
                protocol::FEATURE_GATE_LOG_TAIL,
                protocol::FEATURE_GATE_LOG_VIEW,
            ]
            .map(str::to_owned),
        );
    }
    // Only the costs shot lists costs, so the other views keep the
    // Dashboard header's API-equiv figure.
    if view == View::Costs {
        features.push(protocol::FEATURE_COSTS.to_owned());
    }
    // Only the Plan and the By repo shots list the board, so the other
    // views' rail keeps no Plan button.
    if view.shows_plan() || matches!(view, View::DashboardRepo | View::DashboardRepoNarrow) {
        features.push(protocol::FEATURE_PLAN_BOARD.to_owned());
    }
    // Only the dispatch and subagents shots list runs, so the other views
    // list none and no run leaf appears under their repos.
    if matches!(view, View::Dispatch | View::DispatchLog | View::Subagents) {
        features.push(protocol::FEATURE_DISPATCH_RUNS.to_owned());
    }
    if view == View::SettingsLinear {
        features.push(protocol::FEATURE_LINEAR_SETTINGS.to_owned());
    }
    // Only the phone's update-host shots' host can update on request.
    if matches!(view, View::PhoneUpdateHost | View::PhoneUpdateHostBreaks) {
        features.push(protocol::FEATURE_REMOTE_UPDATE.to_owned());
    }
    // Only the perf shot's This PC reports CPU and RAM.
    if view == View::Perf {
        features.push(protocol::FEATURE_PERF_MONITOR.to_owned());
    }
    // Only the draft shot's host can pull, send and clear a draft.
    if view == View::ChatDraftClear {
        features.push(protocol::FEATURE_CHAT_DRAFT.to_owned());
        features.push(protocol::FEATURE_CHAT_CLEAR_DRAFT.to_owned());
    }
    features
}

/// The version the shot fixtures' remote host reports: older than this
/// client's, so its rows show their version and the "Behind" tag.
const REMOTE_BUILD_VERSION: &str = "0.9.0";

/// Records `err` as the failure that stopped the fake daemon.
fn record_failure(failure: &Mutex<Option<anyhow::Error>>, err: anyhow::Error) {
    *failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(err);
}

/// Fails with the fake daemon's failure, if it stopped.
pub(super) fn check_daemon(failure: &Mutex<Option<anyhow::Error>>) -> Result<()> {
    match failure
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        Some(err) => Err(err).context("the fake daemon stopped"),
        None => Ok(()),
    }
}

/// The daemon side of the shot: greets the view with the fixture, then
/// answers the requests the views make.
pub(super) struct FakeDaemon {
    pub(super) events: UnboundedSender<NetEvent>,
    /// The view the shot shows, which picks the chat's screen.
    pub(super) view: View,
    pub(super) now: DateTime<Utc>,
    pub(super) failure: Arc<Mutex<Option<anyhow::Error>>>,
}

impl FakeDaemon {
    pub(super) fn run(&self, fixture: &Fixture, commands: UnboundedReceiver<NetCommand>) {
        if let Err(err) = self.greet(fixture) {
            self.fail(err);
            return;
        }
        self.serve(commands);
    }

    /// As [`Self::run`], for a remote host on `target`: no handshake file,
    /// and only its repos and sessions.
    pub(super) fn run_remote(
        &self,
        fixture: &RemoteFixture,
        target: &Target,
        commands: UnboundedReceiver<NetCommand>,
    ) {
        if let Err(err) = self.greet_remote(fixture, target) {
            self.fail(err);
            return;
        }
        self.serve(commands);
    }

    /// Answers the window's requests until it stops sending.
    fn serve(&self, mut commands: UnboundedReceiver<NetCommand>) {
        while let Some(command) = futures::executor::block_on(commands.next()) {
            let NetCommand::Send(msg) = command else {
                continue;
            };
            if self.view == View::PhoneTerminal
                && let ClientMessage::Resize { cols, rows, .. } = &*msg
            {
                // The shot's subscriber shows warnings only.
                tracing::warn!(
                    cols,
                    rows,
                    "phone-terminal shot: the terminal sized its PTY"
                );
            }
            let sent = self
                .answer(&msg)
                .and_then(|replies| replies.into_iter().try_for_each(|reply| self.send(reply)));
            if let Err(err) = sent {
                self.fail(err);
                return;
            }
        }
    }

    /// Records the error that stopped the daemon, so the shot fails with it
    /// instead of writing a PNG of a half-filled client.
    fn fail(&self, err: anyhow::Error) {
        tracing::error!("the fake daemon stopped: {err:#}");
        record_failure(&self.failure, err);
    }

    fn event(&self, event: NetEvent) -> Result<()> {
        self.events
            .unbounded_send(event)
            .map_err(|_| anyhow!("the window stopped listening"))
    }

    fn send(&self, msg: DaemonMessage) -> Result<()> {
        self.event(NetEvent::Message(Box::new(msg)))
    }

    /// The connection, the handshake and the lists a daemon sends first,
    /// then a finished review turn (unseen) and a session asking for input.
    fn greet(&self, fixture: &Fixture) -> Result<()> {
        let version = NATIVE_PROTOCOL_VERSIONS.first().copied().unwrap_or(1);
        let mut conn = Connection::new();
        conn.on_connecting();
        conn.on_socket_open(FAKE_PORT);
        let features = local_features(self.view);
        conn.on_welcome(version, features.clone(), None);
        conn.set_build_version(Some(env!("CARGO_PKG_VERSION").to_owned()));
        self.event(NetEvent::State(conn))?;
        self.event(NetEvent::Handshake(HandshakeInfo {
            port: FAKE_PORT,
            pid: FAKE_PID,
            protocol_version: version,
            build_version: env!("CARGO_PKG_VERSION").to_owned(),
        }))?;
        self.send(DaemonMessage::Welcome {
            protocol_version: version,
            supported_versions: vec![version],
            features,
            daemon_id: None,
            origin: None,
            build_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        })?;
        if self.view == View::Perf {
            self.send(shot_perf(self.now, 31.0, SHOT_GIB / 10 * 92, 32 * SHOT_GIB))?;
        }
        self.send(DaemonMessage::Agents {
            agents: agent_registry::descriptors(),
        })?;
        self.send(DaemonMessage::AgentSettings {
            settings: std::collections::BTreeMap::new(),
        })?;
        self.send(fixture.repos.clone())?;
        self.send(fixture.workspaces.clone())?;
        self.send(DaemonMessage::Sessions {
            sessions: fixture.sessions.clone(),
        })?;
        if shows_linear(self.view) {
            for msg in shot_linear(self.now) {
                self.send(msg)?;
            }
        }
        // A first connect is asked how to lay out its window in place of a
        // tab list, as `push_initial_state` sends it; a tab list would mark
        // the layout loaded under the chooser.
        if self.view == View::FirstConnect {
            self.send_layout_chooser(fixture)?;
        } else {
            self.send(tab_list(self.view, self.now, &fixture.tabs))?;
        }
        if matches!(
            self.view,
            View::Dispatch | View::DispatchLog | View::Subagents
        ) {
            self.send(shot_dispatch_runs()?)?;
        }
        self.send(fixture.keep_awake.clone())?;
        self.send(DaemonMessage::DefaultShell {
            id: "pwsh".to_owned(),
            command: None,
        })?;
        if let Some(status) = shot_settings_status(self.view) {
            self.send(status)?;
        }
        let gates = match self.view {
            View::Gates => Some(shot_gate_state(self.now)),
            View::GatesHosts | View::GateLog | View::GateLogFind => {
                Some(shot_host_gate_state(self.now, "LEFTOS-DESK", 16))
            }
            View::GatesReserved => Some(shot_reserved_gate_state(self.now)),
            _ => None,
        };
        if let Some(state) = gates {
            self.send(DaemonMessage::GateState {
                state: Some(Box::new(state)),
            })?;
        }
        if self.view == View::UpdateCountdown {
            self.send(DaemonMessage::HostUpdateScheduled {
                update_id: "u1".to_owned(),
                requested_by: "leftos-macbook".to_owned(),
                version: "0.12.0-alpha".to_owned(),
                seconds: 10,
            })?;
        }
        self.send(DaemonMessage::AgentCommands {
            commands: vec![AgentCommandEntry {
                agent: protocol::AgentId("claude".to_owned()),
                program: "claude".to_owned(),
                args: "--verbose".to_owned(),
                program_env: None,
            }],
        })?;
        self.finish_review_turn(fixture)?;
        self.send(fixture.attention.clone())
    }

    /// The first-connect shot's chooser: a client with no layout yet is
    /// asked how to lay out the sessions the daemon already runs, and one
    /// with sessions on offer is never answered with Start empty alone.
    fn send_layout_chooser(&self, fixture: &Fixture) -> Result<()> {
        self.send(DaemonMessage::LayoutInitRequired {
            has_legacy: false,
            active_session_count: u32::try_from(fixture.sessions.len()).unwrap_or(u32::MAX),
            clonable: Vec::new(),
        })
    }

    /// What a remote host on `target` sends first: its open connection,
    /// `Welcome`, its agents, then its repos and sessions. A tailnet host
    /// reports no handshake file.
    fn greet_remote(&self, fixture: &RemoteFixture, target: &Target) -> Result<()> {
        let version = NATIVE_PROTOCOL_VERSIONS.first().copied().unwrap_or(1);
        let mut conn = Connection::for_target(target.clone());
        conn.on_connecting();
        conn.on_socket_open(8787);
        // Only the update-host shot's "box" can update on request, only the
        // perf shot's reports CPU and RAM, only the gates-hosts shot's has
        // gates, and only the host-rebind shot's lists its layouts.
        let features = match self.view {
            View::UpdateHost
            | View::UpdateHostBreaks
            | View::PhoneUpdateHost
            | View::PhoneUpdateHostBreaks => {
                vec![protocol::FEATURE_REMOTE_UPDATE.to_owned()]
            }
            View::Perf => vec![protocol::FEATURE_PERF_MONITOR.to_owned()],
            View::GatesHosts => vec![protocol::FEATURE_GATE_STATE.to_owned()],
            View::HostRebind | View::PhoneHomeSorted => {
                vec![protocol::FEATURE_HOST_LAYOUTS.to_owned()]
            }
            View::PhoneLinear | View::PhoneLinearTitle | View::PhoneHomeLinear => {
                vec![protocol::FEATURE_LINEAR_LINKS.to_owned()]
            }
            View::PhoneBrowser => vec![
                protocol::FEATURE_HOST_PATHS.to_owned(),
                protocol::FEATURE_HOST_BROWSE.to_owned(),
            ],
            _ => Vec::new(),
        };
        conn.on_welcome(version, features.clone(), None);
        conn.set_build_version(Some(REMOTE_BUILD_VERSION.to_owned()));
        self.event(NetEvent::State(conn))?;
        self.send(DaemonMessage::Welcome {
            protocol_version: version,
            supported_versions: vec![version],
            features,
            daemon_id: None,
            origin: None,
            build_version: Some(REMOTE_BUILD_VERSION.to_owned()),
        })?;
        if self.view == View::Perf {
            self.send(shot_perf(self.now, 87.4, 20 * SHOT_GIB, 64 * SHOT_GIB))?;
        }
        if self.view == View::GatesHosts {
            self.send(DaemonMessage::GateState {
                state: Some(Box::new(shot_host_gate_state(self.now, "BOX", 32))),
            })?;
        }
        self.send(DaemonMessage::Agents {
            agents: agent_registry::descriptors(),
        })?;
        self.send(DaemonMessage::AgentSettings {
            settings: std::collections::BTreeMap::new(),
        })?;
        self.send(fixture.repos.clone())?;
        self.send(DaemonMessage::Sessions {
            sessions: fixture.sessions.clone(),
        })?;
        if matches!(
            self.view,
            View::PhoneLinear | View::PhoneLinearTitle | View::PhoneHomeLinear
        ) {
            self.send(phone_linear_context())?;
        }
        Ok(())
    }

    /// The review session works, then goes idle while nobody looks at it.
    fn finish_review_turn(&self, fixture: &Fixture) -> Result<()> {
        let review = fixture
            .sessions
            .iter()
            .find(|session| session.id == "s-review")
            .context("the fixture has no review session")?;
        for status in [
            protocol::SessionStatus::Working,
            protocol::SessionStatus::Idle,
        ] {
            let mut session = review.clone();
            session.status = status;
            session.status_since = Some(self.now);
            self.send(DaemonMessage::SessionUpdated {
                session,
                request_id: None,
            })?;
        }
        Ok(())
    }

    /// The replies to a `LoadChat` for `session_id` under `request_id`: the
    /// view's conversation, and the `chat` shots' running work.
    fn chat_load_replies(
        &self,
        session_id: &str,
        request_id: Option<String>,
    ) -> Vec<DaemonMessage> {
        if self.view.opens_session() && self.view != View::PhoneSessionSheet {
            return vec![phone_chat_reply(session_id, request_id)];
        }
        if self.view == View::PhoneSessionSheet {
            return vec![
                phone_chat_reply(session_id, request_id),
                DaemonMessage::ChatScreenChanged {
                    session_id: session_id.to_owned(),
                    screen: question_screen(),
                },
            ];
        }
        let screen = match self.view {
            View::Summary => permission_screen(),
            View::Chat => question_screen(),
            View::ChatModelPicker => model_picker_screen(),
            View::ChatBtw => btw_screen(),
            View::ChatWaiting => ChatScreen {
                composer: ComposerState::Dialog,
                prompt: None,
            },
            View::ChatDraftClear => ChatScreen {
                composer: ComposerState::Draft,
                prompt: None,
            },
            _ => ChatScreen {
                composer: ComposerState::Working,
                prompt: None,
            },
        };
        let mut replies = vec![
            chat_reply(session_id, request_id, screen),
            chat_work(self.now, session_id),
        ];
        if self.view == View::Chat {
            replies.push(chat_model(session_id));
        }
        replies
    }

    /// The replies to `msg`; requests the views do not need go unanswered.
    /// The Dashboard watch's replies. The phone's session page reads its
    /// session's context figure; the `chat` shot's s-petal already has one.
    fn watch_replies(&self) -> Result<Vec<DaemonMessage>> {
        let mut replies = vec![
            dashboard_facts(self.now)?,
            dashboard_tracks(self.now, self.view)?,
        ];
        if self.view.is_phone() {
            replies.push(phone_session_facts()?);
        }
        Ok(replies)
    }

    fn answer(&self, msg: &ClientMessage) -> Result<Vec<DaemonMessage>> {
        let reply = match msg {
            ClientMessage::LoadScrollback {
                session_id,
                request_id,
            } => DaemonMessage::Scrollback {
                session_id: session_id.clone(),
                data_b64: B64.encode(scrollback_screen(self.view, session_id)),
                truncated: false,
                request_id: request_id.clone(),
                forwarder_restarted: true,
            },
            ClientMessage::RepoStatus {
                repo_id,
                worktree_path,
                ..
            } => parse_message(repo_status(repo_id, worktree_path.as_deref()))?,
            ClientMessage::ListStashes {
                repo_id,
                worktree_path,
                ..
            } => parse_message(stashes(self.now, repo_id, worktree_path.as_deref()))?,
            ClientMessage::ListCommits {
                repo_id,
                offset,
                worktree_path,
                ..
            } => parse_message(commits(
                self.now,
                repo_id,
                *offset,
                worktree_path.as_deref(),
            ))?,
            ClientMessage::LoadChat {
                session_id,
                request_id,
            } => return Ok(self.chat_load_replies(session_id, request_id.clone())),
            ClientMessage::LoadSummary {
                session_id,
                request_id,
            } => summary_reply(session_id, request_id.clone()),
            ClientMessage::TailFile {
                session_id, path, ..
            } => DaemonMessage::FileTail {
                session_id: session_id.clone(),
                path: path.clone(),
                data_b64: B64.encode(FOOTER_LOG_TEXT),
                offset: 0,
                reset: true,
            },
            ClientMessage::GetFileSnapshot { .. } => file_snapshot(msg)?,
            ClientMessage::ListBranches { repo_id } => parse_message(branches(repo_id))?,
            ClientMessage::OpenViewerTab { id, path } => return viewer_opened(id, path),
            ClientMessage::OpenDashboardTab { id } => return dashboard_opened(id),
            ClientMessage::OpenCostsTab { id } => return costs_opened(id),
            ClientMessage::OpenPlanTab { id } => return plan_opened(id),
            ClientMessage::WatchPlan { on: true } => shot_plan(self.view, self.now)?,
            ClientMessage::GetPlanBacklog { .. } => shot_backlog(msg, self.now)?,
            ClientMessage::GetPlanIssue { .. } => return shot_plan_detail(msg, self.now),
            ClientMessage::WatchDashboard { on: true } => return self.watch_replies(),
            ClientMessage::GetSessionDetail {
                session_id,
                request_id,
            } => shot_session_detail(session_id, request_id.as_deref(), self.now)?,
            ClientMessage::TestSummary { request_id } => shot_summary_test(request_id.clone()),
            ClientMessage::TestLinear { request_id } => shot_linear_test(request_id.clone()),
            ClientMessage::GetLinearIssues { .. } if self.view == View::PhoneLinear => {
                phone_linear_issues(self.now)
            }
            ClientMessage::ListShellChoices => shot_shell_choices(),
            ClientMessage::GetHostInfo { id } => shot_host_info(id),
            ClientMessage::ListDir { id, cursor, .. } => {
                shot_dir_listing(self.now, id, cursor.as_deref())
            }
            ClientMessage::GetAgentUserHooks { agent, request_id } => {
                DaemonMessage::AgentUserHooks {
                    agent: agent.clone(),
                    state: protocol::UserHooksWire::On,
                    path: Some("C:\\Users\\you\\.claude\\settings.json".to_owned()),
                    error: None,
                    request_id: request_id.clone(),
                }
            }
            ClientMessage::ListAccounts { request_id } => {
                shot_accounts(self.now, request_id.clone())
            }
            ClientMessage::GateHistory { request_id } => {
                shot_gate_reply(self.view, self.now, request_id.clone())
            }
            ClientMessage::GetCosts { request_id, .. } => shot_costs(self.now, request_id.clone()),
            ClientMessage::SuggestBranchName { target, request_id } => {
                DaemonMessage::BranchNameSuggestion {
                    target: target.clone(),
                    name: "feat/sidebar-density".to_owned(),
                    request_id: request_id.clone(),
                }
            }
            _ => return shot_reply(self.view, msg),
        };
        Ok(vec![reply])
    }
}

/// The `dispatch` shot's reply to a follow of its run's transcript, and the
/// `subagents` shot's to a follow of its subagent's; `None` for any other
/// message.
fn follow_reply(msg: &ClientMessage) -> Option<DaemonMessage> {
    let ClientMessage::FollowTranscript { source, request_id } = msg else {
        return None;
    };
    let entries = match source {
        protocol::TranscriptSource::DispatchRun { run_id } if run_id == SHOT_RUN => {
            shot_run_transcript()
        }
        protocol::TranscriptSource::Subagent {
            session_id,
            agent_id,
        } if session_id == "s-petal" && agent_id == SHOT_SUBAGENT => shot_subagent_transcript(),
        _ => return None,
    };
    Some(DaemonMessage::Transcript {
        source: source.clone(),
        entries,
        hidden: 0,
        request_id: request_id.clone(),
    })
}

/// The replies to the messages no other arm of [`FakeDaemon::answer`] takes:
/// a transcript to follow, a gate log to view, and the host layouts the rebind dialog or the
/// `phone-home-sorted` view's Home asks for.
fn shot_reply(view: View, msg: &ClientMessage) -> Result<Vec<DaemonMessage>> {
    if let ClientMessage::ListHostLayouts { request_id } = msg {
        let reply = if view == View::PhoneHomeSorted {
            phone_sorted_layouts(request_id.as_deref())?
        } else {
            shot_host_layouts(request_id.as_deref())?
        };
        return Ok(vec![reply]);
    }
    if let Some(replies) = gate_log_view(msg) {
        return Ok(replies);
    }
    if let Some(reply) = gate_log_matches(msg) {
        return Ok(vec![reply]);
    }
    if let ClientMessage::StartAccountLogin { request_id, .. } = msg {
        return Ok(vec![DaemonMessage::AccountLogin {
            state: protocol::AccountLoginState::Started,
            session_id: None,
            message: None,
            request_id: request_id.clone(),
        }]);
    }
    Ok(follow_reply(msg).into_iter().collect())
}

/// "box"'s answer to the `phone-home-sorted` view's `ListHostLayouts`: its
/// own layout, tab "Relay" splitting the relay and service-worker sessions,
/// a tab nobody named showing the scrollback session, which heads it by its
/// repo, and tab "Release" showing the plan check; and the laptop's layout.
fn phone_sorted_layouts(request_id: Option<&str>) -> Result<DaemonMessage> {
    let relay = GridNode::Split {
        direction: SplitDirection::Horizontal,
        ratio: 0.5,
        first: Box::new(pane("p-relay", BOX_SESSION)),
        second: Box::new(pane("p-pwa", PHONE_SHEET_SESSION)),
    };
    parse_message(json!({
        "type": "host_layouts",
        "host_name": "box",
        "layouts": [
            {
                "client_id": "client-box",
                "name": "box",
                "tabs": [
                    grid_tab("box-relay", "Relay", &relay),
                    grid_tab(
                        "box-unnamed",
                        "",
                        &pane("p-scrollback", PHONE_TERMINAL_SESSION),
                    ),
                    grid_tab("box-release", "Release", &pane("p-plans", "b-plans")),
                ],
            },
            {
                "client_id": "client-laptop",
                "name": "laptop",
                "tabs": [grid_tab("laptop-main", "Review", &pane("p-lap1", BOX_SESSION))],
            },
        ],
        "request_id": request_id,
    }))
    .context("the phone-home-sorted view's host layouts")
}

/// "box"'s answer to the rebind dialog's `ListHostLayouts`: the layout it
/// made itself, over two of its sessions, and the laptop's.
fn shot_host_layouts(request_id: Option<&str>) -> Result<DaemonMessage> {
    let own = GridNode::Split {
        direction: SplitDirection::Horizontal,
        ratio: 0.5,
        first: Box::new(pane("p-box1", BOX_SESSION)),
        second: Box::new(pane("p-box2", "b-tests")),
    };
    parse_message(json!({
        "type": "host_layouts",
        "host_name": "box",
        "layouts": [
            {
                "client_id": "client-box",
                "name": "box",
                "tabs": [grid_tab("box-main", "Relay", &own)],
            },
            {
                "client_id": "client-laptop",
                "name": "laptop",
                "tabs": [grid_tab("laptop-main", "Review", &pane("p-lap1", BOX_SESSION))],
            },
        ],
        "request_id": request_id,
    }))
    .context("the rebind dialog's host layouts")
}
