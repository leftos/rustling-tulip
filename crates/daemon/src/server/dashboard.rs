//! The Dashboard's messages: watching a Dashboard's facts, asking for one
//! session's detail, and answering a waiting session's prompt
//! (`AnswerPrompt`), which types the keys through the chat answer's runner
//! ([`crate::chat_answer::answer_identified`]) and answers only a refusal.
use super::Hub;
use super::chat::{refuse, send_target};
use super::connection::ConnCtx;
use crate::chat_answer::{self, NOT_THIS_DIALOG, PROMPT_GONE};
use crate::chat_mirror::{shows_the_end_of, without_whitespace};
use crate::file_tail::session_folders;
use crate::inject::{TypeRefusal, TypeTarget, screen_reader};
use crate::screen::dialogs::prompt_identity;
use crate::sync::lock;
use crate::view_drive::Reading;
use chrono::{DateTime, Utc};
use protocol::error_codes::INVALID_REQUEST;
use protocol::{
    ChatAnswerKind, ChatPrompt, ChatPromptKind, ClientMessage, DaemonMessage, PendingInput,
    PendingQuestion, PromptChoice,
};
use tracing::{info, warn};

/// The refusal of an answer to a prompt the record still waits on but the
/// screen cannot be read for: the pane it is drawn in is where it is answered.
const PROMPT_UNREADABLE: &str = "Couldn't read this prompt; answer it in its pane.";

/// Handle the Dashboard messages `dispatch` routes here.
pub(super) async fn handle(hub: &Hub, msg: ClientMessage, ctx: &ConnCtx<'_>) {
    match msg {
        ClientMessage::WatchDashboard { on: true } => {
            hub.dashboard
                .watch(ctx.connection, ctx.out_tx.clone())
                .await;
        }
        ClientMessage::WatchDashboard { on: false } => hub.dashboard.unwatch(ctx.connection),
        ClientMessage::GetSessionDetail {
            session_id,
            request_id,
        } => {
            // The reads behind the detail shell out to git: they run in a
            // task of their own, so a slow repository never holds this
            // connection's later messages.
            let hub = hub.clone();
            let out_tx = ctx.out_tx.clone();
            tokio::spawn(async move {
                let reply = session_detail(&hub, session_id, request_id).await;
                let _ = out_tx.send(reply);
            });
        }
        ClientMessage::AnswerPrompt {
            session_id,
            since,
            choice,
            request_id,
        } => answer_prompt(hub, ctx, &session_id, since, choice, request_id),
        _ => warn!("dashboard::handle: a message that is not the Dashboard's was routed here"),
    }
}

/// Answer `session_id`'s pending prompt with `choice` on a task of its own,
/// after the checks that need no waiting; a refusal, now or from the task,
/// is answered with an `Error` carrying `request_id`.
fn answer_prompt(
    hub: &Hub,
    ctx: &ConnCtx<'_>,
    session_id: &str,
    since: DateTime<Utc>,
    choice: PromptChoice,
    request_id: Option<String>,
) {
    let target = match send_target(hub, session_id) {
        Ok(target) => target,
        Err((code, message)) => return refuse(ctx.out_tx, code, message, request_id),
    };
    if choice == PromptChoice::Unknown {
        let refusal = not_this_prompt();
        return refuse(ctx.out_tx, refusal.code, refusal.message, request_id);
    }
    let out_tx = ctx.out_tx.clone();
    tokio::spawn(async move {
        if let Err(refused) = answer_waiting(&target, since, choice).await {
            info!(
                session_id = %target.session_id,
                code = refused.refusal.code,
                why = refused.why,
                "dashboard answer refused"
            );
            let refusal = refused.refusal;
            refuse(&out_tx, refusal.code, refusal.message, request_id);
        }
    });
}

/// A refusal and the check that made it, for the refusal log.
struct Refused {
    refusal: TypeRefusal,
    why: &'static str,
}

impl Refused {
    fn at(refusal: TypeRefusal, why: &'static str) -> Self {
        Self { refusal, why }
    }
}

/// The refusal of a record that moved on since the toast's `since`.
fn record_moved() -> Refused {
    Refused::at(TypeRefusal::refused(PROMPT_GONE), "record_moved")
}

/// Answer `target`'s pending prompt with `choice` while the session still
/// waits on the prompt it waited on at `since` and its screen shows that
/// prompt's dialog.
async fn answer_waiting(
    target: &TypeTarget,
    since: DateTime<Utc>,
    choice: PromptChoice,
) -> Result<(), Refused> {
    let (pending, folder) = pending_since(target, since)?;
    within_options(&choice, &pending).map_err(|refusal| Refused::at(refusal, "not_this_dialog"))?;
    let reading = screen_reader(target).current().await;
    let prompt = dialog_for(&reading, &pending, folder.as_deref())
        .map_err(|refusal| Refused::at(refusal, "unreadable"))?;
    let kind = chat_answer_for(choice, prompt)
        .map_err(|refusal| Refused::at(refusal, "not_this_dialog"))?;
    let identity = prompt_identity(prompt);
    chat_answer::answer_identified(target, identity, since, &pending, &kind)
        .await
        .map_err(|refusal| Refused::at(refusal, "lane_recheck"))
}

/// Refuse an option index past the pending question's options, and a typed
/// answer for another kind of prompt than the one it answers: a type
/// something for anything but a question, a deny with text for anything but
/// a permission.
fn within_options(choice: &PromptChoice, pending: &PendingInput) -> Result<(), TypeRefusal> {
    match (choice, pending) {
        (PromptChoice::TypeSomething { .. }, PendingInput::Question { .. })
        | (PromptChoice::DenyWithText { .. }, PendingInput::Permission { .. }) => return Ok(()),
        (PromptChoice::TypeSomething { .. } | PromptChoice::DenyWithText { .. }, _) => {
            return Err(not_this_prompt());
        }
        _ => {}
    }
    let (&PromptChoice::Option { index }, PendingInput::Question { questions }) = (choice, pending)
    else {
        return Ok(());
    };
    let listed = questions
        .first()
        .is_some_and(|question| usize::from(index) < question.options.len());
    if listed {
        Ok(())
    } else {
        Err(not_this_prompt())
    }
}

/// The prompt `target`'s record waits on, when its status has not changed
/// since `since` and the Dashboard offers answers for it, with the
/// session's working folder (the first of its folders) when it has one.
fn pending_since(
    target: &TypeTarget,
    since: DateTime<Utc>,
) -> Result<(PendingInput, Option<String>), Refused> {
    let record = target
        .sessions
        .get(&target.session_id)
        .ok_or_else(record_moved)?;
    let record = lock(&record);
    if record.status_since != Some(since) {
        return Err(record_moved());
    }
    let pending = record
        .pending_input
        .clone()
        .ok_or_else(|| Refused::at(TypeRefusal::refused(PROMPT_GONE), "no_pending"))?;
    if !offered(&pending) {
        return Err(Refused::at(not_this_prompt(), "not_this_dialog"));
    }
    let folder = session_folders(&record)
        .into_iter()
        .next()
        .map(|folder| folder.to_string_lossy().into_owned());
    Ok((pending, folder))
}

/// Whether the Dashboard answers `pending`: one single-choice question, or
/// a permission.
fn offered(pending: &PendingInput) -> bool {
    match pending {
        PendingInput::Question { questions } => {
            matches!(questions.as_slice(), [question] if !question.multi_select)
        }
        PendingInput::Permission { .. } => true,
        PendingInput::PlanApproval { .. } | PendingInput::Other { .. } | PendingInput::Unknown => {
            false
        }
    }
}

/// The dialog `reading` shows for `pending`: for a question, a single-choice
/// question with at most one question tab, asking the pending question with
/// its options first in order; for a permission, a permission dialog whose
/// subject or body shows the pending call's summary, or whose subject is
/// the file it names under the session's working `folder`. A prompt the
/// screen cannot be read for is refused as unreadable, not as gone.
fn dialog_for<'r>(
    reading: &'r Reading,
    pending: &PendingInput,
    folder: Option<&str>,
) -> Result<&'r ChatPrompt, TypeRefusal> {
    let shown = crate::view_drive::asked_prompt(reading.chat.as_ref());
    shown
        .filter(|prompt| match pending {
            PendingInput::Question { questions } => {
                prompt.kind == ChatPromptKind::Question
                    && !prompt.multi
                    && prompt.questions.len() <= 1
                    && questions
                        .first()
                        .is_some_and(|question| asks(prompt, question))
            }
            PendingInput::Permission { summary, .. } => {
                prompt.kind == ChatPromptKind::Permission && shows_summary(prompt, summary, folder)
            }
            _ => false,
        })
        .ok_or_else(|| TypeRefusal::refused(PROMPT_UNREADABLE))
}

/// Whether `prompt` asks `question`: the same question text, and the
/// question's option labels first among its options, in order. The dialog
/// may list rows of its own after them (`Type something`).
fn asks(prompt: &ChatPrompt, question: &PendingQuestion) -> bool {
    let labels: Vec<String> = prompt
        .options
        .iter()
        .map(|option| words(&option.label))
        .collect();
    let wanted: Vec<String> = question
        .options
        .iter()
        .map(String::as_str)
        .map(words)
        .collect();
    labels.starts_with(&wanted) && asks_the_question(prompt, &question.question)
}

/// Whether `prompt` asks `asked`: a dialog read with its bar holds the whole
/// question; a dialog whose bar scrolled off holds only the rows the grid
/// still shows, which are the question's end.
fn asks_the_question(prompt: &ChatPrompt, asked: &str) -> bool {
    if prompt.questions.is_empty() {
        shows_the_end_of(&prompt.subject, asked)
    } else {
        without_whitespace(&prompt.subject) == without_whitespace(asked)
    }
}

/// Whether `prompt`'s subject or body shows `summary`, or its subject is
/// the file the absolute path `summary` names, shown relative to the
/// session's working `folder` (the hook names an edited file by its
/// absolute path); never for an empty summary, which matches any dialog.
fn shows_summary(prompt: &ChatPrompt, summary: &str, folder: Option<&str>) -> bool {
    let words_of = words(summary);
    !words_of.is_empty()
        && (words(&prompt.subject).contains(&words_of)
            || words(&prompt.body).contains(&words_of)
            || names_path(summary, folder, &prompt.subject))
}

/// Whether the absolute path `summary` names the file `subject` names:
/// with `\` made `/`, `subject` joined to `folder` (or `subject` itself
/// when it is absolute) equals `summary`, without case when the folder (or
/// the absolute subject) has a drive letter. Never for a relative
/// `summary`, nor for a relative `subject` with no folder.
fn names_path(summary: &str, folder: Option<&str>, subject: &str) -> bool {
    let summary = summary.trim();
    let subject = subject.trim().replace('\\', "/");
    if !is_absolute_path(summary) || subject.is_empty() {
        return false;
    }
    let (wanted, drive) = if is_absolute_path(&subject) {
        let drive = has_drive(&subject);
        (subject, drive)
    } else {
        let Some(folder) = folder.map(|folder| folder.replace('\\', "/")) else {
            return false;
        };
        let joined = format!("{}/{subject}", folder.trim_end_matches('/'));
        (joined, has_drive(&folder))
    };
    let summary = summary.replace('\\', "/");
    if drive {
        summary.to_lowercase() == wanted.to_lowercase()
    } else {
        summary == wanted
    }
}

/// Whether `path` is absolute: a drive letter and its separator (`X:\`,
/// `X:/`), a UNC path (`\\`), or a root `/`.
fn is_absolute_path(path: &str) -> bool {
    path.starts_with('/') || path.starts_with(r"\\") || has_drive(path)
}

/// Whether `path` starts with a drive letter and its separator.
fn has_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// `text` with each run of whitespace made one space and its ends trimmed,
/// so a line the screen wrapped compares equal to the hook's text.
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The chat answer that gives `choice` to `prompt`: a question's option by
/// its number, a permission's allow-once, don't-ask-again or deny option by
/// the number the screen reads for it, and a typed answer as the chat's own
/// (a question's type something, a permission's deny with text), whose text
/// the chat answer path checks.
///
/// # Errors
///
/// [`INVALID_REQUEST`] for a choice that is not one for this kind of
/// prompt; [`protocol::error_codes::CHAT_REFUSED`] when the dialog shows no
/// option for it.
fn chat_answer_for(
    choice: PromptChoice,
    prompt: &ChatPrompt,
) -> Result<ChatAnswerKind, TypeRefusal> {
    let number = match (choice, &prompt.kind) {
        (PromptChoice::TypeSomething { text }, ChatPromptKind::Question) => {
            return Ok(ChatAnswerKind::TypeSomething { text });
        }
        (PromptChoice::DenyWithText { text }, ChatPromptKind::Permission) => {
            return Ok(ChatAnswerKind::DenyWithText { text });
        }
        (PromptChoice::Option { index }, ChatPromptKind::Question) => Some(u32::from(index) + 1),
        (PromptChoice::Allow, ChatPromptKind::Permission) => allow_once_option(prompt),
        (PromptChoice::AllowAlways, ChatPromptKind::Permission) => always_allow_option(prompt),
        (PromptChoice::Deny, ChatPromptKind::Permission) => deny_option(prompt),
        _ => return Err(not_this_prompt()),
    };
    number
        .map(|number| ChatAnswerKind::Option { number })
        .ok_or_else(|| TypeRefusal::refused(NOT_THIS_DIALOG))
}

/// The label of a permission dialog's option that allows once.
const ALLOW_ONCE_LABEL: &str = "Yes";
/// The label of a permission dialog's option that denies.
const DENY_LABEL: &str = "No";

/// The number of `prompt`'s last option labelled exactly `label`.
fn labelled(prompt: &ChatPrompt, label: &str) -> Option<u32> {
    prompt
        .options
        .iter()
        .rev()
        .find(|option| option.label.trim() == label)
        .map(|option| option.number)
}

/// The number of `prompt`'s deny option: the last labelled exactly `No`,
/// else the last whose label starts with `No` and has no `,` as its third
/// character, which a stale redraw leaves (`Nohift+tab)`) and `No, and
/// tell …` is not.
fn deny_option(prompt: &ChatPrompt) -> Option<u32> {
    labelled(prompt, DENY_LABEL).or_else(|| {
        prompt
            .options
            .iter()
            .rev()
            .find(|option| {
                let label = option.label.trim();
                label.starts_with(DENY_LABEL) && !label.starts_with("No,")
            })
            .map(|option| option.number)
    })
}

fn allow_once_option(prompt: &ChatPrompt) -> Option<u32> {
    labelled(prompt, ALLOW_ONCE_LABEL)
}

/// The number of the option the screen reads as "don't ask again": the one
/// whose label ends with the rule it saves; `None` when the dialog offers
/// none.
fn always_allow_option(prompt: &ChatPrompt) -> Option<u32> {
    let rule = prompt.always_allow_tip.as_deref()?;
    let once = allow_once_option(prompt);
    prompt
        .options
        .iter()
        .find(|option| Some(option.number) != once && option.label.trim_end().ends_with(rule))
        .map(|option| option.number)
}

/// The refusal of an answer the Dashboard does not offer for the prompt.
fn not_this_prompt() -> TypeRefusal {
    TypeRefusal {
        code: INVALID_REQUEST,
        message: NOT_THIS_DIALOG.to_owned(),
    }
}

/// One session's drawer detail: its first prompt as last read, when it
/// started, its members' worktrees and what they did since it started. An
/// unknown session is refused with the request's id.
async fn session_detail(
    hub: &Hub,
    session_id: String,
    request_id: Option<String>,
) -> DaemonMessage {
    let Some(record) = hub.sessions.get(&session_id) else {
        return DaemonMessage::Error {
            message: format!("unknown session: {session_id}"),
            request_id,
            code: Some(protocol::error_codes::NOT_FOUND.to_owned()),
        };
    };
    let (members, started_at, lines) = {
        let record = lock(&record);
        let lines = record
            .summary
            .as_ref()
            .map(|summary| summary.lines.clone())
            .unwrap_or_default();
        (record.members.clone(), record.started_at, lines)
    };
    let prompt = hub.dashboard.prompt(&session_id);
    let bases = member_bases(hub, &members).await;
    let mut work = hub
        .dashboard
        .recent_work(&members, &bases, started_at)
        .await;
    work.issues_done = hub.dashboard.issues_done(&session_id, started_at);
    let worktrees = members
        .into_iter()
        .map(|member| member.worktree_path)
        .collect();
    DaemonMessage::SessionDetail {
        prompt,
        session_id,
        lines,
        work,
        started_at: Some(started_at),
        worktrees,
        request_id,
    }
}

/// The ref each of `members`' repos cuts new worktrees from, resolved as a
/// spawn resolves it for a create; `None` for a member that kept no start
/// commit or whose repo is no longer registered.
async fn member_bases(hub: &Hub, members: &[protocol::SessionMember]) -> Vec<Option<String>> {
    let repos = hub.state.with_persisted(|s| s.repos.clone());
    let mut bases = Vec::with_capacity(members.len());
    for member in members {
        let repo = repos
            .iter()
            .find(|repo| repo.id == member.repo_id)
            .filter(|_| member.start_sha.is_some());
        bases.push(match repo {
            Some(repo) => {
                Some(crate::spawn_plan::resolve_base_for_create(&hub.state, repo, None).await)
            }
            None => None,
        });
    }
    bases
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "tests assert preconditions with expect")]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;

    use agent_api::ActivitySnapshot;
    use chrono::Utc;
    use protocol::{
        ActivitySegment, AgentKind, ClientMessage, DaemonMessage, DayTotals, LinearIssue,
        RecentWork, SegmentActivity, SegmentKind, SessionFacts, SessionMember, SessionStatus,
        WorkTotals,
    };
    use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc, watch};

    use crate::activity_log;
    use crate::dashboard::test_support::Script;
    use crate::dashboard::{Dashboard, TICK};
    use crate::linear::test_support::{Fake, batch_reply, context_reply, keyed};
    use crate::server::connection::{AuthKind, ConnCtx, FetchRegistry, PtyLane};
    use crate::server::dispatch;
    use crate::server::linear::{LinearHub, REFRESH_TICK, spawn_refresh};
    use crate::server::test_support::{
        HANG_GUARD, ScratchDir, drain, git_init, git_ok, hello, idle_record, loopback_ws_client,
        next_message, test_hub, ws_next, ws_send,
    };
    use crate::server::{Hub, StateEvent};
    use crate::session::SessionRecord;

    /// One test connection: its id and the queue its messages land on.
    struct Conn {
        id: u64,
        out_tx: mpsc::UnboundedSender<DaemonMessage>,
        rx: mpsc::UnboundedReceiver<DaemonMessage>,
    }

    fn conn(id: u64) -> Conn {
        let (out_tx, rx) = mpsc::unbounded_channel();
        Conn { id, out_tx, rx }
    }

    async fn send(hub: &Hub, conn: &Conn, msg: ClientMessage) {
        let (file_tx, _file_rx) = mpsc::channel(1);
        let pty_lane: Arc<PtyLane> = Arc::default();
        let fetches: FetchRegistry = Arc::new(AsyncMutex::new(HashMap::new()));
        let local = AuthKind::Local;
        let ctx = ConnCtx {
            out_tx: &conn.out_tx,
            file_tx: &file_tx,
            pty_lane: &pty_lane,
            fetches: &fetches,
            tails: &Arc::default(),
            client_id: "c1",
            client_name: None,
            connection: conn.id,
            auth: &local,
        };
        dispatch(hub, msg, &ctx).await.expect("dispatch succeeds");
    }

    /// The facts of every `DashboardFacts` waiting on `conn`, one list per
    /// message.
    fn facts_messages(conn: &mut Conn) -> Vec<Vec<SessionFacts>> {
        drain(&mut conn.rx)
            .into_iter()
            .filter_map(|message| match message {
                DaemonMessage::DashboardFacts { facts, .. } => Some(facts),
                _ => None,
            })
            .collect()
    }

    /// The day totals of every `DashboardFacts` waiting on `conn`, one list per
    /// message.
    fn day_totals(conn: &mut Conn) -> Vec<DayTotals> {
        drain(&mut conn.rx)
            .into_iter()
            .filter_map(|message| match message {
                DaemonMessage::DashboardFacts { totals, .. } => Some(totals),
                _ => None,
            })
            .collect()
    }

    /// Every `ActivityTracks` message waiting on `conn`, as its hours and its
    /// segments.
    fn tracks_messages(conn: &mut Conn) -> Vec<(u32, Vec<ActivitySegment>)> {
        drain(&mut conn.rx)
            .into_iter()
            .filter_map(|message| match message {
                DaemonMessage::ActivityTracks {
                    hours, segments, ..
                } => Some((hours, segments)),
                _ => None,
            })
            .collect()
    }

    fn ids(facts: &[SessionFacts]) -> Vec<&str> {
        facts
            .iter()
            .map(|facts| facts.session_id.as_str())
            .collect()
    }

    /// The Dashboard's handles on `hub`: its Linear hub, and `runs`.
    fn handles(
        hub: &Hub,
        runs: Option<Arc<crate::dispatch_runs::DispatchRuns>>,
    ) -> crate::dashboard::Handles {
        crate::dashboard::Handles {
            runs,
            linear: Arc::clone(&hub.linear),
        }
    }

    /// [`scripted_hub`] whose Linear client posts to a fake with a key, the
    /// team keys (`RT`, at `acme`) already fetched; the fake, for more
    /// replies.
    async fn scripted_linear_hub(tag: &str) -> (Hub, ScratchDir, Script, Fake) {
        let (mut hub, scratch) = test_hub(tag);
        let fake = Fake::with(vec![Ok(context_reply(&["RT"], "acme"))]);
        let mut client = keyed(&fake);
        client
            .refresh_context(Utc::now())
            .await
            .expect("the context parses");
        hub.linear = LinearHub::with_client(client);
        let script = Script::default();
        hub.dashboard = Dashboard::with_reader_factory(
            Arc::clone(&hub.sessions),
            hub.dirs.activity_dir(),
            crate::paths::day_ledger_file(&hub.dirs),
            script.factory(),
            handles(&hub, None),
        )
        .with_pr_program(crate::dashboard::pr::NO_PROGRAM);
        (hub, scratch, script, fake)
    }

    /// The identifiers the last issue request `fake` was sent asked for,
    /// sorted.
    fn last_asked(fake: &Fake) -> Vec<String> {
        let requests = fake.requests();
        let last = requests.last().expect("an issue request was sent");
        let mut asked: Vec<String> = last["variables"]
            .as_object()
            .expect("the request carries variables")
            .values()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect();
        asked.sort();
        asked
    }

    /// The next `LinearIssues` broadcast on `events`, skipping every other
    /// event.
    async fn next_issues(events: &mut broadcast::Receiver<StateEvent>) -> Vec<LinearIssue> {
        tokio::time::timeout(HANG_GUARD, async {
            loop {
                if let StateEvent::LinearIssues(issues) =
                    events.recv().await.expect("the state stream is open")
                {
                    return issues;
                }
            }
        })
        .await
        .expect("issues are broadcast")
    }

    /// Run one 5-minute Linear refresh on a paused clock, answered with the
    /// context and then `reply`'s issues; the issues it broadcast.
    async fn one_refresh(hub: &Hub, fake: &Fake, reply: &[&str]) -> Vec<LinearIssue> {
        tokio::time::pause();
        fake.push(Ok(context_reply(&["RT"], "acme")));
        let reply: Vec<String> = reply.iter().map(|id| (*id).to_owned()).collect();
        fake.push(Ok(batch_reply(&reply)));
        let mut events = hub.state_events.subscribe();
        let (_clients_tx, clients_rx) = watch::channel(1usize);
        let refresh = spawn_refresh(hub, clients_rx);
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(REFRESH_TICK).await;
        let issues = next_issues(&mut events).await;
        refresh.abort();
        tokio::time::resume();
        issues
    }

    /// A hub whose Dashboard reads through a script.
    fn scripted_hub(tag: &str) -> (Hub, ScratchDir, Script) {
        let (mut hub, scratch) = test_hub(tag);
        let script = Script::default();
        hub.dashboard = Dashboard::with_reader_factory(
            Arc::clone(&hub.sessions),
            hub.dirs.activity_dir(),
            crate::paths::day_ledger_file(&hub.dirs),
            script.factory(),
            handles(&hub, None),
        )
        .with_pr_program(crate::dashboard::pr::NO_PROGRAM);
        (hub, scratch, script)
    }

    /// [`scripted_hub`] whose Dashboard follows a fresh `DispatchRuns`, which
    /// it returns too.
    fn scripted_hub_with_runs(
        tag: &str,
    ) -> (
        Hub,
        ScratchDir,
        Script,
        Arc<crate::dispatch_runs::DispatchRuns>,
    ) {
        let (mut hub, scratch) = test_hub(tag);
        let script = Script::default();
        let runs = crate::dispatch_runs::DispatchRuns::new();
        hub.dashboard = Dashboard::with_reader_factory(
            Arc::clone(&hub.sessions),
            hub.dirs.activity_dir(),
            crate::paths::day_ledger_file(&hub.dirs),
            script.factory(),
            handles(&hub, Some(Arc::clone(&runs))),
        )
        .with_pr_program(crate::dashboard::pr::NO_PROGRAM);
        (hub, scratch, script, runs)
    }

    /// [`scripted_hub`] whose Dashboard draws the gate holds `history` reads.
    fn scripted_hub_with_gate_history(
        tag: &str,
        history: crate::gate_state::HistorySource,
    ) -> (Hub, ScratchDir, Script) {
        let (mut hub, scratch) = test_hub(tag);
        let script = Script::default();
        hub.dashboard = Dashboard::with_reader_factory(
            Arc::clone(&hub.sessions),
            hub.dirs.activity_dir(),
            crate::paths::day_ledger_file(&hub.dirs),
            script.factory(),
            handles(&hub, None),
        )
        .with_pr_program(crate::dashboard::pr::NO_PROGRAM)
        .with_gate_history(history);
        (hub, scratch, script)
    }

    /// [`scripted_hub`] whose Dashboard draws the gate rows `read` gives.
    fn scripted_hub_with_gate_state(
        tag: &str,
        read: crate::dashboard::GateStateSource,
    ) -> (Hub, ScratchDir, Script) {
        let (mut hub, scratch) = test_hub(tag);
        let script = Script::default();
        hub.dashboard = Dashboard::with_reader_factory(
            Arc::clone(&hub.sessions),
            hub.dirs.activity_dir(),
            crate::paths::day_ledger_file(&hub.dirs),
            script.factory(),
            handles(&hub, None),
        )
        .with_pr_program(crate::dashboard::pr::NO_PROGRAM)
        .with_gate_state(read);
        (hub, scratch, script)
    }

    /// A gate state with one heavy slot 1 held by `claim`, and nothing else.
    fn gate_state_with_claim(claim: protocol::GateClaim) -> protocol::GateState {
        protocol::GateState {
            now: Some(Utc::now()),
            machine: "TESTBOX".to_owned(),
            processors: 8,
            critical: None,
            queue: Vec::new(),
            pools: vec![protocol::GatePool {
                kind: protocol::GateSlotKind::Heavy,
                count: 2,
                default: 2,
                set: None,
                problem: None,
                slots: vec![protocol::GateSlot {
                    index: 1,
                    name: "gate-heavy-1".to_owned(),
                    state: protocol::GateSlotState::Busy,
                    claim: Some(claim),
                    stale: None,
                    processes: 0,
                    last_line: None,
                    critical: false,
                    extra: None,
                }],
                waiting: Vec::new(),
            }],
            remote: None,
            builders: Vec::new(),
            covered: Vec::new(),
        }
    }

    /// A path that is not a repository: the session's detail carries no
    /// work for it.
    const NOT_A_REPO: &str = "C:/work/repo";

    /// A listed session record `id` on conversation `conversation`, its one
    /// member on branch `branch` with its worktree at `worktree`.
    fn member_record(id: &str, conversation: &str, branch: &str, worktree: &str) -> SessionRecord {
        let mut record = idle_record(id);
        record.conversation_id = Some(conversation.to_owned());
        record.members = vec![SessionMember {
            repo_id: "r1".to_owned(),
            repo_name: "repo".to_owned(),
            branch: branch.to_owned(),
            worktree_path: worktree.to_owned(),
            start_sha: None,
        }];
        record
    }

    /// Add listed session `id` on conversation `conversation`, its reading
    /// carrying `tokens_in`, its one member's worktree at `worktree` on `main`.
    fn add_session(
        hub: &Hub,
        script: &Script,
        id: &str,
        conversation: &str,
        tokens_in: u64,
        worktree: &str,
    ) {
        hub.sessions
            .insert(member_record(id, conversation, "main", worktree));
        script.set(conversation, tokens(tokens_in));
    }

    /// Add listed session `id` whose one member sits on `branch`, its worktree
    /// not a repository.
    fn add_session_on_branch(
        hub: &Hub,
        script: &Script,
        id: &str,
        conversation: &str,
        branch: &str,
    ) {
        hub.sessions
            .insert(member_record(id, conversation, branch, NOT_A_REPO));
        script.set(conversation, tokens(1));
    }

    fn tokens(tokens_in: u64) -> ActivitySnapshot {
        ActivitySnapshot {
            tokens_in,
            ..ActivitySnapshot::default()
        }
    }

    fn spent(tokens_in: u64, cost_usd: f64) -> ActivitySnapshot {
        ActivitySnapshot {
            tokens_in,
            cost_usd,
            ..ActivitySnapshot::default()
        }
    }

    const ON: ClientMessage = ClientMessage::WatchDashboard { on: true };
    const OFF: ClientMessage = ClientMessage::WatchDashboard { on: false };

    #[tokio::test]
    async fn a_new_watcher_gets_every_sessions_facts_at_once() {
        let (hub, _scratch, script) = scripted_hub("dash-at-once");
        add_session(&hub, &script, "s1", "conv1", 11, NOT_A_REPO);
        add_session(&hub, &script, "s2", "conv2", 22, NOT_A_REPO);
        let mut c1 = conn(1);
        send(&hub, &c1, ON).await;
        let messages = facts_messages(&mut c1);
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert_eq!(ids(&messages[0]), vec!["s1", "s2"]);
        let figures: Vec<u64> = messages[0].iter().map(|facts| facts.tokens_in).collect();
        assert_eq!(
            figures,
            vec![11, 22],
            "the first message carries a fresh reading"
        );
        assert_eq!(script.reads(), 2);
    }

    #[tokio::test]
    async fn a_sessions_branch_names_its_issue_in_its_facts() {
        let (hub, _scratch, script) = scripted_hub("dash-issue");
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-42-x");
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        let messages = facts_messages(&mut c1);
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert_eq!(
            messages[0][0].issue,
            Some("RT-42".to_owned()),
            "the first member's branch names the issue"
        );
    }

    #[tokio::test]
    async fn a_sessions_first_prompt_names_its_issue_in_its_facts() {
        let (hub, _scratch, script, _fake) = scripted_linear_hub("dash-prompt-issue").await;
        hub.sessions
            .insert(member_record("s1", "conv1", "main", NOT_A_REPO));
        script.set(
            "conv1",
            ActivitySnapshot {
                first_prompt: Some("/nextup RT-443 and UTF-8".to_owned()),
                ..ActivitySnapshot::default()
            },
        );
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        let messages = facts_messages(&mut c1);
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert_eq!(
            messages[0][0].issue,
            Some("RT-443".to_owned()),
            "a branch naming none leaves the first prompt's issue"
        );
    }

    #[tokio::test]
    async fn a_detected_issue_joins_the_linear_refresh_set() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-refresh-set").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-42-x");
        let c1 = conn(1);
        send(&hub, &c1, ON).await;

        let issues = one_refresh(&hub, &fake, &["RT-42"]).await;

        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(
            last_asked(&fake),
            ["RT-42"],
            "the refresh asks for the issue only the branch names"
        );
    }

    #[tokio::test]
    async fn an_ended_sessions_issue_leaves_the_refresh_set() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-refresh-ended").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-42-x");
        add_session_on_branch(&hub, &script, "s2", "conv2", "rt-43-y");
        let c1 = conn(1);
        send(&hub, &c1, ON).await;
        let mut ended = member_record("s2", "conv2", "rt-43-y", NOT_A_REPO);
        ended.status = SessionStatus::Stopped;
        ended.started_at = Utc::now() - chrono::TimeDelta::days(2);
        hub.sessions.insert(ended);
        hub.dashboard.tick(Utc::now()).await;

        let issues = one_refresh(&hub, &fake, &["RT-42"]).await;

        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(
            last_asked(&fake),
            ["RT-42"],
            "the ended session's issue is not asked for"
        );
    }

    #[tokio::test]
    async fn the_sync_age_is_the_oldest_fetch_among_listed_issues() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-sync-age").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-1-a");
        add_session_on_branch(&hub, &script, "s2", "conv2", "rt-2-b");
        add_session_on_branch(&hub, &script, "s3", "conv3", "rt-9-uncached");
        let mut events = hub.state_events.subscribe();
        tokio::time::pause();
        fake.push(Ok(batch_reply(&["RT-1".to_owned()])));
        hub.linear
            .request(&["RT-1".to_owned()], &hub.state_events)
            .await;
        let oldest = next_issues(&mut events).await[0].fetched_at;
        tokio::time::advance(Duration::from_secs(120)).await;
        fake.push(Ok(batch_reply(&["RT-2".to_owned()])));
        hub.linear
            .request(&["RT-2".to_owned()], &hub.state_events)
            .await;
        let newer = next_issues(&mut events).await[0].fetched_at;
        tokio::time::resume();
        assert!(newer > oldest, "the copies were fetched two minutes apart");
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        let synced: Vec<_> = drain(&mut c1.rx)
            .into_iter()
            .filter_map(|message| match message {
                DaemonMessage::DashboardFacts {
                    linear_synced_at, ..
                } => Some(linear_synced_at),
                _ => None,
            })
            .collect();
        assert_eq!(
            synced,
            [Some(oldest)],
            "the oldest copy's fetch; an issue with no copy counts for nothing"
        );
    }

    /// Have `hub`'s Linear hub fetch `identifier` through `fake`, and answer
    /// when its copy was fetched.
    async fn cache_issue(
        hub: &Hub,
        fake: &Fake,
        events: &mut broadcast::Receiver<StateEvent>,
        identifier: &str,
    ) -> chrono::DateTime<Utc> {
        fake.push(Ok(batch_reply(&[identifier.to_owned()])));
        hub.linear
            .request(&[identifier.to_owned()], &hub.state_events)
            .await;
        next_issues(events).await[0].fetched_at
    }

    /// The sync age of every `DashboardFacts` waiting on `conn`.
    fn synced_ages(conn: &mut Conn) -> Vec<Option<chrono::DateTime<Utc>>> {
        drain(&mut conn.rx)
            .into_iter()
            .filter_map(|message| match message {
                DaemonMessage::DashboardFacts {
                    linear_synced_at, ..
                } => Some(linear_synced_at),
                _ => None,
            })
            .collect()
    }

    /// Add session `id` on `branch` that has ended.
    fn add_ended_session(hub: &Hub, script: &Script, id: &str, conversation: &str, branch: &str) {
        let mut ended = member_record(id, conversation, branch, NOT_A_REPO);
        ended.status = SessionStatus::Stopped;
        hub.sessions.insert(ended);
        script.set(conversation, tokens(1));
    }

    #[tokio::test]
    async fn an_ended_sessions_issue_does_not_age_the_sync() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-sync-ended").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-1-a");
        add_ended_session(&hub, &script, "s2", "conv2", "rt-2-b");
        let mut events = hub.state_events.subscribe();
        tokio::time::pause();
        cache_issue(&hub, &fake, &mut events, "RT-2").await;
        tokio::time::advance(Duration::from_secs(120)).await;
        let live = cache_issue(&hub, &fake, &mut events, "RT-1").await;
        tokio::time::resume();
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        assert_eq!(
            synced_ages(&mut c1),
            [Some(live)],
            "the ended session's older copy is left out"
        );
    }

    #[tokio::test]
    async fn only_ended_sessions_naming_issues_leave_no_sync_age() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-sync-only-ended").await;
        add_ended_session(&hub, &script, "s1", "conv1", "rt-1-a");
        let mut events = hub.state_events.subscribe();
        cache_issue(&hub, &fake, &mut events, "RT-1").await;
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        assert_eq!(synced_ages(&mut c1), [None]);
    }

    #[tokio::test]
    async fn no_sync_age_while_linear_is_off() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-sync-off").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-1-a");
        let mut events = hub.state_events.subscribe();
        cache_issue(&hub, &fake, &mut events, "RT-1").await;
        hub.linear
            .set_enabled(&hub.state, false, &hub.state_events)
            .await
            .expect("the switch saves");
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        assert_eq!(
            synced_ages(&mut c1),
            [None],
            "a copy left from before the switch went off ages nothing"
        );
    }

    #[tokio::test]
    async fn a_branch_key_outside_the_team_keys_stays_out_of_the_refresh_set() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-refresh-team").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "deps/react-19");
        add_session_on_branch(&hub, &script, "s2", "conv2", "rt-42-x");
        let mut c1 = conn(1);
        send(&hub, &c1, ON).await;
        let messages = facts_messages(&mut c1);
        assert_eq!(
            messages[0][0].issue,
            Some("REACT-19".to_owned()),
            "the branch's key still names the row's issue"
        );

        one_refresh(&hub, &fake, &["RT-42"]).await;

        assert_eq!(
            last_asked(&fake),
            ["RT-42"],
            "a key of no team of the workspace is not asked for"
        );
    }

    #[tokio::test]
    async fn a_new_watcher_with_no_session_is_told_there_is_none() {
        let (hub, _scratch, _script) = scripted_hub("dash-empty");
        let mut c1 = conn(1);
        send(&hub, &c1, ON).await;
        assert_eq!(facts_messages(&mut c1), vec![Vec::<SessionFacts>::new()]);
    }

    #[tokio::test]
    async fn facts_reach_only_watchers() {
        let (hub, _scratch, script) = scripted_hub("dash-only-watchers");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        let mut watcher = conn(1);
        let mut other = conn(2);
        send(&hub, &watcher, ON).await;
        send(&hub, &other, OFF).await;
        script.set("conv1", tokens(2));
        hub.dashboard.tick(Utc::now()).await;
        let messages = facts_messages(&mut watcher);
        assert_eq!(messages.len(), 2, "{messages:?}");
        assert_eq!(messages[1][0].tokens_in, 2);
        assert!(
            drain(&mut other.rx).is_empty(),
            "a connection that never watched gets nothing"
        );
    }

    /// Have `hub`'s Linear hub fetch `identifier` through `fake` as an issue
    /// Linear reports completed at `completed_at`, and wait for its copy.
    async fn cache_done_issue(
        hub: &Hub,
        fake: &Fake,
        identifier: &str,
        completed_at: chrono::DateTime<Utc>,
    ) {
        let mut events = hub.state_events.subscribe();
        fake.push(Ok(serde_json::json!({
            "data": { "i0": crate::linear::test_support::done_issue_json(identifier, completed_at) }
        })));
        hub.linear
            .request(&[identifier.to_owned()], &hub.state_events)
            .await;
        let _ = next_issues(&mut events).await;
    }

    /// The issues Done of a `SessionDetail` reply; `None` for another reply.
    fn done_in_detail(reply: DaemonMessage) -> Option<Vec<protocol::WorkIssue>> {
        match reply {
            DaemonMessage::SessionDetail { work, .. } => Some(work.issues_done),
            _ => None,
        }
    }

    /// The day totals a new watcher on `hub` is sent first.
    async fn first_totals(hub: &Hub, id: u64) -> DayTotals {
        let mut watcher = conn(id);
        send(hub, &watcher, ON).await;
        let totals = day_totals(&mut watcher);
        totals.first().cloned().expect("a first DashboardFacts")
    }

    #[tokio::test]
    async fn the_day_totals_count_a_sessions_done_issue() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-issues-done").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-5-x");
        add_session_on_branch(&hub, &script, "s2", "conv2", "rt-6-y");
        let after = Utc::now() + chrono::TimeDelta::seconds(1);
        cache_done_issue(&hub, &fake, "RT-5", after).await;
        cache_done_issue(&hub, &fake, "RT-6", after - chrono::TimeDelta::hours(1)).await;

        let totals = first_totals(&hub, 1).await;

        assert_eq!(
            totals.issues_done, 1,
            "RT-5 completed after s1 started; RT-6 before s2 did"
        );
    }

    #[tokio::test]
    async fn a_reopened_issue_stays_counted() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-issues-reopened").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-5-x");
        cache_done_issue(
            &hub,
            &fake,
            "RT-5",
            Utc::now() + chrono::TimeDelta::seconds(1),
        )
        .await;
        assert_eq!(first_totals(&hub, 1).await.issues_done, 1);

        let mut events = hub.state_events.subscribe();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(120)).await;
        fake.push(Ok(batch_reply(&["RT-5".to_owned()])));
        hub.linear
            .request(&["RT-5".to_owned()], &hub.state_events)
            .await;
        let reopened = next_issues(&mut events).await;
        tokio::time::resume();
        assert_eq!(reopened[0].completed_at, None, "the copy is reopened");
        hub.dashboard.tick(Utc::now()).await;

        assert_eq!(
            first_totals(&hub, 2).await.issues_done,
            1,
            "the figure only rises"
        );
    }

    #[tokio::test]
    async fn the_drawer_lists_a_done_issue_in_recent_work() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-drawer-done").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-5-x");
        add_session_on_branch(&hub, &script, "s2", "conv2", "rt-6-y");
        let after = Utc::now() + chrono::TimeDelta::seconds(1);
        cache_done_issue(&hub, &fake, "RT-5", after).await;
        cache_done_issue(&hub, &fake, "RT-6", after - chrono::TimeDelta::hours(1)).await;
        let mut c1 = conn(1);
        send(&hub, &c1, ON).await;
        let _ = drain(&mut c1.rx);

        let reply = ask_detail(&hub, &mut c1, "s1").await;
        assert_eq!(
            done_in_detail(reply),
            Some(vec![protocol::WorkIssue {
                key: "RT-5".to_owned(),
                title: "Title of RT-5".to_owned(),
            }])
        );

        let reply = ask_detail(&hub, &mut c1, "s2").await;
        assert_eq!(
            done_in_detail(reply),
            Some(Vec::new()),
            "RT-6 completed before s2 started"
        );
    }

    /// Commit an empty change in `repo` with its author and committer dates
    /// set to `date` (RFC 3339), so a test needs no sleep for a commit time.
    fn git_commit_at(repo: &std::path::Path, message: &str, date: &str) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args([
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=Test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(["commit", "--allow-empty", "-m", message])
            .env("GIT_COMMITTER_DATE", date)
            .env("GIT_AUTHOR_DATE", date)
            .output()
            .expect("spawn git");
        assert!(out.status.success(), "git commit: {out:?}");
    }

    #[tokio::test]
    async fn an_issue_named_twenty_five_commits_back_is_still_counted() {
        let (hub, scratch, script, fake) = scripted_linear_hub("dash-commit-deep").await;
        let repo = add_git_session(&hub, &script, &scratch, "s1", chrono::TimeDelta::hours(1));
        git_ok(&repo, &["commit", "--allow-empty", "-m", "RT-77 the work"]);
        for number in 0..24 {
            let message = format!("filler {number}");
            git_ok(&repo, &["commit", "--allow-empty", "-m", message.as_str()]);
        }
        let c1 = conn(1);
        send(&hub, &c1, ON).await;

        one_refresh(&hub, &fake, &["RT-77"]).await;

        assert_eq!(
            last_asked(&fake),
            ["RT-77"],
            "a commit more than twenty back still names its issue"
        );
    }

    #[tokio::test]
    async fn a_stopped_sessions_commit_after_its_status_since_is_ignored() {
        let (hub, scratch, script, fake) = scripted_linear_hub("dash-commit-stopped").await;
        let repo = add_git_session(&hub, &script, &scratch, "s1", chrono::TimeDelta::minutes(5));
        let on_time = (Utc::now() - chrono::TimeDelta::minutes(4)).to_rfc3339();
        let late = (Utc::now() - chrono::TimeDelta::minutes(1)).to_rfc3339();
        git_commit_at(&repo, "RT-81 on time", &on_time);
        git_commit_at(&repo, "RT-80 late", &late);
        let status_since = Utc::now() - chrono::TimeDelta::minutes(2);
        // A status change stamps `status_since` itself, so the stop and the
        // time it happened are set in two updates.
        hub.sessions
            .update("s1", |record| record.status = SessionStatus::Stopped);
        hub.sessions
            .update("s1", |record| record.status_since = Some(status_since));
        add_session_on_branch(&hub, &script, "s2", "conv2", "rt-42-x");
        {
            let record = hub.sessions.get("s1").expect("s1 is registered");
            let record = crate::sync::lock(&record);
            assert_eq!(record.status, SessionStatus::Stopped);
            assert_eq!(record.status_since, Some(status_since));
        }
        let c1 = conn(1);
        send(&hub, &c1, ON).await;

        one_refresh(&hub, &fake, &["RT-81"]).await;

        assert_eq!(
            last_asked(&fake),
            ["RT-42", "RT-81"],
            "only the commit at or before the stop names its issue"
        );
    }

    /// A fresh repository under `scratch`, with one seed commit, which `hub`
    /// lists as session `id`'s one worktree on `main`, the session started
    /// `started` ago; the repository's path.
    fn add_git_session(
        hub: &Hub,
        script: &Script,
        scratch: &ScratchDir,
        id: &str,
        started: chrono::TimeDelta,
    ) -> std::path::PathBuf {
        let repo = scratch.path().join(id);
        std::fs::create_dir_all(&repo).expect("create repo dir");
        git_init(&repo);
        git_ok(&repo, &["commit", "--allow-empty", "-m", "seed"]);
        let conversation = format!("{id}-conv");
        add_session(
            hub,
            script,
            id,
            &conversation,
            1,
            repo.to_string_lossy().as_ref(),
        );
        let started_at = Utc::now() - started;
        hub.sessions
            .update(id, |record| record.started_at = started_at);
        repo
    }

    #[tokio::test]
    async fn a_commit_subject_issue_joins_the_linear_refresh_set() {
        let (hub, scratch, script, fake) = scripted_linear_hub("dash-commit-refresh").await;
        let repo = add_git_session(&hub, &script, &scratch, "s1", chrono::TimeDelta::hours(1));
        git_ok(&repo, &["commit", "--allow-empty", "-m", "RT-77 wip"]);
        let c1 = conn(1);
        send(&hub, &c1, ON).await;

        let issues = one_refresh(&hub, &fake, &["RT-77"]).await;

        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(
            last_asked(&fake),
            ["RT-77"],
            "the commit subject's issue is asked for"
        );
    }

    #[tokio::test]
    async fn a_commit_subject_issue_completed_after_start_counts_done() {
        let (hub, scratch, script, fake) = scripted_linear_hub("dash-commit-done").await;
        let repo = add_git_session(&hub, &script, &scratch, "s1", chrono::TimeDelta::hours(1));
        git_ok(&repo, &["commit", "--allow-empty", "-m", "RT-78 done"]);
        cache_done_issue(
            &hub,
            &fake,
            "RT-78",
            Utc::now() + chrono::TimeDelta::seconds(1),
        )
        .await;
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        let totals = day_totals(&mut c1);
        assert_eq!(
            totals.last().map(|totals| totals.issues_done),
            Some(1),
            "the commit subject's issue is Done: {totals:?}"
        );
        let reply = ask_detail(&hub, &mut c1, "s1").await;
        assert_eq!(
            done_in_detail(reply),
            Some(vec![protocol::WorkIssue {
                key: "RT-78".to_owned(),
                title: "Title of RT-78".to_owned(),
            }]),
            "the drawer lists the commit subject's issue"
        );
    }

    #[tokio::test]
    async fn a_commit_subject_issue_of_an_unknown_team_is_ignored() {
        let (hub, scratch, script, fake) = scripted_linear_hub("dash-commit-unknown").await;
        let repo = add_git_session(&hub, &script, &scratch, "s1", chrono::TimeDelta::hours(1));
        git_ok(&repo, &["commit", "--allow-empty", "-m", "ABC-77 wip"]);
        add_session_on_branch(&hub, &script, "s2", "conv2", "rt-42-x");
        let c1 = conn(1);
        send(&hub, &c1, ON).await;

        one_refresh(&hub, &fake, &["RT-42"]).await;

        assert_eq!(
            last_asked(&fake),
            ["RT-42"],
            "a key of no team of the workspace is not asked for"
        );
    }

    #[tokio::test]
    async fn a_commit_before_the_session_started_names_nothing() {
        let (hub, scratch, script, fake) = scripted_linear_hub("dash-commit-before").await;
        let repo = add_git_session(&hub, &script, &scratch, "s1", chrono::TimeDelta::hours(-1));
        git_ok(&repo, &["commit", "--allow-empty", "-m", "RT-79 early"]);
        add_session_on_branch(&hub, &script, "s2", "conv2", "rt-42-x");
        let c1 = conn(1);
        send(&hub, &c1, ON).await;

        one_refresh(&hub, &fake, &["RT-42"]).await;

        assert_eq!(
            last_asked(&fake),
            ["RT-42"],
            "a commit made before the session started names nothing"
        );
    }

    /// Have `hub`'s Linear hub fetch `identifier` again past its copy's
    /// freshness, as an issue completed at `completed_at`.
    async fn recache_done_issue(
        hub: &Hub,
        fake: &Fake,
        identifier: &str,
        completed_at: chrono::DateTime<Utc>,
    ) {
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(120)).await;
        cache_done_issue(hub, fake, identifier, completed_at).await;
        tokio::time::resume();
    }

    #[tokio::test]
    async fn a_stopped_sessions_completed_issue_counts() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-stopped-done").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-5-x");
        let mut c1 = conn(1);
        send(&hub, &c1, ON).await;
        let _ = drain(&mut c1.rx);
        add_ended_session(&hub, &script, "s1", "conv1", "rt-5-x");
        hub.dashboard.tick(Utc::now()).await;
        cache_done_issue(
            &hub,
            &fake,
            "RT-5",
            Utc::now() + chrono::TimeDelta::seconds(1),
        )
        .await;

        hub.dashboard.tick(Utc::now()).await;

        let totals = day_totals(&mut c1);
        assert_eq!(
            totals.last().map(|totals| totals.issues_done),
            Some(1),
            "a copy published after the stop still counts: {totals:?}"
        );
    }

    #[tokio::test]
    async fn a_stopped_sessions_issue_stays_in_the_refresh_share_until_done() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-stopped-share").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-42-x");
        add_session_on_branch(&hub, &script, "s2", "conv2", "rt-43-y");
        let c1 = conn(1);
        send(&hub, &c1, ON).await;
        add_ended_session(&hub, &script, "s1", "conv1", "rt-42-x");
        hub.dashboard.tick(Utc::now()).await;

        one_refresh(&hub, &fake, &["RT-42", "RT-43"]).await;
        assert_eq!(
            last_asked(&fake),
            ["RT-42", "RT-43"],
            "a session stopped today keeps its issue asked for"
        );

        recache_done_issue(
            &hub,
            &fake,
            "RT-42",
            Utc::now() + chrono::TimeDelta::seconds(1),
        )
        .await;
        hub.dashboard.tick(Utc::now()).await;
        one_refresh(&hub, &fake, &["RT-43"]).await;
        assert_eq!(
            last_asked(&fake),
            ["RT-43"],
            "once recorded Done, the stopped session's issue leaves the share"
        );
    }

    #[tokio::test]
    async fn the_sync_age_ignores_a_stopped_sessions_issue() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-sync-stopped").await;
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-1-a");
        add_ended_session(&hub, &script, "s2", "conv2", "rt-2-b");
        let mut events = hub.state_events.subscribe();
        tokio::time::pause();
        cache_issue(&hub, &fake, &mut events, "RT-2").await;
        tokio::time::advance(Duration::from_secs(120)).await;
        let live = cache_issue(&hub, &fake, &mut events, "RT-1").await;
        tokio::time::resume();
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        assert_eq!(
            synced_ages(&mut c1),
            [Some(live)],
            "the stopped session's issue is refreshed but does not age the sync"
        );
    }

    #[tokio::test]
    async fn the_last_unwatch_writes_a_dirty_ledger() {
        let (hub, _scratch, script, fake) = scripted_linear_hub("dash-unwatch-write").await;
        let path = crate::paths::day_ledger_file(&hub.dirs);
        add_session_on_branch(&hub, &script, "s1", "conv1", "rt-5-x");
        let after = Utc::now() + chrono::TimeDelta::seconds(1);
        cache_done_issue(&hub, &fake, "RT-5", after).await;
        let c1 = conn(1);
        send(&hub, &c1, ON).await;
        let written = std::fs::read_to_string(&path).expect("the first pass writes the ledger");
        assert!(written.contains("RT-5"), "{written}");

        add_session_on_branch(&hub, &script, "s2", "conv2", "rt-6-y");
        let after_rt6 = Utc::now() + chrono::TimeDelta::seconds(1);
        cache_done_issue(&hub, &fake, "RT-6", after_rt6).await;
        hub.dashboard.tick(Utc::now()).await;
        let written = std::fs::read_to_string(&path).expect("the ledger reads");
        assert!(
            !written.contains("RT-6"),
            "the next write waits for its interval: {written}"
        );

        send(&hub, &c1, OFF).await;

        let written = std::fs::read_to_string(&path).expect("the ledger reads");
        assert!(
            written.contains("RT-6"),
            "the last unwatch writes it: {written}"
        );
    }

    #[tokio::test]
    async fn day_totals_carry_the_days_tokens_and_cost() {
        let (hub, _scratch, script) = scripted_hub("dash-day-totals");
        add_session(&hub, &script, "s1", "conv1", 30, NOT_A_REPO);
        add_session(&hub, &script, "s2", "conv2", 12, NOT_A_REPO);
        script.set("conv1", spent(30, 0.3));
        script.set("conv2", spent(12, 0.12));
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        let totals = day_totals(&mut c1);
        assert_eq!(totals.len(), 1, "{totals:?}");
        assert_eq!(totals[0].tokens, 42, "both sessions' tokens");
        assert!(
            (totals[0].cost_usd - 0.42).abs() < 1e-9,
            "both sessions' cost: {}",
            totals[0].cost_usd
        );
        assert_eq!(totals[0].commits, 0, "neither worktree is a repository");
        assert_eq!(totals[0].issues_done, 0);
        assert_eq!(totals[0].releases, Vec::new());

        script.set("conv1", spent(40, 0.4));
        hub.dashboard.tick(Utc::now()).await;

        let totals = day_totals(&mut c1);
        assert_eq!(
            totals.len(),
            1,
            "one message carrying the raised totals: {totals:?}"
        );
        assert_eq!(totals[0].tokens, 52);
        assert!((totals[0].cost_usd - 0.52).abs() < 1e-9);
    }

    #[tokio::test]
    async fn a_watcher_gets_every_segment_on_watch() {
        let (hub, _scratch, script) = scripted_hub("dash-tracks-watch");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        let key = activity_log::session_key("s1");
        activity_log::append(
            &hub.dirs.activity_dir(),
            &key,
            Utc::now(),
            SessionStatus::Working,
        );
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        let messages = drain(&mut c1.rx);
        assert!(
            matches!(messages.first(), Some(DaemonMessage::DashboardFacts { .. })),
            "the tracks follow the facts: {messages:?}"
        );
        let tracks = messages
            .iter()
            .find_map(|message| match message {
                DaemonMessage::ActivityTracks {
                    hours, segments, ..
                } => Some((hours, segments)),
                _ => None,
            })
            .expect("the watcher is sent its tracks");
        assert_eq!(*tracks.0, 2);
        let open = tracks
            .1
            .iter()
            .rfind(|segment| segment.key == key)
            .expect("the session's newest stretch");
        assert_eq!(open.kind, SegmentKind::Session);
        assert_eq!(open.repo, "repo");
        assert_eq!(open.activity, Some(SegmentActivity::Working));
        assert_eq!(open.to, None);
    }

    #[tokio::test]
    async fn a_linked_run_nests_under_its_session() {
        let (hub, _scratch, script, runs) = scripted_hub_with_runs("dash-run-nests");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        runs.list_linked_for_test("r1", Some("conv1"));
        runs.list_linked_for_test("r2", Some("other"));
        runs.list_linked_for_test("r3", None);
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        let messages = facts_messages(&mut c1);
        let facts = messages[0]
            .iter()
            .find(|facts| facts.session_id == "s1")
            .expect("s1's facts");
        let dispatch: Vec<&protocol::AgentNode> = facts
            .agents
            .iter()
            .filter(|node| node.kind == AgentKind::Dispatch)
            .collect();
        assert_eq!(dispatch.len(), 1, "{:?}", facts.agents);
        assert_eq!(dispatch[0].key, "dispatch:r1", "a run no session claims");
    }

    #[tokio::test]
    async fn a_linked_runs_stretches_reach_activity_tracks() {
        let (hub, _scratch, script, runs) = scripted_hub_with_runs("dash-run-tracks");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        runs.list_linked_for_test("r1", Some("conv1"));
        activity_log::append(
            &hub.dirs.activity_dir(),
            &activity_log::dispatch_key("r1"),
            Utc::now(),
            SessionStatus::Working,
        );
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        let messages = tracks_messages(&mut c1);
        let segments = &messages[0].1;
        let open = segments
            .iter()
            .rfind(|segment| segment.key == "dispatch-r1")
            .expect("the run's open stretch");
        assert_eq!(open.kind, SegmentKind::Dispatch);
        assert_eq!(open.repo, "repo");
        assert_eq!(open.activity, Some(SegmentActivity::Working));
        assert_eq!(open.to, None);
        assert!(
            !segments
                .iter()
                .any(|segment| segment.key.starts_with("dispatch-r2")),
            "{segments:?}"
        );
    }

    #[tokio::test]
    async fn a_gate_hold_in_a_session_worktree_reaches_its_track() {
        let now = Utc::now();
        let started = now - Duration::from_secs(600);
        let run = crate::dashboard::tracks::test_run(
            protocol::GateRunState::Ok,
            Some("C:/work/s1"),
            Some(started),
        );
        let history: crate::gate_state::HistorySource = Arc::new(move |_repos| {
            Some(crate::gate_state::HistoryLists {
                runs: vec![run.clone()],
                open: Vec::new(),
                summary: Vec::new(),
            })
        });
        let (hub, _scratch, script) = scripted_hub_with_gate_history("dash-tracks-hold", history);
        add_session(&hub, &script, "s1", "conv1", 1, "C:/work/s1");
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        let messages = tracks_messages(&mut c1);
        let segments = &messages[0].1;
        let hold = segments
            .iter()
            .find(|segment| segment.kind == SegmentKind::Hold)
            .expect("the session's gate hold");
        assert_eq!(hold.key, activity_log::session_key("s1"));
        assert_eq!(hold.repo, "repo");
        assert_eq!(hold.label, "cargo nextest run");
        assert_eq!(hold.activity, None);
        assert_eq!(hold.from, started);
        assert_eq!(hold.to, Some(started + chrono::Duration::seconds(120)));
    }

    #[tokio::test]
    async fn a_gate_claim_in_a_session_worktree_reaches_its_facts() {
        let started = Utc::now() - Duration::from_secs(600);
        let state = gate_state_with_claim(protocol::GateClaim {
            pid: Some(42),
            started: Some(started),
            cwd: Some("C:/work/s1".to_owned()),
            command: Some("cargo nextest run".to_owned()),
            ..protocol::GateClaim::default()
        });
        let read: crate::dashboard::GateStateSource = Arc::new(move || Some(state.clone()));
        let (hub, _scratch, script) = scripted_hub_with_gate_state("dash-gate-row", read);
        add_session(&hub, &script, "s1", "conv1", 1, "C:/work/s1");
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        let messages = facts_messages(&mut c1);
        let facts = messages[0]
            .iter()
            .find(|facts| facts.session_id == "s1")
            .expect("s1's facts");
        let gate = facts
            .agents
            .iter()
            .find(|node| node.kind == AgentKind::Gate)
            .expect("s1's gate row");
        assert_eq!(gate.key, "gate:42");
        assert_eq!(gate.name, "In gate · heavy 1");
        assert_eq!(gate.task, "cargo nextest run");
        assert_eq!(gate.started_at, started);
    }

    #[tokio::test]
    async fn no_gate_state_draws_no_gate_rows() {
        let read: crate::dashboard::GateStateSource = Arc::new(|| None);
        let (hub, _scratch, script) = scripted_hub_with_gate_state("dash-gate-none", read);
        add_session(&hub, &script, "s1", "conv1", 1, "C:/work/s1");
        let mut c1 = conn(1);

        send(&hub, &c1, ON).await;

        let messages = facts_messages(&mut c1);
        let facts = messages[0]
            .iter()
            .find(|facts| facts.session_id == "s1")
            .expect("s1's facts");
        assert!(
            facts.agents.iter().all(|node| node.kind != AgentKind::Gate),
            "{:?}",
            facts.agents
        );
    }

    #[tokio::test]
    async fn a_status_change_sends_one_tracks_message() {
        let (hub, _scratch, script) = scripted_hub("dash-tracks-change");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        let key = activity_log::session_key("s1");
        let dir = hub.dirs.activity_dir();
        activity_log::append(&dir, &key, Utc::now(), SessionStatus::Working);
        let mut c1 = conn(1);
        send(&hub, &c1, ON).await;
        assert_eq!(tracks_messages(&mut c1).len(), 1, "the watch's own tracks");

        let now = Utc::now();
        activity_log::append(&dir, &key, now, SessionStatus::Stopped);
        hub.dashboard.tick(now).await;

        let messages = tracks_messages(&mut c1);
        assert_eq!(messages.len(), 1, "{messages:?}");
        let closed = messages[0]
            .1
            .iter()
            .rfind(|segment| segment.key == key)
            .expect("the closed stretch");
        assert_eq!(closed.activity, Some(SegmentActivity::Working));
        assert_eq!(closed.to, Some(now));
    }

    #[tokio::test]
    async fn an_unchanged_stretch_sends_nothing() {
        let (hub, _scratch, script) = scripted_hub("dash-tracks-unchanged");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        activity_log::append(
            &hub.dirs.activity_dir(),
            &activity_log::session_key("s1"),
            Utc::now(),
            SessionStatus::Working,
        );
        let mut c1 = conn(1);
        send(&hub, &c1, ON).await;
        assert_eq!(tracks_messages(&mut c1).len(), 1);

        let fixed = Utc::now();
        hub.dashboard.tick(fixed).await;
        hub.dashboard.tick(fixed + Duration::from_secs(2)).await;

        assert!(
            tracks_messages(&mut c1).is_empty(),
            "no stretch opened, closed or changed"
        );
    }

    #[tokio::test]
    async fn a_carried_stretch_sends_nothing_on_a_later_tick() {
        let (hub, _scratch, script) = scripted_hub("dash-tracks-carried");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        let dir = hub.dirs.activity_dir();
        let _ = activity_log::record_start(&dir, Utc::now() - Duration::from_hours(6));
        activity_log::append(
            &dir,
            &activity_log::session_key("s1"),
            Utc::now() - Duration::from_hours(3),
            SessionStatus::Working,
        );
        let mut c1 = conn(1);
        send(&hub, &c1, ON).await;
        assert_eq!(tracks_messages(&mut c1).len(), 1, "the watch's own tracks");

        let t = Utc::now();
        hub.dashboard.tick(t).await;
        hub.dashboard.tick(t + Duration::from_secs(2)).await;

        assert!(
            tracks_messages(&mut c1).is_empty(),
            "a stretch carried in from before the window does not resend"
        );
    }

    #[tokio::test]
    async fn a_non_watcher_gets_no_tracks() {
        let (hub, _scratch, script) = scripted_hub("dash-tracks-only-watchers");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        let key = activity_log::session_key("s1");
        let dir = hub.dirs.activity_dir();
        activity_log::append(&dir, &key, Utc::now(), SessionStatus::Working);
        let mut watcher = conn(1);
        let mut other = conn(2);
        send(&hub, &watcher, ON).await;
        send(&hub, &other, OFF).await;
        assert_eq!(
            tracks_messages(&mut watcher).len(),
            1,
            "the watch's own tracks"
        );

        let now = Utc::now();
        activity_log::append(&dir, &key, now, SessionStatus::Stopped);
        hub.dashboard.tick(now).await;

        assert_eq!(
            tracks_messages(&mut watcher).len(),
            1,
            "the watcher hears of the change"
        );
        assert!(
            tracks_messages(&mut other).is_empty(),
            "a connection that never watched gets no tracks"
        );
    }

    #[tokio::test]
    async fn only_changed_entries_follow() {
        let (hub, _scratch, script) = scripted_hub("dash-changed");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        add_session(&hub, &script, "s2", "conv2", 2, NOT_A_REPO);
        let mut c1 = conn(1);
        send(&hub, &c1, ON).await;
        let _ = facts_messages(&mut c1);
        script.set("conv2", tokens(3));
        hub.dashboard.tick(Utc::now()).await;
        let messages = facts_messages(&mut c1);
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert_eq!(ids(&messages[0]), vec!["s2"]);
        hub.dashboard.tick(Utc::now()).await;
        assert!(
            facts_messages(&mut c1).is_empty(),
            "a tick that changed nothing sends nothing"
        );
    }

    #[tokio::test]
    async fn a_second_watcher_gets_the_whole_set_and_the_first_only_changes() {
        let (hub, _scratch, script) = scripted_hub("dash-second");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        let mut c1 = conn(1);
        let mut c2 = conn(2);
        send(&hub, &c1, ON).await;
        let _ = facts_messages(&mut c1);
        send(&hub, &c2, ON).await;
        assert_eq!(facts_messages(&mut c2).len(), 1);
        assert!(
            facts_messages(&mut c1).is_empty(),
            "the first watcher saw no change"
        );
        assert_eq!(
            script.reads(),
            1,
            "a second watcher is served from the cache"
        );
    }

    #[tokio::test]
    async fn a_removed_session_leaves_the_facts() {
        let (hub, _scratch, script) = scripted_hub("dash-removed");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        add_session(&hub, &script, "s2", "conv2", 2, NOT_A_REPO);
        let c1 = conn(1);
        send(&hub, &c1, ON).await;
        hub.sessions.remove("s1");
        hub.dashboard.tick(Utc::now()).await;
        let mut c2 = conn(2);
        send(&hub, &c2, ON).await;
        let messages = facts_messages(&mut c2);
        assert_eq!(ids(&messages[0]), vec!["s2"]);
        assert_eq!(hub.dashboard.prompt("s1"), None);
    }

    #[tokio::test]
    async fn the_cache_empties_when_the_last_watcher_leaves() {
        let (hub, _scratch, script) = scripted_hub("dash-cache-empties");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        script.set(
            "conv1",
            ActivitySnapshot {
                first_prompt: Some("fix the login bug".to_owned()),
                ..ActivitySnapshot::default()
            },
        );
        let c1 = conn(1);
        send(&hub, &c1, ON).await;
        assert_eq!(
            hub.dashboard.prompt("s1").as_deref(),
            Some("fix the login bug")
        );
        send(&hub, &c1, OFF).await;
        assert_eq!(
            hub.dashboard.prompt("s1"),
            None,
            "an unwatch by the last watcher"
        );
        let gone = conn(2);
        send(&hub, &gone, ON).await;
        assert!(
            hub.dashboard.prompt("s1").is_some(),
            "the first watcher's pass rebuilds the cache"
        );
        drop(gone.rx);
        script.set("conv1", tokens(5));
        hub.dashboard.tick(Utc::now()).await;
        assert_eq!(
            hub.dashboard.prompt("s1"),
            None,
            "the last watcher's connection is gone"
        );
    }

    #[tokio::test]
    async fn a_new_conversation_id_builds_a_fresh_reader() {
        let (hub, _scratch, script) = scripted_hub("dash-new-conv");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        let mut c1 = conn(1);
        send(&hub, &c1, ON).await;
        hub.dashboard.tick(Utc::now()).await;
        assert_eq!(script.builds(), 1, "a reader is kept between passes");
        script.set("conv9", tokens(9));
        hub.sessions.update("s1", |record| {
            record.conversation_id = Some("conv9".to_owned());
        });
        hub.dashboard.tick(Utc::now()).await;
        assert_eq!(script.builds(), 2);
        let messages = facts_messages(&mut c1);
        assert_eq!(messages.last().expect("a change was sent")[0].tokens_in, 9);
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_read_with_no_watcher() {
        let (hub, _scratch, script) = scripted_hub("dash-no-watcher");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        let ticker = hub.dashboard.spawn_ticker();
        tokio::time::sleep(TICK * 10).await;
        hub.dashboard.tick(Utc::now()).await;
        assert_eq!(script.reads(), 0);
        let c1 = conn(1);
        send(&hub, &c1, ON).await;
        assert_eq!(script.reads(), 1, "the first watcher's own pass");
        tokio::time::sleep(TICK * 3).await;
        assert!(
            script.reads() >= 3,
            "the tick reads while watched: {}",
            script.reads()
        );
        ticker.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn unwatching_stops_the_tick() {
        let (hub, _scratch, script) = scripted_hub("dash-unwatch");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        let ticker = hub.dashboard.spawn_ticker();
        let c1 = conn(1);
        send(&hub, &c1, ON).await;
        tokio::time::sleep(TICK * 3).await;
        send(&hub, &c1, OFF).await;
        // A pass already under way when the watch ended may still finish.
        tokio::time::sleep(TICK).await;
        let settled = script.reads();
        tokio::time::sleep(TICK * 10).await;
        assert_eq!(script.reads(), settled, "no pass runs with no watcher");
        ticker.abort();
    }

    #[tokio::test]
    async fn a_closed_connection_stops_watching() {
        let (hub, _scratch) = test_hub("dash-closed");
        let mut count = hub.dashboard.watcher_count();
        let mut client = loopback_ws_client(&hub).await;
        ws_send(&mut client, &hello(&hub.auth_token, None)).await;
        ws_send(&mut client, &ON).await;
        loop {
            let message = ws_next(&mut client)
                .await
                .expect("the daemon sends the Dashboard's facts before closing");
            if matches!(message, DaemonMessage::DashboardFacts { .. }) {
                break;
            }
        }
        assert_eq!(*count.borrow_and_update(), 1);
        drop(client);
        tokio::time::timeout(
            Duration::from_secs(120),
            count.wait_for(|watchers| *watchers == 0),
        )
        .await
        .expect("the closed connection stops watching")
        .expect("the dashboard is alive");
    }

    /// Ask for `session_id`'s detail and return the reply its task sends.
    async fn ask_detail(hub: &Hub, conn: &mut Conn, session_id: &str) -> DaemonMessage {
        let ask = ClientMessage::GetSessionDetail {
            session_id: session_id.to_owned(),
            request_id: Some("d1".to_owned()),
        };
        send(hub, conn, ask).await;
        next_message(&mut conn.rx).await
    }

    #[tokio::test]
    async fn get_session_detail_answers_with_the_known_fields() {
        let (hub, _scratch, script) = scripted_hub("dash-detail");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        script.set(
            "conv1",
            ActivitySnapshot {
                first_prompt: Some("fix the login bug".to_owned()),
                ..ActivitySnapshot::default()
            },
        );
        let mut c1 = conn(1);
        send(&hub, &c1, ON).await;
        let _ = drain(&mut c1.rx);

        let reply = ask_detail(&hub, &mut c1, "s1").await;
        assert!(
            matches!(
                reply,
                DaemonMessage::SessionDetail { ref session_id, ref lines, prompt: Some(ref prompt), ref work, request_id: Some(ref id), .. }
                    if session_id == "s1" && lines.is_empty() && prompt == "fix the login bug"
                        && *work == RecentWork::default() && id == "d1"
            ),
            "{reply:?}"
        );

        let reply = ask_detail(&hub, &mut c1, "nope").await;
        assert!(
            matches!(
                reply,
                DaemonMessage::Error { ref message, request_id: Some(ref id), .. }
                    if message == "unknown session: nope" && id == "d1"
            ),
            "{reply:?}"
        );
    }

    #[tokio::test]
    async fn a_session_detail_carries_its_start_and_worktrees() {
        let (hub, _scratch, script) = scripted_hub("dash-detail-start");
        add_session(&hub, &script, "s1", "conv1", 1, NOT_A_REPO);
        let started = Utc::now() - chrono::Duration::minutes(42);
        hub.sessions
            .update("s1", |record| record.started_at = started);
        let mut c1 = conn(1);

        let reply = ask_detail(&hub, &mut c1, "s1").await;
        let (started_at, worktrees) = match reply {
            DaemonMessage::SessionDetail {
                started_at,
                worktrees,
                ..
            } => Some((started_at, worktrees)),
            _ => None,
        }
        .expect("a detail reply");
        assert_eq!(started_at, Some(started), "the record's start");
        assert_eq!(
            worktrees,
            vec![NOT_A_REPO.to_owned()],
            "the member's worktree"
        );
    }

    #[tokio::test]
    async fn get_session_detail_carries_the_sessions_recent_work() {
        let (hub, scratch, script) = scripted_hub("dash-detail-work");
        let repo = scratch.path().join("repo");
        std::fs::create_dir_all(&repo).expect("create repo dir");
        git_init(&repo);
        git_ok(&repo, &["commit", "--allow-empty", "-m", "seed"]);
        add_session(
            &hub,
            &script,
            "s1",
            "conv1",
            1,
            repo.to_string_lossy().as_ref(),
        );
        // The session started before both commits, so both are its work.
        hub.sessions.update("s1", |record| {
            record.started_at = Utc::now() - chrono::Duration::hours(1);
        });
        std::fs::write(repo.join("work.txt"), "one\n").expect("write work file");
        git_ok(&repo, &["add", "--", "work.txt"]);
        git_ok(&repo, &["commit", "-m", "the first turn"]);

        let mut c1 = conn(1);
        // The read shells out to git under its own 10 s timeout, well inside
        // the reply's hang guard.
        let reply = ask_detail(&hub, &mut c1, "s1").await;
        let work = match reply {
            DaemonMessage::SessionDetail { work, .. } => Some(work),
            _ => None,
        }
        .expect("a detail reply");
        let subjects: Vec<&str> = work.commits.iter().map(|c| c.subject.as_str()).collect();
        assert_eq!(subjects, vec!["the first turn", "seed"]);
        assert_eq!(work.files_total, 0, "the tree is clean");
        assert_eq!(
            work.landed,
            Some(WorkTotals {
                files: 1,
                added: 1,
                deleted: 0
            }),
            "the empty seed commit is the oldest commit since the start"
        );
    }

    /// `AnswerPrompt` typed into a recording PTY while the test plays the
    /// TUI, with no chat loaded.
    mod answer_prompt {
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use chrono::{DateTime, Utc};
        use protocol::error_codes::{CHAT_REFUSED, INVALID_REQUEST, NOT_FOUND};
        use protocol::{
            ChatAnswerKind, ChatPrompt, ClientMessage, DaemonMessage, PendingInput,
            PendingQuestion, PromptChoice, SessionStatus,
        };
        use tokio::sync::mpsc;

        use super::{Conn, conn, send};
        use crate::history::test_support::{FakeExit, recording_pty};
        use crate::pty::PtyHandle;
        use crate::screen::dialogs::read;
        use crate::screen::fixture_screen::screen_from;
        use crate::screen::{Screen, SharedScreen};
        use crate::server::Hub;
        use crate::server::dashboard::{PROMPT_UNREADABLE, asks, chat_answer_for, names_path};
        use crate::server::test_support::{
            HANG_GUARD, ScratchDir, drain, idle_record, next_message, test_hub,
        };
        use crate::sync::lock;
        use crate::typing_lane::Holder;
        use crate::view_drive::READ_QUIET;

        /// A permission dialog for `python -c "print(6*7)"`: 1 Yes, 2 don't
        /// ask again, 3 auto mode, 4 No.
        const PERMISSION: &str = include_str!("../screen/fixtures/c23-perm-bash.txt");
        /// One single-choice question: 1 Red, 2 Blue.
        const ONE_QUESTION: &str =
            include_str!("../screen/fixtures/v192-agent-view-ask-with-chat-about-this.txt");
        /// A multi-select question.
        const MULTI_SELECT: &str = include_str!("../screen/fixtures/v33-ask-q2-toggled.txt");
        /// Main while a turn runs, no dialog up.
        const NO_DIALOG: &str = include_str!("../screen/fixtures/c32-ask-chat.txt");
        /// An Edit's permission dialog for `calc.py`: 1 Yes, 2 accept edits,
        /// 3 No.
        const EDIT_PERMISSION: &str = include_str!("../screen/fixtures/c52-edit-perm.txt");
        /// A question long enough that the screen draws it with a gutter.
        const LONG_QUESTION: &str =
            include_str!("../screen/fixtures/v2319-ask-long-question-w120.txt");
        /// A question whose options carry previews, as Claude Code 2.1.319
        /// draws it at 120x32: labels wrapped in a left column, the preview
        /// box beside them, `n to add notes` in the footer.
        const PREVIEW_QUESTION: &str =
            include_str!("../screen/fixtures/v2319-ask-preview-w120.txt");
        /// A question taller than its 100x24 grid: the rule over its tab bar
        /// and the bar itself have scrolled off the top.
        const TALL_QUESTION: &str = include_str!("../screen/fixtures/v2319-ask-tall-100x24.txt");

        const ASKED_AT_LENGTH: &str = "Where should RT-1245 (Open a remote host's default shell in one step) go? \
            Today Open shell runs on whichever host the focused pane is on, so a remote shell \
            means focusing one of that host's panes first. The fix adds an entry that names \
            the host (likely on the sidebar's host section and in the jump palette), \
            client-only, with no daemon change. The open release, vNext, also holds RT-1241 \
            and RT-1242 (the typed-answer boxes), RT-1218's last measurement and your iPhone \
            check.";

        const GONE: &str = "the prompt is no longer up";
        const NOT_THIS: &str = "that answer does not fit the prompt on screen";

        /// The session's terminal, whose TUI the test plays.
        struct Terminal {
            pty: Arc<PtyHandle>,
            screen: SharedScreen,
            input: mpsc::UnboundedReceiver<Vec<u8>>,
            exit: FakeExit,
        }

        impl Terminal {
            /// Draw `capture` on the grid and send it as the TUI's output.
            async fn show(&self, capture: &str) {
                let bytes = draw_on(&self.screen, capture);
                self.exit.chunk(bytes).await;
            }

            /// The next write typed into the terminal.
            async fn typed(&mut self) -> Vec<u8> {
                tokio::time::timeout(HANG_GUARD, self.input.recv())
                    .await
                    .expect("hung: nothing was typed")
                    .expect("the PTY is open")
            }

            /// The writes typed and not yet read.
            fn typed_now(&mut self) -> Vec<Vec<u8>> {
                let mut writes = Vec::new();
                while let Ok(write) = self.input.try_recv() {
                    writes.push(write);
                }
                writes
            }

            /// Wait until no writer holds the typing lane.
            async fn lane_free(&self) {
                tokio::time::timeout(HANG_GUARD, async {
                    while self.pty.typing().holder().is_some() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("hung: the typing lane was never given back");
            }
        }

        /// Draw `capture` whole on `screen`, sized to fit it; the bytes that
        /// draw it.
        fn draw_on(screen: &SharedScreen, capture: &str) -> Vec<u8> {
            let rows: Vec<&str> = capture.lines().collect();
            let widest = rows.iter().map(|row| row.chars().count()).max();
            let cols = u16::try_from(widest.unwrap_or(0) + 4).expect("a capture fits a grid");
            let height = u16::try_from(rows.len() + 2).expect("a capture fits a grid");
            let bytes = format!("\x1b[H\x1b[2J{}", rows.join("\r\n")).into_bytes();
            let mut screen = lock(screen);
            screen.resize(cols, height);
            screen.feed(&bytes);
            bytes
        }

        /// Session `s1` waiting on `pending` since `since`, its terminal
        /// showing `capture`, and a connection to answer it on.
        struct Waiting {
            hub: Hub,
            _scratch: ScratchDir,
            term: Terminal,
            since: DateTime<Utc>,
            conn: Conn,
        }

        fn waiting(tag: &str, capture: &str, pending: PendingInput) -> Waiting {
            waiting_in(tag, capture, pending, None)
        }

        /// [`waiting`], the session working in `folder` when one is given.
        fn waiting_in(
            tag: &str,
            capture: &str,
            pending: PendingInput,
            folder: Option<&str>,
        ) -> Waiting {
            let (hub, scratch) = test_hub(tag);
            let (pty, input, exit) = recording_pty();
            let term = Terminal {
                pty,
                screen: Arc::new(Mutex::new(Screen::new(1, 1))),
                input,
                exit,
            };
            draw_on(&term.screen, capture);
            let since = Utc::now();
            let mut record = idle_record("s1");
            record.hook_driven = true;
            record.status = SessionStatus::AwaitingInput;
            record.status_since = Some(since);
            record.pending_input = Some(pending);
            record.worktree_paths = folder.map(str::to_owned).into_iter().collect();
            record.pty = Some(Arc::clone(&term.pty));
            record.screen = Some(Arc::clone(&term.screen));
            hub.sessions.insert(record);
            Waiting {
                hub,
                _scratch: scratch,
                term,
                since,
                conn: conn(1),
            }
        }

        impl Waiting {
            async fn answer_at(&self, since: DateTime<Utc>, choice: PromptChoice) {
                send(&self.hub, &self.conn, answer_prompt("s1", since, choice)).await;
            }

            async fn answer(&self, choice: PromptChoice) {
                self.answer_at(self.since, choice).await;
            }

            /// The answer's `Error`: its request id, code and message.
            async fn refusal(&mut self) -> (Option<String>, String, String) {
                refusal_of(next_message(&mut self.conn.rx).await)
            }

            /// The answer types `bytes`, then ends unrefused once the
            /// dialog goes.
            async fn types_and_ends(&mut self, bytes: &[u8], what: &str) {
                assert_eq!(self.term.typed().await, bytes, "{what}");
                self.term.show(NO_DIALOG).await;
                self.term.lane_free().await;
                assert!(
                    drain(&mut self.conn.rx).is_empty(),
                    "the answer was not refused"
                );
                assert!(self.term.typed_now().is_empty(), "nothing more is typed");
            }

            /// The answer is refused with `code` and `message`, and nothing
            /// is typed.
            async fn refused(&mut self, code: &str, message: &str, what: &str) {
                let (request_id, got_code, got_message) = self.refusal().await;
                assert_eq!(request_id.as_deref(), Some("a1"), "{what}");
                assert_eq!(
                    (got_code.as_str(), got_message.as_str()),
                    (code, message),
                    "{what}"
                );
                assert!(self.term.typed_now().is_empty(), "{what}: nothing is typed");
            }
        }

        fn answer_prompt(
            session_id: &str,
            since: DateTime<Utc>,
            choice: PromptChoice,
        ) -> ClientMessage {
            ClientMessage::AnswerPrompt {
                session_id: session_id.to_owned(),
                since,
                choice,
                request_id: Some("a1".to_owned()),
            }
        }

        fn refusal_of(msg: DaemonMessage) -> (Option<String>, String, String) {
            let shown = format!("{msg:?}");
            let parts = match msg {
                DaemonMessage::Error {
                    message,
                    code,
                    request_id,
                } => Some((request_id, code.unwrap_or_default(), message)),
                _ => None,
            };
            assert!(parts.is_some(), "expected an Error, got {shown}");
            parts.expect("an Error")
        }

        fn question(options: &[&str], multi_select: bool) -> PendingInput {
            PendingInput::Question {
                questions: vec![PendingQuestion {
                    question: "Pick a colour".to_owned(),
                    header: "Colour".to_owned(),
                    options: options.iter().map(|&option| option.to_owned()).collect(),
                    option_descriptions: Vec::new(),
                    multi_select,
                    preview: false,
                }],
            }
        }

        /// A pending question the hook reported as `asked`, with the long
        /// fixture's options.
        fn asked_at_length(asked: &str) -> PendingInput {
            PendingInput::Question {
                questions: vec![PendingQuestion {
                    question: asked.to_owned(),
                    header: "RT-1245".to_owned(),
                    options: vec![
                        "vNext (Recommended)".to_owned(),
                        "vNext+1".to_owned(),
                        "Backlog".to_owned(),
                    ],
                    option_descriptions: Vec::new(),
                    multi_select: false,
                    preview: false,
                }],
            }
        }

        /// The preview question's text, as the hook reported it.
        const SHAPE_PREVIEW_ASKED: &str = "bravo charlie delta echo foxtrot golf hotel india juliet kilo \
            lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india \
            juliet kilo lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf \
            hotel india juliet kilo lima mike november oscar papa alpha bravo charlie delta echo \
            foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha bravo ch?";

        /// The tall question's text, as the hook reported it.
        const SHAPE_TALL_ASKED: &str = "bravo charlie delta echo foxtrot golf hotel india juliet kilo \
            lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf hotel india \
            juliet kilo lima mike november oscar papa alpha bravo charlie delta echo foxtrot golf \
            hotel india juliet kilo lima mike november oscar papa alpha bravo charlie delta echo \
            foxtrot golf hotel india juliet kilo lima mike november oscar papa alpha bravo charlie \
            delta echo foxtrot golf hotel india juliet kilo lima mike no?";

        /// The hook's single-choice question `asked`, its `count` options
        /// labelled as the rig labelled them, and whether they carry
        /// previews.
        fn shaped(asked: &str, count: usize, preview: bool) -> PendingInput {
            PendingInput::Question {
                questions: vec![PendingQuestion {
                    question: asked.to_owned(),
                    header: "Shape".to_owned(),
                    options: (1..=count)
                        .map(|n| format!("An option label of some length {n}"))
                        .collect(),
                    option_descriptions: Vec::new(),
                    multi_select: false,
                    preview,
                }],
            }
        }

        fn bash_permission() -> PendingInput {
            PendingInput::Permission {
                tool_name: "Bash".to_owned(),
                summary: "python -c \"print(6*7)\"".to_owned(),
            }
        }

        /// The prompt `capture` shows, as the default agent reads it.
        fn prompt_on(capture: &str) -> ChatPrompt {
            let agent = agent_registry::default_agent();
            read(&agent, &screen_from(capture))
                .and_then(|screen| screen.prompt)
                .expect("the capture shows a prompt")
        }

        /// A choice's option number, or its refusal's code and message.
        type Mapped = Result<u32, (&'static str, &'static str)>;

        #[test]
        fn answer_prompt_choice_maps_to_the_option_the_screen_reads() {
            let permission = prompt_on(PERMISSION);
            let mut no_always = permission.clone();
            no_always.always_allow_tip = None;
            let question = prompt_on(ONE_QUESTION);
            let not_this = Err((INVALID_REQUEST, NOT_THIS));
            let table: [(&str, &ChatPrompt, PromptChoice, Mapped); 11] = [
                ("allow once", &permission, PromptChoice::Allow, Ok(1)),
                (
                    "don't ask again",
                    &permission,
                    PromptChoice::AllowAlways,
                    Ok(2),
                ),
                (
                    "deny is No, not Esc",
                    &permission,
                    PromptChoice::Deny,
                    Ok(4),
                ),
                (
                    "no don't-ask-again on screen",
                    &no_always,
                    PromptChoice::AllowAlways,
                    Err((CHAT_REFUSED, NOT_THIS)),
                ),
                (
                    "an option index on a permission",
                    &permission,
                    PromptChoice::Option { index: 0 },
                    not_this,
                ),
                (
                    "unknown on a permission",
                    &permission,
                    PromptChoice::Unknown,
                    not_this,
                ),
                (
                    "the first option",
                    &question,
                    PromptChoice::Option { index: 0 },
                    Ok(1),
                ),
                (
                    "the second option",
                    &question,
                    PromptChoice::Option { index: 1 },
                    Ok(2),
                ),
                (
                    "allow on a question",
                    &question,
                    PromptChoice::Allow,
                    not_this,
                ),
                (
                    "deny on a question",
                    &question,
                    PromptChoice::Deny,
                    not_this,
                ),
                (
                    "unknown on a question",
                    &question,
                    PromptChoice::Unknown,
                    not_this,
                ),
            ];
            for (what, prompt, choice, expected) in table {
                let got = chat_answer_for(choice, prompt)
                    .map_err(|refusal| (refusal.code, refusal.message));
                let expected = expected
                    .map(|number| ChatAnswerKind::Option { number })
                    .map_err(|(code, message)| (code, message.to_owned()));
                assert_eq!(got, expected, "{what}");
            }
        }

        #[tokio::test]
        async fn answer_prompt_types_the_digit_for_a_single_question() {
            let mut w = waiting(
                "dash-answer-question",
                ONE_QUESTION,
                question(&["Red", "Blue"], false),
            );
            w.answer(PromptChoice::Option { index: 1 }).await;
            w.types_and_ends(b"2", "the second option's digit").await;
        }

        #[tokio::test]
        async fn answer_prompt_types_allow_once_for_a_permission() {
            let mut w = waiting("dash-answer-allow", PERMISSION, bash_permission());
            w.answer(PromptChoice::Allow).await;
            w.types_and_ends(b"1", "the Yes option's digit").await;
            let record = w.hub.sessions.get("s1").expect("s1 is registered");
            assert_eq!(
                lock(&record).pending_input,
                None,
                "the dialog's going clears the prompt"
            );
        }

        #[tokio::test]
        async fn answer_prompt_types_the_deny_digit() {
            let mut w = waiting("dash-answer-deny", PERMISSION, bash_permission());
            w.answer(PromptChoice::Deny).await;
            w.types_and_ends(b"4", "the No option's digit, not Esc")
                .await;
        }

        #[tokio::test]
        async fn answer_prompt_refuses_a_changed_status_since() {
            let mut w = waiting("dash-answer-since", PERMISSION, bash_permission());
            let earlier = w.since - chrono::Duration::seconds(1);
            w.answer_at(earlier, PromptChoice::Allow).await;
            w.refused(CHAT_REFUSED, GONE, "an older status_since").await;
        }

        #[tokio::test]
        async fn answer_prompt_refuses_a_missing_dialog() {
            let mut w = waiting("dash-answer-no-dialog", NO_DIALOG, bash_permission());
            w.answer(PromptChoice::Allow).await;
            w.refused(CHAT_REFUSED, PROMPT_UNREADABLE, "no dialog on screen")
                .await;

            let mut w = waiting(
                "dash-answer-other-dialog",
                PERMISSION,
                question(&["Red", "Blue"], false),
            );
            w.answer(PromptChoice::Option { index: 0 }).await;
            w.refused(
                CHAT_REFUSED,
                PROMPT_UNREADABLE,
                "a permission dialog for a question",
            )
            .await;
        }

        #[tokio::test]
        async fn answer_prompt_offers_nothing_for_an_open_transcript_overlay() {
            let transcript =
                include_str!("../screen/fixtures/claude--v2330-transcript-overlay.txt");
            let mut w = waiting("dash-answer-transcript", transcript, bash_permission());
            w.answer(PromptChoice::Allow).await;
            w.refused(
                CHAT_REFUSED,
                PROMPT_UNREADABLE,
                "an overlay's Close is no answer to the pending call",
            )
            .await;
        }

        #[tokio::test]
        async fn answer_prompt_refuses_a_multi_select() {
            let mut w = waiting(
                "dash-answer-multi",
                MULTI_SELECT,
                question(&["add", "mul", "edge cases", "property tests"], true),
            );
            w.answer(PromptChoice::Option { index: 0 }).await;
            w.refused(INVALID_REQUEST, NOT_THIS, "a multi-select question")
                .await;
        }

        #[tokio::test]
        async fn answer_prompt_refuses_an_unknown_choice() {
            let mut w = waiting("dash-answer-unknown", PERMISSION, bash_permission());
            w.answer(PromptChoice::Unknown).await;
            w.refused(
                INVALID_REQUEST,
                NOT_THIS,
                "a choice this build does not know",
            )
            .await;
        }

        #[tokio::test]
        async fn answer_prompt_works_without_a_chat_mirror() {
            let mut w = waiting("dash-answer-no-mirror", PERMISSION, bash_permission());
            assert_eq!(
                w.hub.chat_mirror.current_prompt("s1"),
                None,
                "no connection loads the chat"
            );
            w.answer(PromptChoice::Allow).await;
            w.types_and_ends(b"1", "the Yes option's digit").await;
        }

        #[tokio::test]
        async fn answer_prompt_refusal_carries_the_request_id() {
            let mut w = waiting("dash-answer-request-id", PERMISSION, bash_permission());
            send(
                &w.hub,
                &w.conn,
                answer_prompt("nope", w.since, PromptChoice::Allow),
            )
            .await;
            w.refused(
                NOT_FOUND,
                "unknown session: nope",
                "an unknown session, refused at once",
            )
            .await;
            w.answer_at(w.since + chrono::Duration::seconds(1), PromptChoice::Allow)
                .await;
            w.refused(
                CHAT_REFUSED,
                GONE,
                "a newer status_since, refused by the task",
            )
            .await;
        }

        /// The clock is paused so the steps run in timer order alone: the
        /// answer passes its checks, reads the screen and waits for the lane
        /// well inside the test's sleep, and the lane's wait outlasts it.
        #[tokio::test(start_paused = true)]
        async fn answer_prompt_refuses_when_since_changes_while_waiting_for_the_lane() {
            let mut w = waiting("dash-answer-lane-since", PERMISSION, bash_permission());
            let held = w
                .term
                .pty
                .typing()
                .try_take(Holder::Injector)
                .expect("a free lane");
            w.answer(PromptChoice::Allow).await;
            tokio::time::sleep(READ_QUIET * 3).await;
            w.hub.sessions.update("s1", |record| {
                record.status_since = Some(w.since + chrono::Duration::seconds(1));
            });
            w.term.show(PERMISSION).await;
            drop(held);
            w.refused(
                CHAT_REFUSED,
                GONE,
                "an identical dialog raised while the answer waited for the lane",
            )
            .await;
        }

        #[tokio::test]
        async fn answer_prompt_refuses_a_permission_whose_screen_shows_another_command() {
            let pending = PendingInput::Permission {
                tool_name: "Bash".to_owned(),
                summary: "git push origin main".to_owned(),
            };
            let mut w = waiting("dash-answer-other-command", PERMISSION, pending);
            w.answer(PromptChoice::Allow).await;
            w.refused(
                CHAT_REFUSED,
                PROMPT_UNREADABLE,
                "the dialog asks for another command",
            )
            .await;

            let empty = PendingInput::Permission {
                tool_name: "Bash".to_owned(),
                summary: String::new(),
            };
            let mut w = waiting("dash-answer-no-summary", PERMISSION, empty);
            w.answer(PromptChoice::Allow).await;
            w.refused(
                CHAT_REFUSED,
                PROMPT_UNREADABLE,
                "a permission with no summary to match",
            )
            .await;
        }

        /// An Edit of `calc.py` awaiting its permission, the hook naming
        /// the file by `summary`.
        fn edit_permission(summary: &str) -> PendingInput {
            PendingInput::Permission {
                tool_name: "Edit".to_owned(),
                summary: summary.to_owned(),
            }
        }

        /// The Edit dialog with its third option, No, drawn as `label`.
        fn edit_permission_denied_as(label: &str) -> String {
            let drawn = EDIT_PERMISSION.replace("   3. No\n", &format!("   3. {label}\n"));
            assert_ne!(drawn, EDIT_PERMISSION, "the capture's No option is redrawn");
            drawn
        }

        #[tokio::test]
        async fn answer_prompt_allows_an_edit_whose_hook_names_the_absolute_path() {
            // Claude's PermissionRequest gives an Edit's `file_path` absolute;
            // the dialog shows it relative to the session's folder.
            let pending = edit_permission(r"C:\Users\someone\proj\calc.py");
            let mut w = waiting_in(
                "dash-answer-edit-abs",
                EDIT_PERMISSION,
                pending,
                Some(r"C:\Users\someone\proj"),
            );
            w.answer(PromptChoice::Allow).await;
            w.types_and_ends(b"1", "the Yes option's digit").await;
        }

        #[test]
        fn a_hook_path_names_the_subject_only_under_the_sessions_folder() {
            let abs = r"C:\Users\someone\proj\calc.py";
            let table: [(&str, &str, Option<&str>, &str, bool); 8] = [
                (
                    "under the folder",
                    abs,
                    Some(r"C:\Users\someone\proj"),
                    "calc.py",
                    true,
                ),
                (
                    "a drive's case",
                    abs,
                    Some(r"c:\users\SOMEONE\proj\"),
                    "calc.py",
                    true,
                ),
                (
                    "another folder",
                    abs,
                    Some(r"C:\proj\tests"),
                    "src/calc.py",
                    false,
                ),
                (
                    "a suffix only",
                    abs,
                    Some(r"C:\elsewhere"),
                    "calc.py",
                    false,
                ),
                ("no folder", abs, None, "calc.py", false),
                (
                    "an absolute subject",
                    abs,
                    None,
                    "C:/Users/someone/proj/calc.py",
                    true,
                ),
                ("a command", "cat build/out", Some(r"C:\proj"), "out", false),
                (
                    "a root path's case",
                    "/home/u/Proj/calc.py",
                    Some("/home/u/proj"),
                    "calc.py",
                    false,
                ),
            ];
            for (what, summary, folder, subject, wanted) in table {
                assert_eq!(names_path(summary, folder, subject), wanted, "{what}");
            }
        }

        #[tokio::test]
        async fn answer_prompt_refuses_an_edit_of_another_absolute_path() {
            let pending = edit_permission(r"C:\elsewhere\other.py");
            let mut w = waiting_in(
                "dash-answer-edit-other",
                EDIT_PERMISSION,
                pending,
                Some(r"C:\Users\someone\proj"),
            );
            w.answer(PromptChoice::Allow).await;
            w.refused(
                CHAT_REFUSED,
                PROMPT_UNREADABLE,
                "the dialog edits another file",
            )
            .await;
        }

        #[tokio::test]
        async fn answer_prompt_denies_on_a_stale_no_label() {
            let drawn = edit_permission_denied_as("Nohift+tab)");
            let mut w = waiting("dash-answer-deny-stale", &drawn, edit_permission("calc.py"));
            w.answer(PromptChoice::Deny).await;
            w.types_and_ends(b"3", "the No option's digit under its stale label")
                .await;
        }

        #[tokio::test]
        async fn answer_prompt_never_takes_no_and_tell_claude_as_deny() {
            let drawn = edit_permission_denied_as("No, and tell Claude what to do differently");
            let mut w = waiting("dash-answer-deny-tell", &drawn, edit_permission("calc.py"));
            w.answer(PromptChoice::Deny).await;
            w.refused(CHAT_REFUSED, NOT_THIS, "no plain No on screen")
                .await;
        }

        #[tokio::test]
        async fn answer_prompt_refuses_a_question_whose_labels_differ() {
            let mut w = waiting(
                "dash-answer-other-labels",
                ONE_QUESTION,
                question(&["Red", "Green"], false),
            );
            w.answer(PromptChoice::Option { index: 0 }).await;
            w.refused(
                CHAT_REFUSED,
                PROMPT_UNREADABLE,
                "the dialog shows other options",
            )
            .await;
        }

        #[tokio::test]
        async fn answer_prompt_answers_a_preview_question_whose_labels_wrap() {
            let mut w = waiting(
                "dash-answer-preview",
                PREVIEW_QUESTION,
                shaped(SHAPE_PREVIEW_ASKED, 3, true),
            );
            w.answer(PromptChoice::Option { index: 1 }).await;
            assert_eq!(w.term.typed().await, DOWN, "Down to the second option");
            let on_second = edited(
                &edited(
                    PREVIEW_QUESTION,
                    "❯ 1. An option label of some",
                    "  1. An option label of some",
                ),
                "  2. An option label of some",
                "❯ 2. An option label of some",
            );
            w.term.show(&on_second).await;
            w.types_and_ends(ENTER, "then Enter picks the second option")
                .await;
        }

        #[tokio::test]
        async fn answer_prompt_answers_a_question_the_screen_draws_in_a_gutter() {
            let mut w = waiting(
                "dash-answer-gutter",
                LONG_QUESTION,
                asked_at_length(ASKED_AT_LENGTH),
            );
            w.answer(PromptChoice::Option { index: 0 }).await;
            w.types_and_ends(b"1", "the first option's digit").await;
        }

        /// What the answer does first: the keys it types, or the message it
        /// is refused with, whichever comes.
        async fn first_step(w: &mut Waiting) -> Result<Vec<u8>, String> {
            tokio::select! {
                typed = w.term.typed() => Ok(typed),
                msg = next_message(&mut w.conn.rx) => Err(format!("{msg:?}")),
            }
        }

        /// A question Claude Code drew 2 columns in, whose full-width rules
        /// each wrap a `──` row under themselves.
        const WRAPPED_RULE_QUESTION: &str =
            include_str!("../screen/fixtures/v2-ask-wrapped-rule-w297.txt");

        #[tokio::test]
        async fn answer_prompt_answers_a_question_whose_rule_wraps() {
            let pending = PendingInput::Question {
                questions: vec![PendingQuestion {
                    question: "\"The export button moves to the toolbar\" touches the same \
                        file as the open layout branch. Where should it land?"
                        .to_owned(),
                    header: "Pick a branch".to_owned(),
                    options: vec![
                        "Land on main now (Recommended)".to_owned(),
                        "Build it on the layout branch".to_owned(),
                        "Its own feature branch".to_owned(),
                    ],
                    option_descriptions: Vec::new(),
                    multi_select: false,
                    preview: false,
                }],
            };
            let mut w = waiting("dash-answer-wrapped-rule", WRAPPED_RULE_QUESTION, pending);
            w.answer(PromptChoice::Option { index: 0 }).await;
            assert_eq!(
                first_step(&mut w).await,
                Ok(b"1".to_vec()),
                "the first option's digit"
            );
        }

        #[tokio::test]
        async fn answer_prompt_answers_a_question_taller_than_its_grid() {
            let mut w = waiting(
                "dash-answer-tall",
                TALL_QUESTION,
                shaped(SHAPE_TALL_ASKED, 4, false),
            );
            w.answer(PromptChoice::Option { index: 0 }).await;
            assert_eq!(
                first_step(&mut w).await,
                Ok(b"1".to_vec()),
                "the first option's digit"
            );
            w.term.show(NO_DIALOG).await;
            w.term.lane_free().await;
            assert!(
                drain(&mut w.conn.rx).is_empty(),
                "the answer was not refused"
            );
            assert!(w.term.typed_now().is_empty(), "nothing more is typed");
        }

        /// A tall question whose first words have scrolled off the top: the
        /// hook's question is longer than the rows the grid still shows, so
        /// only its end is on screen.
        #[tokio::test]
        async fn answer_prompt_answers_a_tall_question_whose_head_has_scrolled_off() {
            let asked = format!("zulu yankee xray {SHAPE_TALL_ASKED}");
            let mut w = waiting(
                "dash-answer-tall-head",
                TALL_QUESTION,
                shaped(&asked, 4, false),
            );
            w.answer(PromptChoice::Option { index: 1 }).await;
            assert_eq!(
                first_step(&mut w).await,
                Ok(b"2".to_vec()),
                "the second option's digit"
            );
            w.term.show(NO_DIALOG).await;
            w.term.lane_free().await;
            assert!(
                drain(&mut w.conn.rx).is_empty(),
                "the answer was not refused"
            );
            assert!(w.term.typed_now().is_empty(), "nothing more is typed");
        }

        #[test]
        fn asks_refuses_a_barless_prompt_whose_text_is_not_the_questions_end() {
            let prompt = prompt_on(TALL_QUESTION);
            assert!(
                prompt.questions.is_empty(),
                "the tall dialog's bar is out of view"
            );
            let questions = match shaped(SHAPE_TALL_ASKED, 4, false) {
                PendingInput::Question { questions } => questions,
                _ => Vec::new(),
            };
            let question = questions.first().expect("shaped makes one question");
            assert!(
                asks(&prompt, question),
                "the visible rows are the question's end"
            );
            let mut other = question.clone();
            other.question = SHAPE_TALL_ASKED.replacen("bravo", "zulu", 1);
            assert!(
                !asks(&prompt, &other),
                "text that is not the question's end"
            );
        }

        #[tokio::test]
        async fn answer_prompt_answers_a_question_with_a_token_wrapped_across_rows() {
            let asked = ASKED_AT_LENGTH.replace("one step", "onestep");
            let mut w = waiting(
                "dash-answer-hard-wrap",
                LONG_QUESTION,
                asked_at_length(&asked),
            );
            w.answer(PromptChoice::Option { index: 0 }).await;
            w.types_and_ends(b"1", "the first option's digit").await;
        }

        const DOWN: &[u8] = b"\x1b[B";
        const ENTER: &[u8] = b"\r";

        /// `capture` with `from` replaced by `to` once, which it must hold.
        fn edited(capture: &str, from: &str, to: &str) -> String {
            assert!(capture.contains(from), "the capture shows {from:?}");
            capture.replacen(from, to, 1)
        }

        /// `capture` with `text` typed in its empty box.
        fn with_box(capture: &str, text: &str) -> String {
            let mut typed = 0;
            let rows: Vec<String> = capture
                .lines()
                .map(|row| {
                    if row.trim_end() == "❯" {
                        typed += 1;
                        format!("❯ {text}")
                    } else {
                        row.to_owned()
                    }
                })
                .collect();
            assert_eq!(typed, 1, "the capture shows one empty box");
            rows.join("\n")
        }

        #[tokio::test]
        async fn a_typed_answer_reaches_a_waiting_question() {
            let mut w = waiting(
                "dash-answer-typed",
                ONE_QUESTION,
                question(&["Red", "Blue"], false),
            );
            w.answer(PromptChoice::TypeSomething {
                text: "use mul".to_owned(),
            })
            .await;
            assert_eq!(w.term.typed().await, DOWN, "Down 1");
            assert_eq!(w.term.typed().await, DOWN, "Down 2");
            let on_row = edited(
                &edited(ONE_QUESTION, "❯ 1. Red", "  1. Red"),
                "  3. Type something.",
                "❯ 3. Type something.",
            );
            w.term.show(&on_row).await;
            assert_eq!(w.term.typed().await, b"A", "A enters vim's insert mode");
            w.term
                .show(&edited(&on_row, "❯ 3. Type something.", "❯ 3. A"))
                .await;
            assert_eq!(w.term.typed().await, b"\x7f", "Backspace takes the A back");
            w.term.show(&on_row).await;
            assert_eq!(w.term.typed().await, b"use mul", "the text, as typed");
            w.term
                .show(&edited(&on_row, "❯ 3. Type something.", "❯ 3. use mul"))
                .await;
            w.types_and_ends(ENTER, "then Enter, once the field shows the text")
                .await;
        }

        /// A question in vim's NORMAL mode: `A` enters INSERT and changes
        /// only the footer, which the parsed screen does not carry, so the
        /// screen the reader sees stays as it was; the answer is still taken.
        #[tokio::test]
        async fn a_typed_answer_lands_when_a_changes_nothing_on_screen() {
            let mut w = waiting(
                "dash-answer-typed-no-change",
                ONE_QUESTION,
                question(&["Red", "Blue"], false),
            );
            w.answer(PromptChoice::TypeSomething {
                text: "use mul".to_owned(),
            })
            .await;
            assert_eq!(w.term.typed().await, DOWN, "Down 1");
            assert_eq!(w.term.typed().await, DOWN, "Down 2");
            let on_row = edited(
                &edited(ONE_QUESTION, "❯ 1. Red", "  1. Red"),
                "  3. Type something.",
                "❯ 3. Type something.",
            );
            w.term.show(&on_row).await;
            assert_eq!(w.term.typed().await, b"A", "A enters vim's insert mode");
            w.term.show(&on_row).await;
            assert_eq!(w.term.typed().await, b"\x7f", "Backspace takes the A back");
            w.term.show(&on_row).await;
            assert_eq!(w.term.typed().await, b"use mul", "the text, as typed");
            w.term
                .show(&edited(&on_row, "❯ 3. Type something.", "❯ 3. use mul"))
                .await;
            w.types_and_ends(ENTER, "then Enter, once the field shows the text")
                .await;
        }

        #[tokio::test]
        async fn a_deny_with_text_reaches_a_waiting_permission() {
            let mut w = waiting("dash-answer-deny-text", PERMISSION, bash_permission());
            w.answer(PromptChoice::DenyWithText {
                text: "use 6*8".to_owned(),
            })
            .await;
            assert_eq!(w.term.typed().await, b"4", "the No option's digit");
            w.term.show(NO_DIALOG).await;
            assert_eq!(
                w.term.typed().await,
                b"\x1b[200~use 6*8\x1b[201~",
                "the message, once the box is back"
            );
            w.term.show(&with_box(NO_DIALOG, "use 6*8")).await;
            w.types_and_ends(ENTER, "then Enter").await;
        }

        #[tokio::test]
        async fn a_typed_answer_to_the_wrong_prompt_kind_is_refused() {
            let mut w = waiting("dash-answer-typed-perm", PERMISSION, bash_permission());
            w.answer(PromptChoice::TypeSomething {
                text: "use mul".to_owned(),
            })
            .await;
            w.refused(INVALID_REQUEST, NOT_THIS, "type something on a permission")
                .await;

            let mut w = waiting(
                "dash-answer-deny-text-question",
                ONE_QUESTION,
                question(&["Red", "Blue"], false),
            );
            w.answer(PromptChoice::DenyWithText {
                text: "use 6*8".to_owned(),
            })
            .await;
            w.refused(INVALID_REQUEST, NOT_THIS, "deny with text on a question")
                .await;
        }

        #[tokio::test]
        async fn answer_prompt_refuses_an_option_past_the_list() {
            let mut w = waiting(
                "dash-answer-past-list",
                ONE_QUESTION,
                question(&["Red", "Blue"], false),
            );
            w.answer(PromptChoice::Option { index: 2 }).await;
            w.refused(INVALID_REQUEST, NOT_THIS, "the third of two options")
                .await;
        }
    }

    /// The Dashboard header's release bars.
    mod release_progress {
        use chrono::Utc;
        use protocol::ReleaseProgress;
        use serde_json::json;

        use super::{Conn, ON, add_session_on_branch, conn, day_totals, scripted_linear_hub, send};
        use crate::linear::test_support::{counts_reply, release_counts_json, release_issue_json};
        use crate::server::Hub;
        use crate::server::linear::scan_once;
        use crate::server::test_support::ScratchDir;

        /// A watched hub with a session on `rt-5-x`, after a scan fetched its
        /// issue `RT-5`, in the release `vNext`, and that release's counts,
        /// and a Dashboard tick; the watcher.
        async fn counted(tag: &str) -> (Hub, ScratchDir, Conn) {
            let (hub, scratch, script, fake) = scripted_linear_hub(tag).await;
            add_session_on_branch(&hub, &script, "s1", "conv1", "rt-5-x");
            let watcher = conn(1);
            send(&hub, &watcher, ON).await;
            let issue = release_issue_json("RT-5", &[("rel-a", "vNext")]);
            fake.push(Ok(json!({ "data": { "i0": issue } })));
            fake.push(Ok(counts_reply(vec![release_counts_json(
                "rel-a", "vNext", 11, 18, false,
            )])));
            scan_once(&hub).await;
            hub.dashboard.tick(Utc::now()).await;
            (hub, scratch, watcher)
        }

        fn v_next() -> Vec<ReleaseProgress> {
            vec![ReleaseProgress {
                name: "vNext".to_owned(),
                done: 11,
                total: 18,
            }]
        }

        #[tokio::test]
        async fn the_day_totals_carry_release_progress() {
            let (_hub, _scratch, mut watcher) = counted("dash-release-progress").await;

            let totals = day_totals(&mut watcher);
            assert_eq!(
                totals.last().map(|totals| totals.releases.clone()),
                Some(v_next()),
                "{totals:?}"
            );
        }

        #[tokio::test]
        async fn no_release_progress_while_linear_is_off() {
            let (hub, _scratch, mut watcher) = counted("dash-release-off").await;
            let totals = day_totals(&mut watcher);
            assert_eq!(
                totals.last().map(|totals| totals.releases.clone()),
                Some(v_next())
            );

            hub.linear
                .set_enabled(&hub.state, false, &hub.state_events)
                .await
                .expect("the switch saves");
            hub.dashboard.tick(Utc::now()).await;

            let totals = day_totals(&mut watcher);
            assert_eq!(
                totals.last().map(|totals| totals.releases.clone()),
                Some(Vec::new()),
                "{totals:?}"
            );
        }
    }
}
