//! The chat requests: `LoadChat` makes the connection a loader of a session's
//! chat and answers with the chat as it stands, and `UnloadChat` ends that;
//! `LoadSummary` and `UnloadSummary` do the same for the session's summary
//! lines (see [`crate::chat_mirror`]). `ChatSend` types a message into the
//! session's terminal on a task of its own ([`crate::inject::type_message`]),
//! answering a delivered message with a `ChatSent` when it carried a
//! `request_id`; `ChatAnswer` types the keys that answer its prompt the same
//! way ([`crate::chat_answer::answer`]), answering only a refusal.
//! `ChatPullDraft` pulls the draft in the terminal's box into the chat
//! ([`crate::chat_draft::pull`]), answering the requester alone with a
//! `ChatDraft`, and `ChatSendDraft` sends that draft as it stands
//! ([`crate::inject::send_draft`]), answering only a refusal.
//! `ChatClearDraft` empties that box without reading the draft out
//! ([`crate::chat_draft::clear_draft`]), answering only a refusal.
//! `SearchFiles` lists the files of the session's folder for the composer's
//! `@` mentions ([`search_files`]), answering the requester with a
//! `FileMatches`. `ListCatalog` lists the commands and skills the session's
//! agent can invoke for the composer's `/` catalog ([`list_catalog`]),
//! answering the requester with a `Catalog`. `GetToolResult` reads one tool
//! result's whole text out of the session's transcript ([`get_tool_result`]),
//! answering the requester with a `ToolResult`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::Hub;
use super::connection::ConnCtx;
use crate::chat_mirror::LoadError;
use crate::file_fetch;
use crate::folder_pack;
use crate::git_inspect::run_git_read;
use crate::inject::{TypeTarget, check_typed_text, type_message};
use crate::sync::lock;
use crate::{chat_answer, chat_draft, inject};
use agent_api::AgentPlugin;
use protocol::error_codes::{INVALID_REQUEST, NO_SCREEN, NOT_FOUND};
use protocol::{
    AgentId, CatalogEntry, CatalogEntryKind, CatalogEntrySource, ChatAnswerKind, ClientMessage,
    DaemonMessage, FileMatch,
};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

/// Handle the chat messages `dispatch` routes here.
pub(super) fn handle(hub: &Hub, msg: ClientMessage, ctx: &ConnCtx<'_>) {
    match msg {
        ClientMessage::LoadChat {
            session_id,
            request_id,
        } => {
            let loaded =
                hub.chat_mirror
                    .load(&session_id, request_id.clone(), ctx.connection, ctx.out_tx);
            if let Err(err) = loaded {
                refuse_load(ctx, err, request_id);
            }
        }
        ClientMessage::UnloadChat { session_id } => {
            hub.chat_mirror.unload(&session_id, ctx.connection);
        }
        ClientMessage::LoadSummary {
            session_id,
            request_id,
        } => {
            let loaded = hub.chat_mirror.load_summary(
                &session_id,
                request_id.clone(),
                ctx.connection,
                ctx.out_tx,
            );
            if let Err(err) = loaded {
                refuse_load(ctx, err, request_id);
            }
        }
        ClientMessage::UnloadSummary { session_id } => {
            hub.chat_mirror.unload_summary(&session_id, ctx.connection);
        }
        ClientMessage::ChatSend {
            session_id,
            text,
            request_id,
        } => send(hub, ctx, &session_id, &text, request_id),
        ClientMessage::ChatAnswer {
            session_id,
            prompt_id,
            answer: kind,
            request_id,
        } => answer(hub, ctx, &session_id, prompt_id, kind, request_id),
        ClientMessage::ChatPullDraft {
            session_id,
            request_id,
        } => pull_draft(hub, ctx, &session_id, request_id),
        ClientMessage::ChatSendDraft {
            session_id,
            request_id,
        } => send_draft(hub, ctx, &session_id, request_id),
        ClientMessage::ChatClearDraft {
            session_id,
            request_id,
        } => clear_draft(hub, ctx, &session_id, request_id),
        ClientMessage::SearchFiles {
            session_id,
            query,
            limit,
            request_id,
        } => search_files(
            hub,
            ctx,
            FileSearch {
                session_id,
                query,
                limit,
                request_id,
            },
        ),
        ClientMessage::ListCatalog {
            session_id,
            request_id,
        } => list_catalog(hub, ctx, session_id, request_id),
        ClientMessage::GetToolResult {
            session_id,
            tool_id,
            request_id,
        } => get_tool_result(
            hub,
            ctx,
            ToolResultAsk {
                session_id,
                tool_id,
                request_id,
            },
        ),
        other => warn!(?other, "chat::handle: routed a message it does not own"),
    }
}

/// Pull the draft in `session_id`'s terminal box into the chat on a task of
/// its own, after the checks that need no waiting: the text is answered to
/// this connection alone with a `ChatDraft`, and a refusal, now or from the
/// task, with an `Error`, each carrying `request_id`.
fn pull_draft(hub: &Hub, ctx: &ConnCtx<'_>, session_id: &str, request_id: Option<String>) {
    let target = match send_target(hub, session_id) {
        Ok(target) => target,
        Err((code, message)) => return refuse(ctx.out_tx, code, message, request_id),
    };
    let out_tx = ctx.out_tx.clone();
    tokio::spawn(async move {
        match chat_draft::pull(&target, &out_tx).await {
            Ok(pulled) => {
                // The draft's text stays out of the log.
                debug!(
                    session_id = %target.session_id,
                    len = pulled.text.len(),
                    cleared = pulled.cleared,
                    "chat draft pulled"
                );
                // A closed outbox is a connection already ending.
                let _ = out_tx.send(DaemonMessage::ChatDraft {
                    session_id: target.session_id.clone(),
                    request_id,
                    text: pulled.text,
                    cleared: pulled.cleared,
                });
            }
            Err(refusal) => {
                info!(
                    session_id = %target.session_id,
                    code = refusal.code,
                    message = %refusal.message,
                    "chat draft pull refused"
                );
                refuse(&out_tx, refusal.code, refusal.message, request_id);
            }
        }
    });
}

/// Send the draft in `session_id`'s terminal box as it stands on a task of
/// its own, after the checks that need no waiting; a refusal, now or from
/// the task, is answered with an `Error` carrying `request_id`.
fn send_draft(hub: &Hub, ctx: &ConnCtx<'_>, session_id: &str, request_id: Option<String>) {
    let target = match send_target(hub, session_id) {
        Ok(target) => target,
        Err((code, message)) => return refuse(ctx.out_tx, code, message, request_id),
    };
    let out_tx = ctx.out_tx.clone();
    tokio::spawn(async move {
        if let Err(refusal) = inject::send_draft(&target).await {
            info!(
                session_id = %target.session_id,
                code = refusal.code,
                message = %refusal.message,
                "chat draft send refused"
            );
            refuse(&out_tx, refusal.code, refusal.message, request_id);
        }
    });
}

/// Clear the draft in `session_id`'s terminal box on a task of its own,
/// after the checks that need no waiting; a refusal, or a clear that left
/// part of the draft, now or from the task, is answered with an `Error`
/// carrying `request_id`.
fn clear_draft(hub: &Hub, ctx: &ConnCtx<'_>, session_id: &str, request_id: Option<String>) {
    let target = match send_target(hub, session_id) {
        Ok(target) => target,
        Err((code, message)) => return refuse(ctx.out_tx, code, message, request_id),
    };
    let out_tx = ctx.out_tx.clone();
    tokio::spawn(async move {
        match chat_draft::clear_draft(&target, &out_tx).await {
            Ok(()) => debug!(session_id = %target.session_id, "chat draft cleared"),
            Err(refusal) => {
                info!(
                    session_id = %target.session_id,
                    code = refusal.code,
                    message = %refusal.message,
                    "chat draft clear refused"
                );
                refuse(&out_tx, refusal.code, refusal.message, request_id);
            }
        }
    });
}

/// Answer the prompt `prompt_id` on `session_id`'s screen with `kind` on a
/// task of its own, after the checks that need no waiting; a refusal, now or
/// from the task, is answered with an `Error` carrying `request_id`.
fn answer(
    hub: &Hub,
    ctx: &ConnCtx<'_>,
    session_id: &str,
    prompt_id: String,
    kind: ChatAnswerKind,
    request_id: Option<String>,
) {
    let target = match send_target(hub, session_id) {
        Ok(target) => target,
        Err((code, message)) => return refuse(ctx.out_tx, code, message, request_id),
    };
    let out_tx = ctx.out_tx.clone();
    tokio::spawn(async move {
        if let Err(refusal) = chat_answer::answer(&target, &prompt_id, &kind).await {
            info!(
                session_id = %target.session_id,
                code = refusal.code,
                message = %refusal.message,
                "chat answer refused"
            );
            refuse(&out_tx, refusal.code, refusal.message, request_id);
        }
    });
}

/// Type `text` into `session_id`'s terminal on a task of its own, after the
/// checks that need no waiting; a refusal, now or from the task, is answered
/// with an `Error` carrying `request_id`, and a delivered message that had one
/// with a `ChatSent` carrying it.
fn send(hub: &Hub, ctx: &ConnCtx<'_>, session_id: &str, text: &str, request_id: Option<String>) {
    let target = match send_target(hub, session_id) {
        Ok(target) => target,
        Err((code, message)) => return refuse(ctx.out_tx, code, message, request_id),
    };
    let text = match check_typed_text(text) {
        Ok(text) => text,
        Err(why) => return refuse(ctx.out_tx, INVALID_REQUEST, why.to_owned(), request_id),
    };
    let out_tx = ctx.out_tx.clone();
    tokio::spawn(async move {
        match type_message(&target, &text).await {
            Ok(()) => {
                if let Some(request_id) = request_id {
                    let _ = out_tx.send(DaemonMessage::ChatSent {
                        session_id: target.session_id.clone(),
                        request_id,
                    });
                }
            }
            Err(refusal) => {
                info!(
                    session_id = %target.session_id,
                    code = refusal.code,
                    message = %refusal.message,
                    "chat send refused"
                );
                refuse(&out_tx, refusal.code, refusal.message, request_id);
            }
        }
    });
}

/// The terminal `session_id`'s message is typed into; the code and message
/// of the refusal when the session is unknown or has no terminal.
pub(super) fn send_target(
    hub: &Hub,
    session_id: &str,
) -> Result<TypeTarget, (&'static str, String)> {
    let record = hub
        .sessions
        .get(session_id)
        .ok_or_else(|| (NOT_FOUND, format!("unknown session: {session_id}")))?;
    let (pty, screen, agent) = {
        let record = lock(&record);
        (
            record.pty.clone(),
            record.screen.clone(),
            record.agent.clone(),
        )
    };
    let (Some(pty), Some(screen)) = (pty, screen) else {
        return Err((NO_SCREEN, "the session has no terminal".to_owned()));
    };
    Ok(TypeTarget {
        session_id: session_id.to_owned(),
        agent,
        pty,
        screen,
        sessions: Arc::clone(&hub.sessions),
        mirror: hub.chat_mirror.clone(),
    })
}

/// Answer a load that failed with `err`, carrying its `request_id`.
fn refuse_load(ctx: &ConnCtx<'_>, err: LoadError, request_id: Option<String>) {
    refuse(ctx.out_tx, err.code, err.message, request_id);
}

/// Answer a request with an `Error` of `code` and `message`, carrying its
/// `request_id`.
pub(super) fn refuse(
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
    code: &str,
    message: String,
    request_id: Option<String>,
) {
    // A closed outbox is a connection already ending.
    let _ = out_tx.send(DaemonMessage::Error {
        message,
        code: Some(code.to_owned()),
        request_id,
    });
}

/// The most matches one file-search answer carries.
const MAX_FILE_MATCHES: usize = 50;

/// What a search's walk may take on: the folder fetch's file and visit
/// limits without its byte cap, since a search reads no file.
const SEARCH_LIMITS: folder_pack::Limits = folder_pack::Limits {
    files: 20_000,
    bytes: u64::MAX,
    visits: 200_000,
};

/// How git lists a work tree for a search: tracked and untracked files, never
/// the ignored ones, each path once (without `--deduplicate` an unmerged path
/// is printed once per stage), NUL-separated so a name holding a newline or a
/// tab stays one path.
const LS_FILES: &[&str] = &[
    "ls-files",
    "-co",
    "--deduplicate",
    "--exclude-standard",
    "-z",
];

/// One `SearchFiles` request's fields.
struct FileSearch {
    session_id: String,
    query: String,
    limit: Option<u32>,
    request_id: Option<String>,
}

/// What one search asks of a session's folder.
struct SearchAsk<'a> {
    query: &'a str,
    cap: usize,
    limits: folder_pack::Limits,
}

/// One file search's answer, made off the async threads.
struct FileSearchAnswer {
    matches: Vec<FileMatch>,
    /// More matched than `matches` carries, or the walk stopped at a limit
    /// before the folder was read whole.
    truncated: bool,
}

/// Answer a `SearchFiles` request. The session's folder and agent are read
/// here, and the listing, the ranking and the agent's references are made on
/// a task of their own, since both git and the walk are slow. A session with
/// no folder, or a listing that fails, is answered with no matches.
fn search_files(hub: &Hub, ctx: &ConnCtx<'_>, request: FileSearch) {
    let FileSearch {
        session_id,
        query,
        limit,
        request_id,
    } = request;
    let Some((folder, agent)) = search_root(hub, &session_id) else {
        debug!(
            session_id = %session_id,
            "file search: the session has no folder"
        );
        let _ = ctx.out_tx.send(DaemonMessage::FileMatches {
            session_id,
            matches: Vec::new(),
            truncated: false,
            request_id,
        });
        return;
    };
    let out_tx = (*ctx.out_tx).clone();
    tokio::spawn(async move {
        let git = Handle::current();
        let joined = tokio::task::spawn_blocking(move || {
            let ask = SearchAsk {
                query: &query,
                cap: match_cap(limit),
                limits: SEARCH_LIMITS,
            };
            search_folder(&folder, &ask, &agent, &git)
        })
        .await;
        let (matches, truncated) = match joined {
            Ok(Ok(answer)) => (answer.matches, answer.truncated),
            Ok(Err(err)) => {
                warn!(
                    session_id = %session_id,
                    error = format!("{err:#}"),
                    "file search: listing the session folder failed"
                );
                (Vec::new(), false)
            }
            Err(err) => {
                warn!(
                    session_id = %session_id,
                    error = %err,
                    "file search: the search task failed"
                );
                (Vec::new(), false)
            }
        };
        // A closed outbox is a connection already ending.
        let _ = out_tx.send(DaemonMessage::FileMatches {
            session_id,
            matches,
            truncated,
            request_id,
        });
    });
}

/// Answer a `ListCatalog` request. The session's folders and agent are read
/// here, and the agent's catalog, which reads files, on a task of its own.
/// An unknown session, one with no agent (a plain shell no agent was typed
/// into), or one whose agent is not registered, is answered with no entries.
fn list_catalog(hub: &Hub, ctx: &ConnCtx<'_>, session_id: String, request_id: Option<String>) {
    let Some((roots, agent)) = catalog_roots(hub, &session_id) else {
        debug!(session_id = %session_id, "catalog: no such session, or it runs no agent");
        let _ = ctx.out_tx.send(DaemonMessage::Catalog {
            session_id,
            entries: Vec::new(),
            request_id,
        });
        return;
    };
    let out_tx = (*ctx.out_tx).clone();
    tokio::spawn(async move {
        let joined = tokio::task::spawn_blocking(move || read_catalog(&agent, &roots)).await;
        let entries = joined.unwrap_or_else(|err| {
            warn!(
                session_id = %session_id,
                error = %err,
                "catalog: the catalog task failed"
            );
            Vec::new()
        });
        // A closed outbox is a connection already ending.
        let _ = out_tx.send(DaemonMessage::Catalog {
            session_id,
            entries,
            request_id,
        });
    });
}

/// One tool-result request's parts.
#[expect(
    clippy::struct_field_names,
    reason = "each field is one id the request carries, named as the wire message names it"
)]
struct ToolResultAsk {
    session_id: String,
    tool_id: String,
    request_id: Option<String>,
}

/// Answer a `GetToolResult` request: the whole text of a tool result, read
/// from the session's transcript, else from the first transcript of a
/// conversation it forked from that holds it, on a task of its own. An unknown session,
/// one with no conversation, folder or agent, an agent that is not
/// registered, one that keeps no transcript, and a tool id its transcript
/// holds no result for, are all answered with no text.
fn get_tool_result(hub: &Hub, ctx: &ConnCtx<'_>, ask: ToolResultAsk) {
    let ToolResultAsk {
        session_id,
        tool_id,
        request_id,
    } = ask;
    let Some((plugin, paths)) = tool_result_source(hub, &session_id) else {
        debug!(
            session_id = %session_id,
            tool_id = %tool_id,
            "tool result: the session has no transcript to read it from"
        );
        let _ = ctx.out_tx.send(DaemonMessage::ToolResult {
            session_id,
            tool_id,
            text: None,
            truncated: false,
            request_id,
        });
        return;
    };
    let asked = tool_id.clone();
    let out_tx = (*ctx.out_tx).clone();
    tokio::spawn(async move {
        let joined = tokio::task::spawn_blocking(move || {
            paths
                .iter()
                .find_map(|path| plugin.tool_result_text(path, &asked))
        })
        .await;
        let (text, truncated) = joined
            .unwrap_or_else(|err| {
                warn!(
                    session_id = %session_id,
                    error = %err,
                    "tool result: the read task failed"
                );
                None
            })
            .map_or((None, false), |(text, truncated)| (Some(text), truncated));
        // A closed outbox is a connection already ending.
        let _ = out_tx.send(DaemonMessage::ToolResult {
            session_id,
            tool_id,
            text,
            truncated,
            request_id,
        });
    });
}

/// The plugin and transcript files a session's tool results are read from, in
/// the order they are tried: its conversation's, then those of the
/// conversations it forked from
/// ([`crate::session::SessionRecord::conversation_candidates`]). `None` for an
/// unknown session, one with no conversation, folder or agent, an agent that
/// is not registered, and one that keeps no transcript.
fn tool_result_source(
    hub: &Hub,
    session_id: &str,
) -> Option<(&'static dyn AgentPlugin, Vec<PathBuf>)> {
    let record = hub.sessions.get(session_id)?;
    let (agent, candidates, folder, extra_env) = {
        let record = lock(&record);
        (
            record.agent.clone(),
            Some(record.conversation_candidates()).filter(|ids| !ids.is_empty())?,
            crate::history::agent_folder(&record)?,
            record
                .spawn_config
                .as_ref()
                .map_or_default(|config| config.extra_env.clone()),
        )
    };
    let plugin = agent_registry::plugin(&agent)?;
    let rows = crate::conversations::lookup_rows(&extra_env);
    let paths: Vec<PathBuf> = candidates
        .iter()
        .filter_map(|id| plugin.transcript_path(Path::new(&folder), id, &rows))
        .collect();
    (!paths.is_empty()).then_some((plugin, paths))
}

/// The folders a session's catalog is read from and its agent: every
/// member's worktree, else the cwd, else none. `None` for an unknown
/// session and for one whose snapshot names no agent (a plain shell no agent
/// was typed into).
fn catalog_roots(hub: &Hub, session_id: &str) -> Option<(Vec<PathBuf>, AgentId)> {
    let record = hub.sessions.get(session_id)?;
    let record = lock(&record);
    let agent = record.snapshot_agent()?;
    let mut roots: Vec<PathBuf> = record
        .members
        .iter()
        .map(|member| member.worktree_path.as_str())
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .collect();
    if roots.is_empty()
        && let Some(cwd) = record
            .current_cwd
            .as_deref()
            .filter(|path| !path.is_empty())
    {
        roots.push(PathBuf::from(cwd));
    }
    Some((roots, agent))
}

/// `agent`'s catalog over `roots` and the daemon user's home, as wire
/// entries; empty for an agent that is not registered.
fn read_catalog(agent: &AgentId, roots: &[PathBuf]) -> Vec<CatalogEntry> {
    let Some(plugin) = agent_registry::plugin(agent) else {
        return Vec::new();
    };
    let home = directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf());
    let ctx = agent_api::CatalogContext {
        roots,
        home: home.as_deref(),
    };
    plugin
        .command_catalog(&ctx)
        .into_iter()
        .map(wire_entry)
        .collect()
}

/// `entry` as the wire carries it.
fn wire_entry(entry: agent_api::CatalogEntry) -> CatalogEntry {
    CatalogEntry {
        name: entry.name,
        kind: match entry.kind {
            agent_api::CatalogKind::Command => CatalogEntryKind::Command,
            agent_api::CatalogKind::Skill => CatalogEntryKind::Skill,
        },
        description: entry.description,
        source: match entry.source {
            agent_api::CatalogSource::BuiltIn => CatalogEntrySource::BuiltIn,
            agent_api::CatalogSource::User => CatalogEntrySource::User,
            agent_api::CatalogSource::Project => CatalogEntrySource::Project,
        },
        opens_terminal: entry.opens_terminal,
    }
}

/// The folder a session's file search covers and the agent whose references
/// it forms: the first member's worktree, else the cwd, the rule an
/// `UploadFile` saves into.
fn search_root(hub: &Hub, session_id: &str) -> Option<(PathBuf, AgentId)> {
    let record = hub.sessions.get(session_id)?;
    let record = lock(&record);
    let member = record
        .members
        .first()
        .map(|member| member.worktree_path.clone());
    let folder = member
        .filter(|path| !path.is_empty())
        .or_else(|| record.current_cwd.clone().filter(|path| !path.is_empty()))?;
    Some((PathBuf::from(folder), record.agent.clone()))
}

/// Everything one file search does off the async threads: the listing (git's
/// in a work tree, the walk elsewhere), the paths a folder link would put
/// outside the session folder, the ranking and the agent's references.
///
/// `git` drives the daemon's bounded git runner from this thread, so no part
/// of the search runs on a runtime worker.
fn search_folder(
    folder: &Path,
    ask: &SearchAsk<'_>,
    agent: &AgentId,
    git: &Handle,
) -> anyhow::Result<FileSearchAnswer> {
    let (paths, walk_stopped) = listed_files(folder, ask.limits, git)?;
    let (paths, truncated) = rank_matches(&paths, ask.query, ask.cap);
    Ok(FileSearchAnswer {
        matches: form_matches(paths, agent),
        truncated: truncated || walk_stopped,
    })
}

/// The files `folder` holds, `/`-separated and relative to it, beside whether
/// the walk stopped at a limit: git's own listing inside a work tree, so its
/// ignore rules apply, else the folder walk. The git listing drops what lies
/// under a link, which git would otherwise list from outside the folder.
fn listed_files(
    folder: &Path,
    limits: folder_pack::Limits,
    git: &Handle,
) -> anyhow::Result<(Vec<String>, bool)> {
    let work_tree = git
        .block_on(run_git_read(
            folder,
            &["rev-parse", "--is-inside-work-tree"],
        ))
        .is_ok_and(|answer| answer.trim() == "true");
    if !work_tree {
        return walk_files(folder, limits);
    }
    let listed = git.block_on(run_git_read(folder, LS_FILES))?;
    Ok((drop_under_links(folder, parse_listing(&listed)), false))
}

/// The files a folder that is not a git work tree holds, by the folder
/// fetch's walk with the limits a search allows, and whether the walk stopped
/// at one of them before the folder was read whole.
fn walk_files(folder: &Path, limits: folder_pack::Limits) -> anyhow::Result<(Vec<String>, bool)> {
    let root = file_fetch::confine_dir(folder, "")?;
    let (scan, stopped) =
        folder_pack::scan_stopping_short(&root, limits, &CancellationToken::new())?;
    Ok((
        scan.files.into_iter().map(|file| file.name).collect(),
        stopped,
    ))
}

/// The paths of a `git ls-files -z` answer, each once, in git's order.
fn parse_listing(listed: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    for path in listed.split('\0').filter(|path| !path.is_empty()) {
        if seen.insert(path) {
            paths.push(path.to_owned());
        }
    }
    paths
}

/// `paths` without those lying under a link inside `folder`: a link among a
/// path's folders names a folder outside the session folder, which git lists
/// from, so such a path is never served.
fn drop_under_links(folder: &Path, paths: Vec<String>) -> Vec<String> {
    let mut checked: HashMap<PathBuf, bool> = HashMap::new();
    paths
        .into_iter()
        .filter(|path| !under_a_link(folder, path, &mut checked))
        .collect()
}

/// Whether one of `path`'s folders, below `folder`, is a link. Each folder is
/// looked at once per search, `checked` holding what it read.
fn under_a_link(folder: &Path, path: &str, checked: &mut HashMap<PathBuf, bool>) -> bool {
    let mut parent = String::new();
    let mut folders = path.split('/');
    folders.next_back();
    for segment in folders {
        if !parent.is_empty() {
            parent.push('/');
        }
        parent.push_str(segment);
        if linked_folder(folder, &parent, checked) {
            return true;
        }
    }
    false
}

/// Whether the folder `parent`, relative to `folder`, is a link: read once,
/// `checked` keeping what it read.
fn linked_folder(folder: &Path, parent: &str, checked: &mut HashMap<PathBuf, bool>) -> bool {
    let path = folder.join(parent);
    if let Some(linked) = checked.get(&path) {
        return *linked;
    }
    let linked = is_link(&path);
    checked.insert(path, linked);
    linked
}

/// Whether `path` is a link: a reparse point of any kind on Windows, where a
/// junction is one, and any symlink elsewhere. A path that does not read is
/// counted as a link, so nothing it holds is listed.
fn is_link(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return true;
    };
    let linked = meta.file_type().is_symlink();
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        linked || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    };
    linked
}

/// `limit`'s cap on one answer: absent or zero counts as every match, and
/// never more than [`MAX_FILE_MATCHES`].
fn match_cap(limit: Option<u32>) -> usize {
    match limit {
        Some(count) if count > 0 => (count as usize).min(MAX_FILE_MATCHES),
        _ => MAX_FILE_MATCHES,
    }
}

/// The paths of `paths` that match `query`, best first, and whether more
/// matched than `cap` carries. A file name starting with the query ranks
/// before a path segment starting with it, which ranks before the path
/// holding it; the shorter path, then the alphabetically first, breaks a tie.
/// An empty query lists the paths alphabetically. Matching ignores case.
fn rank_matches(paths: &[String], query: &str, cap: usize) -> (Vec<String>, bool) {
    if query.is_empty() {
        let mut sorted = alphabetically(paths);
        let truncated = sorted.len() > cap;
        sorted.truncate(cap);
        return (sorted.into_iter().map(str::to_owned).collect(), truncated);
    }
    let query = query.to_lowercase();
    let mut matched: Vec<(u8, String, &str)> = paths
        .iter()
        .filter_map(|path| {
            let lowered = path.to_lowercase();
            rank_of(&lowered, &query).map(|rank| (rank, lowered, path.as_str()))
        })
        .collect();
    let truncated = matched.len() > cap;
    matched.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.2.len().cmp(&right.2.len()))
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.cmp(right.2))
    });
    matched.truncate(cap);
    (
        matched
            .into_iter()
            .map(|(_, _, path)| path.to_owned())
            .collect(),
        truncated,
    )
}

/// `paths` alphabetically, ignoring case, their own bytes breaking a tie that
/// ignores it: each path's lowercased form is made once, for the whole sort.
fn alphabetically(paths: &[String]) -> Vec<&str> {
    let mut keyed: Vec<(String, &str)> = paths
        .iter()
        .map(|path| (path.to_lowercase(), path.as_str()))
        .collect();
    keyed.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(right.1)));
    keyed.into_iter().map(|(_, path)| path).collect()
}

/// Where the lowercased `path` stands against the lowercased `query`: `0` its
/// file name starts with it, `1` a path segment starts with it, `2` the path
/// holds it, `None` not at all.
fn rank_of(lowered: &str, query: &str) -> Option<u8> {
    let name = lowered.rsplit('/').next().unwrap_or(lowered);
    if name.starts_with(query) {
        return Some(0);
    }
    if lowered.split('/').any(|segment| segment.starts_with(query)) {
        return Some(1);
    }
    lowered.contains(query).then_some(2)
}

/// `paths` as an answer's matches, each reference formed by `agent`'s plugin;
/// a session whose agent is not registered reads a file by its bare path.
fn form_matches(paths: Vec<String>, agent: &AgentId) -> Vec<FileMatch> {
    let plugin = agent_registry::plugin(agent);
    paths
        .into_iter()
        .map(|path| {
            let reference =
                plugin.map_or_else(|| path.clone(), |plugin| plugin.file_reference(&path));
            FileMatch { path, reference }
        })
        .collect()
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect and fail on an unexpected message"
)]
mod tests {
    use super::super::Hub;
    use super::super::connection::AuthKind;
    use super::super::test_support::{
        self, ScratchDir, dispatch_on, hello, idle_record, mem_session, test_hub,
    };
    use crate::chat_mirror::CHAT_REPLY_CAP;
    use crate::chat_mirror::test_lines::{answer, enqueued, live_body, prompt, stamp};
    use crate::screen::fixture_screen::screen_from;
    use crate::summarizer::service::test_support::{FAKE_NOTIFICATION, FakeCaller};
    use protocol::{
        ChatEntry, ChatPrompt, ChatPromptKind, ChatScreen, ClientMessage, DaemonMessage,
        PendingInput, PendingQuestion, SessionMode, SessionStatus, SpawnConfig, SpawnTarget,
        StretchLine, SummarizerSettings, SummarySource,
    };
    use std::collections::HashSet;
    use std::io::Write as _;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Barrier, Mutex};
    use std::time::Duration;
    use tokio::sync::mpsc;

    type Inbox = mpsc::UnboundedReceiver<DaemonMessage>;
    type Outbox = mpsc::UnboundedSender<DaemonMessage>;

    const QUESTION: &str = include_str!("../screen/fixtures/c31-ask-q1.txt");
    const PERMISSION: &str = include_str!("../screen/fixtures/c23-perm-bash.txt");
    /// The plan dialog with both `╌` rules scrolled off, which the plugin reads
    /// as a plan prompt with an empty subject and body.
    const PLAN_SCROLLED: &str = include_str!("../screen/fixtures/v51-plan-dialog-scrolled.txt");
    /// The plan dialog with its box drawn, whose body is the plan's own text.
    const PLAN_DIALOG: &str = include_str!("../screen/fixtures/v51-plan-dialog.txt");
    /// The plan text a test's hook carries.
    const PLAN_TEXT: &str =
        "Add div to calc.py\n\n1. Add a plain div to calc.py.\n2. Test division by zero.";
    /// A question taller than its 100x24 grid, whose rule and tab bar have
    /// scrolled off the top, so the plugin reads only the rows still shown.
    const TALL_QUESTION: &str = include_str!("../screen/fixtures/v2319-ask-tall-100x24.txt");

    /// A hub with one client connected, so tails read, holding Claude session
    /// `s1` in a scratch project folder whose Claude home is in the scratch
    /// dir too.
    struct Fixture {
        hub: Hub,
        folder: PathBuf,
        extra_env: Vec<(String, String)>,
        _scratch: ScratchDir,
    }

    impl Fixture {
        fn new(tag: &str, conversation: Option<&str>) -> Self {
            let (hub, scratch) = test_hub(tag);
            hub.client_count.send_replace(1);
            let folder = scratch.path().join("proj");
            std::fs::create_dir_all(&folder).expect("create the project folder");
            let home = scratch.path().join("claude-home");
            let extra_env = vec![("CLAUDE_CONFIG_DIR".to_owned(), home.display().to_string())];
            let mut record = idle_record("s1");
            record.conversation_id = conversation.map(str::to_owned);
            record.spawn_config = Some(SpawnConfig {
                target: SpawnTarget::Standalone {
                    cwd: Some(folder.display().to_string()),
                    add_dirs: Vec::new(),
                },
                mode: SessionMode::Interactive,
                dangerously_skip_permissions: false,
                agent: None,
                extra_args: Vec::new(),
                extra_env: extra_env.clone(),
            });
            hub.sessions.insert(record);
            let fixture = Self {
                hub,
                folder,
                extra_env,
                _scratch: scratch,
            };
            if let Some(conversation) = conversation {
                fixture.transcript(conversation);
            }
            fixture
        }

        /// The transcript of `conversation`, its folder made.
        fn transcript(&self, conversation: &str) -> PathBuf {
            let plugin = agent_registry::plugin(&agent_registry::default_agent())
                .expect("Claude is registered");
            let rows = crate::conversations::lookup_rows(&self.extra_env);
            let path = plugin
                .transcript_path(&self.folder, conversation, &rows)
                .expect("Claude keeps a transcript");
            std::fs::create_dir_all(path.parent().expect("a transcript has a folder"))
                .expect("create the project dir");
            path
        }

        fn append(&self, conversation: &str, lines: &[String]) {
            append_to(&self.transcript(conversation), lines);
        }

        async fn load(&self, connection: u64, out_tx: &Outbox, request_id: &str) {
            let msg = ClientMessage::LoadChat {
                session_id: "s1".to_owned(),
                request_id: Some(request_id.to_owned()),
            };
            dispatch_on(&self.hub, msg, connection, out_tx).await;
        }

        async fn unload(&self, connection: u64, out_tx: &Outbox) {
            let msg = ClientMessage::UnloadChat {
                session_id: "s1".to_owned(),
            };
            dispatch_on(&self.hub, msg, connection, out_tx).await;
        }

        async fn load_summary(&self, connection: u64, out_tx: &Outbox, request_id: &str) {
            let msg = ClientMessage::LoadSummary {
                session_id: "s1".to_owned(),
                request_id: Some(request_id.to_owned()),
            };
            dispatch_on(&self.hub, msg, connection, out_tx).await;
        }

        async fn unload_summary(&self, connection: u64, out_tx: &Outbox) {
            let msg = ClientMessage::UnloadSummary {
                session_id: "s1".to_owned(),
            };
            dispatch_on(&self.hub, msg, connection, out_tx).await;
        }

        /// [`Self::new`] with the chat mirror's lines written by a summarizer
        /// whose provider `caller` answers.
        fn with_summarizer(tag: &str, conversation: Option<&str>, caller: Arc<FakeCaller>) -> Self {
            let fixture = Self::new(tag, conversation);
            let mut settings = fixture.hub.state.summarizer_settings();
            settings.enabled = true;
            fixture
                .hub
                .state
                .set_summarizer_settings(settings)
                .expect("store the summarizer settings");
            let summarizer = test_support::test_summarizer(
                &fixture.hub.state,
                &fixture.hub.dirs,
                &fixture.hub.client_count,
                &fixture.hub.state_events,
                caller,
            );
            fixture.hub.chat_mirror.set_summarizer(summarizer);
            fixture
        }

        fn deliver(&self, body: &serde_json::Value) {
            let record = self.hub.sessions.get("s1").expect("s1 is registered");
            crate::hook_status::deliver(
                &self.hub,
                "s1",
                &record,
                crate::hook_status::HookHeaders::injected(None),
                body,
            );
        }

        /// Deliver `body` as a hook event stamped `time`, in nanoseconds
        /// since the epoch.
        fn deliver_at(&self, time: u128, body: &serde_json::Value) {
            let record = self.hub.sessions.get("s1").expect("s1 is registered");
            crate::hook_status::deliver(
                &self.hub,
                "s1",
                &record,
                crate::hook_status::HookHeaders::injected(Some(time)),
                body,
            );
        }
    }

    #[tokio::test]
    async fn get_tool_result_answers_the_full_text_and_echoes_the_request_id() {
        let fixture = Fixture::new("tool-result", Some("conv-tool-result"));
        fixture.append(
            "conv-tool-result",
            &[
                tool_call("c1", 1, "toolu_1"),
                tool_done_with("c2", 2, "toolu_1", "the whole result"),
            ],
        );
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let request = ClientMessage::GetToolResult {
            session_id: "s1".to_owned(),
            tool_id: "toolu_1".to_owned(),
            request_id: Some("req-42".to_owned()),
        };
        dispatch_on(&fixture.hub, request, 1, &out_tx).await;
        match next_message(&mut out_rx).await {
            DaemonMessage::ToolResult {
                session_id,
                tool_id,
                text,
                truncated,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(tool_id, "toolu_1");
                assert_eq!(text.as_deref(), Some("the whole result"));
                assert!(!truncated);
                assert_eq!(request_id.as_deref(), Some("req-42"));
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    }

    #[tokio::test]
    async fn get_tool_result_reads_the_original_while_the_copy_lacks_the_entry() {
        let fixture = Fixture::new("tool-result-fork", Some("conv-o"));
        fixture.append(
            "conv-o",
            &[
                tool_call("c1", 1, "toolu_1"),
                tool_done_with("c2", 2, "toolu_1", "from the original"),
            ],
        );
        fork_to(&fixture, "conv-c", &["conv-o"]);
        fixture.append("conv-c", &[user(3)]);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let request = ClientMessage::GetToolResult {
            session_id: "s1".to_owned(),
            tool_id: "toolu_1".to_owned(),
            request_id: None,
        };
        dispatch_on(&fixture.hub, request, 1, &out_tx).await;
        match next_message(&mut out_rx).await {
            DaemonMessage::ToolResult { text, .. } => {
                assert_eq!(text.as_deref(), Some("from the original"));
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    }

    #[tokio::test]
    async fn get_tool_result_answers_none_for_an_unknown_session() {
        let (hub, _scratch) = test_hub("tool-result-unknown");
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let request = ClientMessage::GetToolResult {
            session_id: "nope".to_owned(),
            tool_id: "toolu_1".to_owned(),
            request_id: Some("req-1".to_owned()),
        };
        dispatch_on(&hub, request, 1, &out_tx).await;
        match next_message(&mut out_rx).await {
            DaemonMessage::ToolResult {
                session_id,
                tool_id,
                text,
                truncated,
                request_id,
            } => {
                assert_eq!(session_id, "nope");
                assert_eq!(tool_id, "toolu_1");
                assert_eq!(text, None);
                assert!(!truncated);
                assert_eq!(request_id.as_deref(), Some("req-1"));
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    }

    /// Whether `msg` is a strip or a model, which follow a load's reply and
    /// which the tests of other messages skip.
    fn is_strip_or_model(msg: &DaemonMessage) -> bool {
        matches!(
            msg,
            DaemonMessage::ChatWork { .. } | DaemonMessage::ChatModel { .. }
        )
    }

    /// The next message that is not a `ChatWork` or a `ChatModel`: every
    /// load's reply is followed by the strip, and by the model when one is
    /// known, which the tests of other messages skip.
    async fn next_message(inbox: &mut Inbox) -> DaemonMessage {
        loop {
            let msg = test_support::next_message(inbox).await;
            if !is_strip_or_model(&msg) {
                return msg;
            }
        }
    }

    /// The messages waiting on `inbox` but the strips and the models.
    fn drain(inbox: &mut Inbox) -> Vec<DaemonMessage> {
        test_support::drain(inbox)
            .into_iter()
            .filter(|msg| !is_strip_or_model(msg))
            .collect()
    }

    /// A model's id, its label and the effort it answered with, as a
    /// `ChatModel` carries them.
    type ModelShown = (Option<String>, Option<String>, Option<String>);

    fn model_shown(msg: DaemonMessage) -> Option<ModelShown> {
        match msg {
            DaemonMessage::ChatModel {
                model,
                label,
                effort,
                ..
            } => Some((model, label, effort)),
            _ => None,
        }
    }

    /// The next `ChatModel` on `inbox`, skipping every other message.
    async fn next_model(inbox: &mut Inbox) -> ModelShown {
        loop {
            if let Some(shown) = model_shown(test_support::next_message(inbox).await) {
                return shown;
            }
        }
    }

    /// The models on `inbox` before the first message `last` matches, which
    /// it consumes.
    async fn models_until(
        inbox: &mut Inbox,
        last: impl Fn(&DaemonMessage) -> bool,
    ) -> Vec<ModelShown> {
        let mut models = Vec::new();
        loop {
            let msg = test_support::next_message(inbox).await;
            if last(&msg) {
                return models;
            }
            models.extend(model_shown(msg));
        }
    }

    /// Whether `msg` is a `Chat` or a `ChatAppend` carrying entry `id`.
    fn carries(msg: &DaemonMessage, id: &str) -> bool {
        match msg {
            DaemonMessage::Chat { entries, .. } | DaemonMessage::ChatAppend { entries, .. } => {
                entries.iter().any(|entry| id_of(entry) == id)
            }
            _ => false,
        }
    }

    /// A main-thread reply `uuid` at second `n` that names `model`.
    fn reply(uuid: &str, n: usize, model: &str) -> String {
        serde_json::json!({
            "type": "assistant", "uuid": uuid, "timestamp": stamp(n),
            "message": {"id": format!("msg-{uuid}"), "role": "assistant", "type": "message",
                "model": model, "content": [{"type": "text", "text": "Done."}]},
        })
        .to_string()
    }

    /// A main-thread reply `uuid` at second `n` that names `model` and the
    /// effort it answered with.
    fn effort_reply(uuid: &str, n: usize, model: &str, effort: &str) -> String {
        serde_json::json!({
            "type": "assistant", "uuid": uuid, "timestamp": stamp(n), "effort": effort,
            "message": {"id": format!("msg-{uuid}"), "role": "assistant", "type": "message",
                "model": model, "content": [{"type": "text", "text": "Done."}]},
        })
        .to_string()
    }

    /// A main-thread `user` record `uuid` at second `n` carrying `output` as
    /// the standard output of the command the user ran.
    fn command_output(uuid: &str, n: usize, output: &str) -> String {
        serde_json::json!({
            "type": "user", "uuid": uuid, "timestamp": stamp(n),
            "message": {"role": "user",
                "content": format!("<local-command-stdout>{output}</local-command-stdout>")},
        })
        .to_string()
    }

    const OPUS: &str = "claude-opus-5-5";
    const SONNET: &str = "claude-sonnet-4-5";

    fn shown(model: &str, label: &str) -> ModelShown {
        (Some(model.to_owned()), Some(label.to_owned()), None)
    }

    /// The model, label and effort of a reply that answered at `effort`.
    fn shown_effort(model: &str, label: &str, effort: &str) -> ModelShown {
        (
            Some(model.to_owned()),
            Some(label.to_owned()),
            Some(effort.to_owned()),
        )
    }

    /// A subagent's and a shell's ids, as a strip lists them.
    type WorkIds = (Vec<String>, Vec<String>);

    fn work_ids(msg: DaemonMessage) -> Option<WorkIds> {
        match msg {
            DaemonMessage::ChatWork {
                subagents, shells, ..
            } => Some((
                subagents.into_iter().map(|agent| agent.id).collect(),
                shells.into_iter().map(|shell| shell.id).collect(),
            )),
            _ => None,
        }
    }

    /// The next `ChatWork` on `inbox`, skipping every other message.
    async fn next_work(inbox: &mut Inbox) -> WorkIds {
        loop {
            if let Some(ids) = work_ids(test_support::next_message(inbox).await) {
                return ids;
            }
        }
    }

    /// The `ChatWork`s already waiting on `inbox`.
    fn waiting_work(inbox: &mut Inbox) -> Vec<WorkIds> {
        test_support::drain(inbox)
            .into_iter()
            .filter_map(work_ids)
            .collect()
    }

    /// The strips on `inbox` before the first message `last` matches, which
    /// it consumes.
    async fn strips_until(
        inbox: &mut Inbox,
        last: impl Fn(&DaemonMessage) -> bool,
    ) -> Vec<WorkIds> {
        let mut strips = Vec::new();
        loop {
            let msg = test_support::next_message(inbox).await;
            if last(&msg) {
                return strips;
            }
            strips.extend(work_ids(msg));
        }
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|&id| id.to_owned()).collect()
    }

    /// The first hook time the strip tests stamp: 2026-09-21, in nanoseconds.
    const T0: u128 = 1_790_000_000_000_000_000;

    /// One second, in nanoseconds.
    const SECOND: u128 = 1_000_000_000;

    /// A main-agent `Stop` listing each `(id, type)` of `tasks` as running.
    fn stop_listing(tasks: &[(&str, &str)]) -> serde_json::Value {
        let tasks: Vec<serde_json::Value> = tasks
            .iter()
            .map(|(id, kind)| {
                serde_json::json!({
                    "id": id, "type": kind, "status": "running",
                    "description": format!("task {id}"), "command": "cargo test",
                })
            })
            .collect();
        serde_json::json!({
            "hook_event_name": "Stop", "background_tasks": tasks, "session_crons": [],
        })
    }

    /// The task notification `uuid` at second `n` that ends shell `task_id`.
    fn notification(uuid: &str, n: usize, task_id: &str) -> String {
        let text = format!(
            "<task-notification><task-id>{task_id}</task-id><tool-use-id>toolu_01</tool-use-id>\
             <output-file>o</output-file><status>completed</status>\
             <summary>Background command \"Run tests\" completed (exit code 0)</summary>\
             </task-notification>"
        );
        serde_json::json!({
            "type": "user", "uuid": uuid, "timestamp": stamp(n),
            "origin": {"kind": "task-notification"},
            "message": {"role": "user", "content": text},
        })
        .to_string()
    }

    fn append_to(path: &PathBuf, lines: &[String]) {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("open the transcript");
        for line in lines {
            writeln!(file, "{line}").expect("append a line");
        }
        file.flush().expect("flush the transcript");
    }

    fn user(n: usize) -> String {
        prompt(&format!("u-{n}"), n, None, &format!("line {n}"))
    }

    /// An answer record `uuid` at second `n` that calls tool `tool_id`.
    fn tool_call(uuid: &str, n: usize, tool_id: &str) -> String {
        serde_json::json!({
            "type": "assistant", "uuid": uuid, "timestamp": stamp(n),
            "message": {"id": format!("msg-{uuid}"), "role": "assistant", "type": "message",
                "content": [{"type": "tool_use", "id": tool_id, "name": "Bash",
                    "input": {"command": "ls"}}]},
        })
        .to_string()
    }

    /// A user record `uuid` at second `n` carrying tool `tool_id`'s result.
    fn tool_done(uuid: &str, n: usize, tool_id: &str) -> String {
        serde_json::json!({
            "type": "user", "uuid": uuid, "timestamp": stamp(n),
            "message": {"role": "user",
                "content": [{"type": "tool_result", "tool_use_id": tool_id, "content": "ok"}]},
        })
        .to_string()
    }

    /// A user record `uuid` at second `n` carrying tool `tool_id`'s result
    /// `text`.
    fn tool_done_with(uuid: &str, n: usize, tool_id: &str, text: &str) -> String {
        serde_json::json!({
            "type": "user", "uuid": uuid, "timestamp": stamp(n),
            "message": {"role": "user",
                "content": [{"type": "tool_result", "tool_use_id": tool_id, "content": text}]},
        })
        .to_string()
    }

    fn id_of(entry: &ChatEntry) -> String {
        match entry {
            ChatEntry::User { id, .. }
            | ChatEntry::Answer { id, .. }
            | ChatEntry::Thinking { id, .. }
            | ChatEntry::Tool { id, .. }
            | ChatEntry::System { id, .. }
            | ChatEntry::Agent { id, .. }
            | ChatEntry::Receipt { id, .. }
            | ChatEntry::TurnEnd { id, .. } => id.clone(),
            ChatEntry::Unknown => String::new(),
        }
    }

    /// The next message, which must be a `Chat`: its entries, hidden count,
    /// screen and request id.
    async fn next_chat(inbox: &mut Inbox) -> (Vec<ChatEntry>, u32, ChatScreen, Option<String>) {
        match next_message(inbox).await {
            DaemonMessage::Chat {
                entries,
                hidden,
                screen,
                request_id,
                ..
            } => (entries, hidden, screen, request_id),
            other => panic!("expected a Chat, got {other:?}"),
        }
    }

    /// The next message, which must be a `ChatAppend`: its entries and the
    /// ids it removes.
    async fn next_append(inbox: &mut Inbox) -> (Vec<ChatEntry>, Vec<String>) {
        match next_message(inbox).await {
            DaemonMessage::ChatAppend {
                entries, removed, ..
            } => (entries, removed),
            other => panic!("expected a ChatAppend, got {other:?}"),
        }
    }

    /// A passing test never reaches this: it fails only when the product is
    /// broken, so it is sized by the slow path it rules out.
    const HANG: Duration = Duration::from_secs(30);

    /// Apply one chat message to the entry ids a client shows, in order: a
    /// `Chat` replaces them, an append drops its removed ids and adds its
    /// entries.
    fn fold(ids: &mut Vec<String>, msg: DaemonMessage) {
        match msg {
            DaemonMessage::Chat { entries, .. } => *ids = entries.iter().map(id_of).collect(),
            DaemonMessage::ChatAppend {
                entries, removed, ..
            } => {
                ids.retain(|id| !removed.contains(id));
                ids.extend(entries.iter().map(id_of));
            }
            other => panic!("expected chat messages, got {other:?}"),
        }
    }

    /// The entry ids the loader shows once `last` arrives.
    async fn ids_until(inbox: &mut Inbox, last: &str) -> Vec<String> {
        let mut ids = Vec::new();
        while !ids.iter().any(|id| id == last) {
            fold(&mut ids, next_message(inbox).await);
        }
        ids
    }

    /// The next message, which must be a `Summary`: its lines and request id.
    async fn next_summary(inbox: &mut Inbox) -> (Vec<StretchLine>, Option<String>) {
        match next_message(inbox).await {
            DaemonMessage::Summary {
                lines, request_id, ..
            } => (lines, request_id),
            other => panic!("expected a Summary, got {other:?}"),
        }
    }

    /// The next message, which must be a `SummaryAppend`: its lines.
    async fn next_summary_append(inbox: &mut Inbox) -> Vec<StretchLine> {
        match next_message(inbox).await {
            DaemonMessage::SummaryAppend { lines, .. } => lines,
            other => panic!("expected a SummaryAppend, got {other:?}"),
        }
    }

    /// Apply one summary message to the lines a client shows, in order: a
    /// `Summary` replaces them, an append replaces a known line by id and
    /// adds the rest.
    fn fold_summary(shown: &mut Vec<StretchLine>, msg: DaemonMessage) {
        match msg {
            DaemonMessage::Summary { lines, .. } => *shown = lines,
            DaemonMessage::SummaryAppend { lines, .. } => {
                for line in lines {
                    match shown.iter_mut().find(|held| held.id == line.id) {
                        Some(held) => *held = line,
                        None => shown.push(line),
                    }
                }
            }
            other => panic!("expected summary messages, got {other:?}"),
        }
    }

    /// The lines a summary loader shows once the line `last` arrives.
    async fn summary_until(inbox: &mut Inbox, last: &str) -> Vec<StretchLine> {
        let mut shown = Vec::new();
        while !shown.iter().any(|line: &StretchLine| line.id == last) {
            fold_summary(&mut shown, next_message(inbox).await);
        }
        shown
    }

    fn line_ids(lines: &[StretchLine]) -> Vec<&str> {
        lines.iter().map(|line| line.id.as_str()).collect()
    }

    /// Wait until no live-line follower runs; an abort ends one at its task's
    /// next poll, not at once.
    async fn no_live_task_remains(hub: &Hub) {
        tokio::time::timeout(HANG, async {
            while hub.chat_mirror.live_task_count() > 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("hung: a live-line follower outlived its mirror");
    }

    #[tokio::test]
    async fn chat_work_reaches_loaders_once() {
        let fx = Fixture::new("chat-work-loaders", Some("conv-a"));
        let (chat_tx, mut chat_rx) = mpsc::unbounded_channel();
        let (summary_tx, mut summary_rx) = mpsc::unbounded_channel();
        let (both_tx, mut both_rx) = mpsc::unbounded_channel();
        fx.load(1, &chat_tx, "ra").await;
        fx.load_summary(2, &summary_tx, "rb").await;
        fx.load(3, &both_tx, "rc").await;
        fx.load_summary(3, &both_tx, "rc2").await;
        let empty: WorkIds = (Vec::new(), Vec::new());
        assert_eq!(
            next_work(&mut chat_rx).await,
            empty,
            "the chat load's strip"
        );
        assert_eq!(
            next_work(&mut summary_rx).await,
            empty,
            "the summary load's strip"
        );
        assert_eq!(
            next_work(&mut both_rx).await,
            empty,
            "the chat load's strip"
        );
        assert_eq!(
            next_work(&mut both_rx).await,
            empty,
            "the summary load's strip"
        );
        fx.deliver_at(T0, &stop_listing(&[("b1", "shell")]));
        for (name, inbox) in [
            ("chat", &mut chat_rx),
            ("summary", &mut summary_rx),
            ("both", &mut both_rx),
        ] {
            assert_eq!(next_work(inbox).await, (Vec::new(), ids(&["b1"])), "{name}");
            assert_eq!(waiting_work(inbox), Vec::<WorkIds>::new(), "{name}: once");
        }
    }

    #[tokio::test]
    async fn chat_work_is_sent_on_load() {
        let fx = Fixture::new("chat-work-on-load", Some("conv-a"));
        fx.deliver_at(T0, &stop_listing(&[("b1", "shell"), ("a1", "subagent")]));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let reply = test_support::next_message(&mut a_rx).await;
        assert!(
            matches!(reply, DaemonMessage::Chat { .. }),
            "the reply comes first, got {reply:?}"
        );
        let strip = work_ids(test_support::next_message(&mut a_rx).await);
        assert_eq!(strip, Some((ids(&["a1"]), ids(&["b1"]))), "then the strip");
        fx.load_summary(2, &b_tx, "rb").await;
        let reply = test_support::next_message(&mut b_rx).await;
        assert!(
            matches!(reply, DaemonMessage::Summary { .. }),
            "the reply comes first, got {reply:?}"
        );
        let strip = work_ids(test_support::next_message(&mut b_rx).await);
        assert_eq!(strip, Some((ids(&["a1"]), ids(&["b1"]))), "then the strip");
        assert_eq!(
            waiting_work(&mut a_rx),
            Vec::<WorkIds>::new(),
            "B's load sends A no strip"
        );
    }

    #[tokio::test]
    async fn a_task_notification_drops_its_task() {
        let fx = Fixture::new("chat-work-notification", Some("conv-a"));
        fx.append("conv-a", &[user(1)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fx.deliver_at(T0, &stop_listing(&[("b1", "shell"), ("a1", "subagent")]));
        assert_eq!(next_work(&mut a_rx).await, (ids(&["a1"]), ids(&["b1"])));
        fx.append("conv-a", &[notification("n-2", 2, "b1")]);
        assert_eq!(
            next_work(&mut a_rx).await,
            (ids(&["a1"]), Vec::new()),
            "the shell's notification ended it"
        );
    }

    #[tokio::test]
    async fn a_conversation_switch_keeps_the_ended_tasks() {
        let fx = Fixture::new("chat-work-switch", Some("conv-a"));
        fx.transcript("conv-b");
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(next_work(&mut a_rx).await, (Vec::new(), Vec::new()));
        fx.deliver_at(T0, &stop_listing(&[("b1", "shell")]));
        assert_eq!(next_work(&mut a_rx).await, (Vec::new(), ids(&["b1"])));
        fx.append("conv-a", &[notification("n-1", 1, "b1")]);
        assert_eq!(
            next_work(&mut a_rx).await,
            (Vec::new(), Vec::new()),
            "the shell's notification ended it"
        );
        fx.hub.sessions.update("s1", |record| {
            record.conversation_id = Some("conv-b".to_owned());
        });
        let mut strips =
            strips_until(&mut a_rx, |msg| matches!(msg, DaemonMessage::Chat { .. })).await;
        // conv-b's line arrives after the strip its first read sent.
        fx.append("conv-b", &[user(2)]);
        strips.extend(
            strips_until(&mut a_rx, |msg| {
                matches!(msg, DaemonMessage::ChatAppend { entries, .. }
                    if entries.iter().any(|entry| id_of(entry) == "u-2"))
            })
            .await,
        );
        assert!(
            strips.iter().all(|(_, shells)| shells.is_empty()),
            "the switch brought b1 back: {strips:?}"
        );
    }

    #[tokio::test]
    async fn no_chat_work_when_nothing_changed() {
        let fx = Fixture::new("chat-work-unchanged", Some("conv-a"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(next_work(&mut a_rx).await, (Vec::new(), Vec::new()));
        let shell_only = stop_listing(&[("b1", "shell")]);
        fx.deliver_at(T0, &shell_only);
        assert_eq!(next_work(&mut a_rx).await, (Vec::new(), ids(&["b1"])));
        fx.deliver_at(T0 + SECOND, &shell_only);
        fx.deliver_at(
            T0 + 2 * SECOND,
            &stop_listing(&[("b1", "shell"), ("a1", "subagent")]),
        );
        assert_eq!(
            next_work(&mut a_rx).await,
            (ids(&["a1"]), ids(&["b1"])),
            "the same Stop again sent no strip before the changed one"
        );
    }

    #[tokio::test]
    async fn chat_model_is_sent_on_load() {
        let fx = Fixture::new("chat-model-on-load", Some("conv-a"));
        fx.append("conv-a", &[user(1), reply("a-2", 2, OPUS)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(
            next_model(&mut a_rx).await,
            shown(OPUS, "Opus 5.5"),
            "the first read's model"
        );
        fx.load(2, &b_tx, "rb").await;
        let reply = test_support::next_message(&mut b_rx).await;
        assert!(
            matches!(reply, DaemonMessage::Chat { .. }),
            "the reply comes first, got {reply:?}"
        );
        let strip = test_support::next_message(&mut b_rx).await;
        assert!(
            matches!(strip, DaemonMessage::ChatWork { .. }),
            "then the strip, got {strip:?}"
        );
        assert_eq!(
            model_shown(test_support::next_message(&mut b_rx).await),
            Some(shown(OPUS, "Opus 5.5")),
            "then the model"
        );
        assert!(
            test_support::drain(&mut a_rx)
                .into_iter()
                .all(|msg| model_shown(msg).is_none()),
            "B's load sends A no model"
        );
    }

    #[tokio::test]
    async fn chat_model_reaches_loaders_when_it_changes() {
        let fx = Fixture::new("chat-model-change", Some("conv-a"));
        fx.append("conv-a", &[user(1), reply("a-2", 2, OPUS)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        let (summary_tx, mut summary_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        fx.load(2, &b_tx, "rb").await;
        fx.load_summary(3, &summary_tx, "rc").await;
        for (name, inbox) in [("a", &mut a_rx), ("b", &mut b_rx)] {
            assert_eq!(next_model(inbox).await, shown(OPUS, "Opus 5.5"), "{name}");
        }
        fx.append("conv-a", &[user(3), reply("a-4", 4, SONNET), user(5)]);
        for (name, inbox) in [("a", &mut a_rx), ("b", &mut b_rx)] {
            assert_eq!(
                models_until(inbox, |msg| carries(msg, "u-5")).await,
                [shown(SONNET, "Sonnet 4.5")],
                "{name}: once"
            );
        }
        assert!(
            test_support::drain(&mut summary_rx)
                .into_iter()
                .all(|msg| model_shown(msg).is_none()),
            "a summary loader gets no model"
        );
    }

    #[tokio::test]
    async fn chat_model_carries_the_replys_effort() {
        let fx = Fixture::new("chat-model-effort", Some("conv-a"));
        fx.append("conv-a", &[user(1), effort_reply("a-2", 2, OPUS, "high")]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(
            next_model(&mut a_rx).await,
            shown_effort(OPUS, "Opus 5.5", "high"),
            "the reply's effort rides the model"
        );
    }

    #[tokio::test]
    async fn chat_model_names_the_switch_command() {
        let fx = Fixture::new("chat-model-switch", Some("conv-a"));
        fx.append("conv-a", &[user(1), reply("a-2", 2, OPUS)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let plugin = agent_registry::plugin(&agent_registry::default_agent())
            .expect("the default agent is registered");
        let expected = plugin.model_switch_command().map(str::to_owned);
        let switch = loop {
            if let DaemonMessage::ChatModel { switch_command, .. } =
                test_support::next_message(&mut a_rx).await
            {
                break switch_command;
            }
        };
        assert_eq!(
            switch, expected,
            "the model carries the plugin's switch command"
        );
    }

    #[tokio::test]
    async fn a_session_only_switch_updates_the_model_at_once() {
        let fx = Fixture::new("chat-switch-at-once", Some("conv-a"));
        fx.append("conv-a", &[user(1), reply("a-2", 2, OPUS)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(next_model(&mut a_rx).await, shown(OPUS, "Opus 5.5"));
        fx.append(
            "conv-a",
            &[
                user(3),
                command_output("u-4", 4, "Set model to `Sonnet 5.5` for this session only"),
            ],
        );
        assert_eq!(
            next_model(&mut a_rx).await,
            (None, Some("Sonnet 5.5".to_owned()), None),
            "the switch's label rides a model with no id yet"
        );
    }

    #[tokio::test]
    async fn a_switch_with_effort_carries_it() {
        let fx = Fixture::new("chat-switch-effort", Some("conv-a"));
        fx.append("conv-a", &[user(1), effort_reply("a-2", 2, OPUS, "high")]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(
            next_model(&mut a_rx).await,
            shown_effort(OPUS, "Opus 5.5", "high")
        );
        fx.append(
            "conv-a",
            &[command_output(
                "u-3",
                3,
                "Set model to `Opus 5.5` for this session only with `xhigh` effort",
            )],
        );
        assert_eq!(
            next_model(&mut a_rx).await,
            (None, Some("Opus 5.5".to_owned()), Some("xhigh".to_owned())),
            "the switch names its own effort"
        );
    }

    #[tokio::test]
    async fn the_next_reply_replaces_a_switched_label() {
        let fx = Fixture::new("chat-switch-reply", Some("conv-a"));
        fx.append("conv-a", &[user(1), reply("a-2", 2, OPUS)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(next_model(&mut a_rx).await, shown(OPUS, "Opus 5.5"));
        fx.append(
            "conv-a",
            &[
                command_output("u-3", 3, "Set model to `Sonnet 5.5` for this session only"),
                user(4),
                effort_reply("a-5", 5, SONNET, "medium"),
            ],
        );
        assert_eq!(
            next_model(&mut a_rx).await,
            (None, Some("Sonnet 5.5".to_owned()), None),
            "the switch first"
        );
        assert_eq!(
            next_model(&mut a_rx).await,
            shown_effort(SONNET, "Sonnet 4.5", "medium"),
            "then the reply's own model, label and effort"
        );
    }

    #[tokio::test]
    async fn a_new_loader_gets_the_switched_label() {
        let fx = Fixture::new("chat-switch-load", Some("conv-a"));
        fx.append("conv-a", &[user(1), reply("a-2", 2, OPUS)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(next_model(&mut a_rx).await, shown(OPUS, "Opus 5.5"));
        fx.append(
            "conv-a",
            &[command_output(
                "u-3",
                3,
                "Set model to `Sonnet 5.5` for this session only",
            )],
        );
        assert_eq!(
            next_model(&mut a_rx).await,
            (None, Some("Sonnet 5.5".to_owned()), None)
        );
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(2, &b_tx, "rb").await;
        assert_eq!(
            next_model(&mut b_rx).await,
            (None, Some("Sonnet 5.5".to_owned()), None),
            "the late loader is sent the switched label"
        );
    }

    #[tokio::test]
    async fn an_effort_change_alone_reaches_loaders() {
        let fx = Fixture::new("chat-model-effort-change", Some("conv-a"));
        fx.append("conv-a", &[user(1), effort_reply("a-2", 2, OPUS, "high")]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(
            next_model(&mut a_rx).await,
            shown_effort(OPUS, "Opus 5.5", "high")
        );
        fx.append(
            "conv-a",
            &[user(3), effort_reply("a-4", 4, OPUS, "max"), user(5)],
        );
        assert_eq!(
            models_until(&mut a_rx, |msg| carries(msg, "u-5")).await,
            [shown_effort(OPUS, "Opus 5.5", "max")],
            "the same model with a new effort sends once"
        );
    }

    #[tokio::test]
    async fn no_chat_model_when_nothing_changed() {
        let fx = Fixture::new("chat-model-unchanged", Some("conv-a"));
        fx.append("conv-a", &[user(1), reply("a-2", 2, OPUS)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(next_model(&mut a_rx).await, shown(OPUS, "Opus 5.5"));
        fx.append("conv-a", &[user(3), reply("a-4", 4, OPUS)]);
        fx.append("conv-a", &[user(5), reply("a-6", 6, SONNET)]);
        assert_eq!(
            next_model(&mut a_rx).await,
            shown(SONNET, "Sonnet 4.5"),
            "the same model again sent none before the changed one"
        );
    }

    #[tokio::test]
    async fn a_session_with_no_model_sends_none_on_load() {
        let fx = Fixture::new("chat-model-none", Some("conv-a"));
        fx.append("conv-a", &[user(1), answer("a-2", 2, "Done.")]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let mut models = models_until(&mut a_rx, |msg| carries(msg, "u-1")).await;
        fx.append("conv-a", &[user(3)]);
        models.extend(models_until(&mut a_rx, |msg| carries(msg, "u-3")).await);
        assert_eq!(models, Vec::<ModelShown>::new());
    }

    #[tokio::test]
    async fn catching_up_sends_the_newest_model_once() {
        let fx = Fixture::new("chat-model-catch-up", Some("conv-a"));
        fx.append(
            "conv-a",
            &[
                user(1),
                reply("a-2", 2, OPUS),
                user(3),
                reply("a-4", 4, SONNET),
            ],
        );
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let mut models = models_until(&mut a_rx, |msg| carries(msg, "u-3")).await;
        fx.append("conv-a", &[user(5)]);
        models.extend(models_until(&mut a_rx, |msg| carries(msg, "u-5")).await);
        assert_eq!(models, [shown(SONNET, "Sonnet 4.5")]);
    }

    #[tokio::test]
    async fn a_conversation_switch_sends_a_cleared_model() {
        let fx = Fixture::new("chat-model-switch", Some("conv-a"));
        fx.append("conv-a", &[user(1), reply("a-2", 2, OPUS)]);
        fx.transcript("conv-b");
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(next_model(&mut a_rx).await, shown(OPUS, "Opus 5.5"));
        fx.hub.sessions.update("s1", |record| {
            record.conversation_id = Some("conv-b".to_owned());
        });
        assert_eq!(
            next_model(&mut a_rx).await,
            (None, None, None),
            "the switch clears it"
        );
        fx.append("conv-b", &[user(3), reply("a-4", 4, SONNET)]);
        assert_eq!(
            next_model(&mut a_rx).await,
            shown(SONNET, "Sonnet 4.5"),
            "the new conversation's first reply names it"
        );
    }

    #[tokio::test]
    async fn appends_reach_loaders_only() {
        let fx = Fixture::new("chat-loaders-only", Some("conv-a"));
        fx.append("conv-a", &[user(1)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fx.append("conv-a", &[user(2)]);
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-2"]);
        assert_eq!(removed, Vec::<String>::new());
        // B, which never loaded, was sent nothing: its first message is its
        // own reply, holding both rows.
        fx.load(2, &b_tx, "rb").await;
        let (entries, hidden, _, request_id) = next_chat(&mut b_rx).await;
        assert_eq!(request_id.as_deref(), Some("rb"));
        assert_eq!(hidden, 0);
        assert_eq!(
            entries.iter().map(id_of).collect::<Vec<_>>(),
            ["u-1", "u-2"]
        );
        assert!(drain(&mut a_rx).is_empty(), "B's load sends A nothing");
    }

    #[tokio::test]
    async fn the_reply_carries_the_newest_entries_and_echoes_the_request_id() {
        let fx = Fixture::new("chat-cap", Some("conv-a"));
        let total = CHAT_REPLY_CAP + 3;
        let lines: Vec<String> = (1..=total).map(user).collect();
        fx.append("conv-a", &lines);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, &format!("u-{total}")).await;
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(2, &b_tx, "r-cap").await;
        let (entries, hidden, _, request_id) = next_chat(&mut b_rx).await;
        assert_eq!(request_id.as_deref(), Some("r-cap"));
        assert_eq!(entries.len(), CHAT_REPLY_CAP);
        assert_eq!(hidden, 3);
        assert_eq!(entries.first().map(id_of).as_deref(), Some("u-4"));
        assert_eq!(entries.last().map(id_of), Some(format!("u-{total}")));
    }

    #[tokio::test]
    async fn a_missing_transcript_yields_an_empty_chat_then_its_lines() {
        let fx = Fixture::new("chat-missing", Some("conv-a"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "r-missing").await;
        let (entries, hidden, _, request_id) = next_chat(&mut a_rx).await;
        assert_eq!(entries, []);
        assert_eq!(hidden, 0);
        assert_eq!(request_id.as_deref(), Some("r-missing"));
        // The line arrives as an append, or in the first read's `Chat` when
        // the file appeared before that read.
        fx.append("conv-a", &[user(1)]);
        assert_eq!(ids_until(&mut a_rx, "u-1").await, ["u-1"]);
    }

    #[tokio::test]
    async fn an_unknown_session_is_refused_and_registers_nothing() {
        let fx = Fixture::new("chat-unknown", Some("conv-a"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        let msg = ClientMessage::LoadChat {
            session_id: "nope".to_owned(),
            request_id: Some("r-x".to_owned()),
        };
        dispatch_on(&fx.hub, msg, 1, &a_tx).await;
        match next_message(&mut a_rx).await {
            DaemonMessage::Error {
                message,
                code,
                request_id,
            } => {
                assert_eq!(message, "unknown session: nope");
                assert_eq!(code.as_deref(), Some(protocol::error_codes::NOT_FOUND));
                assert_eq!(request_id.as_deref(), Some("r-x"));
            }
            other => panic!("expected an Error, got {other:?}"),
        }
        assert_eq!(fx.hub.chat_mirror.tail_count(), 0);
        assert_eq!(fx.hub.chat_mirror.mirror_count(), 0);
        assert_eq!(fx.hub.chat_mirror.live_task_count(), 0);
    }

    #[tokio::test]
    async fn a_session_removed_while_its_chat_loads_keeps_no_mirror() {
        let fx = Fixture::new("chat-removed-mid-load", Some("conv-a"));
        let sessions = Arc::clone(&fx.hub.sessions);
        fx.hub
            .chat_mirror
            .before_load_locks(move || sessions.remove("s1"));
        let (a_tx, _a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(
            fx.hub.chat_mirror.mirror_count(),
            0,
            "the removal was handled before the load registered its mirror"
        );
        no_live_task_remains(&fx.hub).await;
    }

    #[tokio::test]
    async fn the_last_unload_stops_the_tail() {
        let fx = Fixture::new("chat-unload", Some("conv-a"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        fx.load(2, &b_tx, "rb").await;
        next_chat(&mut a_rx).await;
        next_chat(&mut b_rx).await;
        assert_eq!(fx.hub.chat_mirror.tail_count(), 1);
        fx.unload(1, &a_tx).await;
        assert_eq!(fx.hub.chat_mirror.tail_count(), 1, "B still loads the chat");
        fx.append("conv-a", &[user(1)]);
        ids_until(&mut b_rx, "u-1").await;
        assert!(
            drain(&mut a_rx).is_empty(),
            "an unloaded connection is sent nothing"
        );
        fx.unload(2, &b_tx).await;
        assert_eq!(fx.hub.chat_mirror.tail_count(), 0);
        assert_eq!(fx.hub.chat_mirror.mirror_count(), 0);
        no_live_task_remains(&fx.hub).await;
    }

    #[tokio::test]
    async fn a_closed_connection_unloads_its_chats() {
        let fx = Fixture::new("chat-close", Some("conv-a"));
        let (mut client, session) = mem_session(&fx.hub, AuthKind::Local);
        client.send(&hello("test-token", None));
        client.send(&ClientMessage::LoadChat {
            session_id: "s1".to_owned(),
            request_id: Some("r-close".to_owned()),
        });
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), client.next(false))
                .await
                .expect("the chat reply hung")
                .expect("the connection stays open");
            if matches!(msg, DaemonMessage::Chat { .. }) {
                break;
            }
        }
        assert_eq!(fx.hub.chat_mirror.tail_count(), 1);
        drop(client);
        tokio::time::timeout(Duration::from_secs(5), session)
            .await
            .expect("the connection's end hung")
            .expect("the connection task ends cleanly");
        assert_eq!(fx.hub.chat_mirror.tail_count(), 0);
        assert_eq!(fx.hub.chat_mirror.mirror_count(), 0);
        no_live_task_remains(&fx.hub).await;
    }

    #[tokio::test]
    async fn the_first_read_reaches_the_first_loader_as_one_capped_chat() {
        let fx = Fixture::new("chat-first-read", Some("conv-a"));
        let total = CHAT_REPLY_CAP + 3;
        let lines: Vec<String> = (1..=total).map(user).collect();
        fx.append("conv-a", &lines);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let (entries, hidden, _, request_id) = next_chat(&mut a_rx).await;
        assert_eq!(request_id.as_deref(), Some("ra"));
        assert_eq!((entries.len(), hidden), (0, 0), "nothing is read yet");
        let (entries, hidden, _, request_id) = next_chat(&mut a_rx).await;
        assert_eq!(request_id, None, "the first read arrives as a reset");
        assert_eq!(entries.len(), CHAT_REPLY_CAP);
        assert_eq!(hidden, 3);
        assert_eq!(entries.last().map(id_of), Some(format!("u-{total}")));
        // The next message is the next line: no append went out per line of
        // the backlog.
        fx.append("conv-a", &[user(total + 1)]);
        let (entries, _) = next_append(&mut a_rx).await;
        assert_eq!(
            entries.iter().map(id_of).collect::<Vec<_>>(),
            [format!("u-{}", total + 1)]
        );
    }

    #[tokio::test]
    async fn a_dropped_mirrors_tail_never_writes_into_a_new_one() {
        let fx = Fixture::new("chat-epoch", Some("conv-a"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        next_chat(&mut a_rx).await;
        let old = fx.hub.chat_mirror.epoch("s1").expect("s1 is mirrored");
        fx.unload(1, &a_tx).await;
        fx.hub.sessions.update("s1", |record| {
            record.conversation_id = Some("conv-b".to_owned());
        });
        fx.transcript("conv-b");
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(2, &b_tx, "rb").await;
        // The old tail, stopped but still delivering the read it was in.
        fx.hub.chat_mirror.tail_line("s1", old, &user(1));
        fx.append("conv-b", &[user(2)]);
        assert_eq!(
            ids_until(&mut b_rx, "u-2").await,
            ["u-2"],
            "conv-a's line stays out of conv-b's chat"
        );
    }

    #[tokio::test]
    async fn a_live_message_after_a_mid_turn_load_shows_until_its_answer() {
        let fx = Fixture::new("chat-mid-turn", Some("conv-a"));
        fx.append(
            "conv-a",
            &[prompt("u-1", 1, Some("P1"), "go"), answer("a-1", 2, "One")],
        );
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "a-1").await;
        fx.deliver(&live_body("P1", "m2", 0, "Two"));
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["live:m2"]);
        assert_eq!(removed, Vec::<String>::new());
        fx.append("conv-a", &[answer("a-2", 3, "Two, in full")]);
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["a-2"]);
        assert_eq!(removed, ["live:m2"]);
    }

    #[tokio::test]
    async fn a_new_conversation_starts_the_chat_over_on_its_file() {
        let fx = Fixture::new("chat-clear", Some("conv-a"));
        fx.append("conv-a", &[user(1)]);
        fx.transcript("conv-b");
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fx.hub.sessions.update("s1", |record| {
            record.conversation_id = Some("conv-b".to_owned());
        });
        let (entries, hidden, _, request_id) = next_chat(&mut a_rx).await;
        assert_eq!(request_id, None, "a reset is not a reply");
        assert_eq!(hidden, 0);
        assert_eq!(
            entries,
            [ChatEntry::System {
                id: "cleared:conv-b".to_owned(),
                text: "Conversation cleared".to_owned(),
            }]
        );
        fx.append("conv-a", &[user(2)]);
        fx.append("conv-b", &[user(3)]);
        let (entries, _) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-3"]);
        assert!(
            drain(&mut a_rx).is_empty(),
            "the old file's line never arrives"
        );
    }

    /// Move `s1` to background fork copy `copy` of `earlier`, newest first,
    /// as a fork copy's `SessionStart` does.
    fn fork_to(fx: &Fixture, copy: &str, earlier: &[&str]) {
        fx.hub.sessions.update("s1", |record| {
            record.conversation_id = Some(copy.to_owned());
            record.fork_origin = Some(crate::session::ForkOrigin {
                copy: copy.to_owned(),
                earlier: earlier.iter().map(|id| (*id).to_owned()).collect(),
            });
        });
    }

    #[tokio::test]
    async fn a_move_to_a_copy_with_no_transcript_keeps_tailing_the_original() {
        let fx = Fixture::new("chat-fork-move", Some("conv-o"));
        fx.append("conv-o", &[user(1)]);
        fx.transcript("conv-c");
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fork_to(&fx, "conv-c", &["conv-o"]);
        fx.append("conv-o", &[user(2)]);
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-2"]);
        assert_eq!(removed, Vec::<String>::new());
        assert!(drain(&mut a_rx).is_empty(), "no switch and no cleared row");
    }

    #[tokio::test]
    async fn the_copys_transcript_takes_over_with_no_cleared_row() {
        let fx = Fixture::new("chat-fork-takeover", Some("conv-o"));
        fx.append("conv-o", &[user(1)]);
        fx.transcript("conv-c");
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fork_to(&fx, "conv-c", &["conv-o"]);
        fx.append("conv-o", &[user(2)]);
        let (entries, _) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-2"]);
        // The copy's transcript holds the whole conversation and its own prompt.
        fx.append("conv-c", &[user(1), user(2), user(3)]);
        fx.hub.sessions.update("s1", |_| {});
        let (entries, hidden, _, request_id) = next_chat(&mut a_rx).await;
        assert_eq!(request_id, None, "a reset is not a reply");
        assert_eq!(hidden, 0);
        assert_eq!(
            entries.iter().map(id_of).collect::<Vec<_>>(),
            ["u-1", "u-2", "u-3"],
            "no cleared row and no entry twice"
        );
        fx.append("conv-o", &[user(4)]);
        fx.append("conv-c", &[user(5)]);
        let (entries, _) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-5"]);
        assert!(
            drain(&mut a_rx).is_empty(),
            "the original's later line never arrives"
        );
    }

    #[tokio::test]
    async fn a_copy_tagged_live_turn_during_the_fallback_is_seeded() {
        let fx = Fixture::new("chat-fork-live", Some("conv-o"));
        fx.append("conv-o", &[prompt("u-1", 1, Some("P1"), "go")]);
        fork_to(&fx, "conv-c", &["conv-o"]);
        fx.deliver(&serde_json::json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": "conv-c",
            "prompt_id": "P1",
            "prompt": "go",
        }));
        fx.deliver(&live_body("P1", "m1", 0, "Hel"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(ids_until(&mut a_rx, "live:m1").await, ["u-1", "live:m1"]);
    }

    #[tokio::test]
    async fn a_clear_during_the_fallback_still_adds_the_cleared_row() {
        let fx = Fixture::new("chat-fork-clear", Some("conv-o"));
        fx.append("conv-o", &[user(1)]);
        fx.transcript("conv-n");
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fork_to(&fx, "conv-c", &["conv-o"]);
        fx.append("conv-o", &[user(2)]);
        let (entries, _) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-2"]);
        fx.hub.sessions.update("s1", |record| {
            record.conversation_id = Some("conv-n".to_owned());
        });
        let (entries, _, _, _) = next_chat(&mut a_rx).await;
        assert_eq!(
            entries,
            [ChatEntry::System {
                id: "cleared:conv-n".to_owned(),
                text: "Conversation cleared".to_owned(),
            }]
        );
        fx.append("conv-n", &[user(3)]);
        let (entries, _) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-3"]);
    }

    #[tokio::test]
    async fn a_chat_on_a_copy_with_no_file_takes_the_original_once_it_appears() {
        let fx = Fixture::new("chat-fork-late-original", Some("conv-o"));
        fork_to(&fx, "conv-c", &["conv-o"]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let (entries, ..) = next_chat(&mut a_rx).await;
        assert_eq!(entries, [], "neither transcript exists");
        fx.append("conv-o", &[user(1)]);
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(2, &b_tx, "rb").await;
        assert_eq!(ids_until(&mut b_rx, "u-1").await, ["u-1"]);
        assert_eq!(ids_until(&mut a_rx, "u-1").await, ["u-1"]);
        fx.append("conv-c", &[user(1), user(2)]);
        fx.hub.sessions.update("s1", |_| {});
        assert_eq!(ids_until(&mut a_rx, "u-2").await, ["u-1", "u-2"]);
        fx.append("conv-o", &[user(3)]);
        fx.append("conv-c", &[user(4)]);
        assert_eq!(
            ids_until(&mut b_rx, "u-4").await,
            ["u-1", "u-2", "u-4"],
            "the chat is on the copy's own transcript"
        );
    }

    /// The entries a loader shows once `last` arrives, and the id of every
    /// entry it was sent until then.
    async fn shown_until(inbox: &mut Inbox, last: &str) -> (Vec<ChatEntry>, HashSet<String>) {
        let mut shown: Vec<ChatEntry> = Vec::new();
        let mut sent = HashSet::new();
        while !shown.iter().any(|entry| id_of(entry) == last) {
            match next_message(inbox).await {
                DaemonMessage::Chat { entries, .. } => shown = entries,
                DaemonMessage::ChatAppend {
                    entries, removed, ..
                } => {
                    shown.retain(|entry| !removed.contains(&id_of(entry)));
                    shown.extend(entries);
                }
                DaemonMessage::ChatScreenChanged { .. } => {}
                other => panic!("expected chat messages, got {other:?}"),
            }
            sent.extend(shown.iter().map(id_of));
        }
        (shown, sent)
    }

    #[tokio::test]
    async fn loads_around_a_clear_apply_their_reads_in_order() {
        let fx = Fixture::new("chat-reads-in-order", Some("conv-o"));
        fx.append("conv-o", &[user(1)]);
        fx.append("conv-n", &[user(2), enqueued("also run clippy")]);
        let (capture, filled, _) = QUEUED_THREE[0];
        let queued = screen_from(&with_backgrounds(capture, filled));
        fx.hub.sessions.update("s1", |record| {
            record.screen = Some(Arc::new(Mutex::new(queued)));
        });
        let load_on_a_thread = |connection: u64, out_tx: Outbox| {
            let mirror = fx.hub.chat_mirror.clone();
            tokio::task::spawn_blocking(move || {
                let loaded = mirror.load("s1", None, connection, &out_tx);
                assert!(loaded.is_ok(), "load {connection} was refused");
            })
        };

        let (parked_tx, mut parked_rx) = mpsc::unbounded_channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        fx.hub.chat_mirror.before_load_locks(move || {
            parked_tx.send(()).expect("the test waits for the park");
            release_rx
                .recv_timeout(HANG)
                .expect("hung: the first load was never released");
        });
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        let first = load_on_a_thread(1, a_tx);
        tokio::time::timeout(HANG, parked_rx.recv())
            .await
            .expect("hung: the first load never read the record");
        fx.hub.sessions.update("s1", |record| {
            record.conversation_id = Some("conv-n".to_owned());
        });

        // The second load either waits for the parked one or overtakes it.
        let (moved_tx, mut moved_rx) = mpsc::unbounded_channel();
        let waits_tx = moved_tx.clone();
        fx.hub.chat_mirror.before_read_waits(move || {
            let _ = waits_tx.send("waits");
        });
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        let second = load_on_a_thread(2, b_tx);
        let finished = tokio::spawn(async move {
            second.await.expect("the second load ends");
            let _ = moved_tx.send("done");
        });
        tokio::time::timeout(HANG, moved_rx.recv())
            .await
            .expect("hung: the second load neither waits nor ends");
        release_tx.send(()).expect("the first load is parked");
        for load in [first, finished] {
            tokio::time::timeout(HANG, load)
                .await
                .expect("hung: a load never ended")
                .expect("the load ends");
        }

        fx.append("conv-n", &[user(3)]);
        for inbox in [&mut a_rx, &mut b_rx] {
            let (shown, sent) = shown_until(inbox, "u-3").await;
            assert!(!sent.contains("cleared:conv-o"), "{sent:?}");
            assert!(shown.iter().any(|entry| id_of(entry) == "u-2"), "{shown:?}");
            let waiting: Vec<String> = pending_of(&shown)
                .into_iter()
                .map(|(_, text)| text)
                .collect();
            assert_eq!(waiting, ["also run clippy", "/prepare-release now"]);
        }
    }

    #[tokio::test]
    async fn the_screen_yields_its_chat_screen_and_its_changes() {
        let fx = Fixture::new("chat-screen", None);
        fx.hub.sessions.update("s1", |record| {
            record.screen = Some(Arc::new(Mutex::new(screen_from(QUESTION))));
        });
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let (_, _, screen, _) = next_chat(&mut a_rx).await;
        let question = screen.prompt.expect("the question is read");
        assert_eq!(question.kind, ChatPromptKind::Question);
        assert!(!question.id.is_empty(), "the prompt is given an id");

        let agent = agent_registry::default_agent();
        let moved = QUESTION.replacen("  ❯ 1. sub", "    1. sub", 1).replacen(
            "    2. div",
            "  ❯ 2. div",
            1,
        );
        let cursor_of = |text: &str| {
            crate::screen::dialogs::read(&agent, &screen_from(text))
                .and_then(|screen| screen.prompt)
                .and_then(|prompt| prompt.cursor)
        };
        assert_eq!((cursor_of(QUESTION), cursor_of(&moved)), (Some(1), Some(2)));
        let tap = fx.hub.chat_mirror.tap("s1", &agent);
        tap.observe(&screen_from(&moved));
        tap.observe(&screen_from(PERMISSION));
        match next_message(&mut a_rx).await {
            DaemonMessage::ChatScreenChanged { screen, .. } => {
                let permission = screen.prompt.expect("the permission is read");
                assert_eq!(permission.kind, ChatPromptKind::Permission);
                assert_ne!(permission.id, question.id, "a new prompt gets a new id");
            }
            other => panic!("expected a ChatScreenChanged, got {other:?}"),
        }
        assert!(
            drain(&mut a_rx).is_empty(),
            "the cursor's move sent nothing"
        );
    }

    /// A queued `/prepare-release` in each look, themed first, and the frame
    /// each shows once the queue drained.
    const QUEUED: [(&str, &str, &str); 2] = [
        (
            include_str!("../screen/fixtures/c2358-queued-slash-w60.txt"),
            include_str!("../screen/fixtures/c2358-queued-slash-w60.filled"),
            include_str!("../screen/fixtures/c2358-queued-slash-w60-after.txt"),
        ),
        (
            include_str!("../screen/fixtures/claude--v2358-queued-slash-w60.txt"),
            include_str!("../screen/fixtures/claude--v2358-queued-slash-w60.filled"),
            include_str!("../screen/fixtures/claude--v2358-queued-slash-w60-after.txt"),
        ),
    ];

    /// `also run clippy`, `/prepare-release now` and `then tell me the time`
    /// queued, in each look, themed first, and a dialog in the same look.
    const QUEUED_THREE: [(&str, &str, &str); 2] = [
        (
            include_str!("../screen/fixtures/c2358-queued-three-w60.txt"),
            include_str!("../screen/fixtures/c2358-queued-three-w60.filled"),
            include_str!("../screen/fixtures/c23-perm-bash.txt"),
        ),
        (
            include_str!("../screen/fixtures/claude--v2358-queued-three-w60.txt"),
            include_str!("../screen/fixtures/claude--v2358-queued-three-w60.filled"),
            include_str!("../screen/fixtures/v21-perm-bash.txt"),
        ),
    ];

    /// `capture` with a background drawn across each row `filled` marks.
    fn with_backgrounds(capture: &str, filled: &str) -> String {
        let rows: Vec<String> = capture
            .lines()
            .zip(filled.chars())
            .map(|(row, mark)| match mark {
                '#' => format!("\x1b[48;2;74;42;28m{row:<60}\x1b[0m"),
                _ => row.to_owned(),
            })
            .collect();
        rows.join("\n")
    }

    /// The record of slash command `/name` as delivered, `uuid` at second `n`.
    fn command(uuid: &str, n: usize, name: &str) -> String {
        prompt(
            uuid,
            n,
            None,
            &format!("<command-name>/{name}</command-name>"),
        )
    }

    /// The pending entries of `entries`: id and text.
    fn pending_of(entries: &[ChatEntry]) -> Vec<(String, String)> {
        entries
            .iter()
            .filter_map(|entry| match entry {
                ChatEntry::User {
                    id,
                    text,
                    pending: true,
                } => Some((id.clone(), text.clone())),
                _ => None,
            })
            .collect()
    }

    /// The next `ChatAppend`, past the screen changes before it.
    async fn append_past_screens(inbox: &mut Inbox) -> (Vec<ChatEntry>, Vec<String>) {
        loop {
            match next_message(inbox).await {
                DaemonMessage::ChatAppend {
                    entries, removed, ..
                } => return (entries, removed),
                DaemonMessage::ChatScreenChanged { .. } => {}
                other => panic!("expected a ChatAppend, got {other:?}"),
            }
        }
    }

    /// The `ChatAppend`s waiting on `inbox`.
    fn appends_waiting(inbox: &mut Inbox) -> Vec<DaemonMessage> {
        drain(inbox)
            .into_iter()
            .filter(|msg| matches!(msg, DaemonMessage::ChatAppend { .. }))
            .collect()
    }

    #[tokio::test]
    async fn a_queued_command_shows_until_its_record_lands_and_stays_away() {
        for (look, (capture, filled, after)) in QUEUED.into_iter().enumerate() {
            let fx = Fixture::new(&format!("chat-queued-{look}"), Some("conv-a"));
            fx.append("conv-a", &[user(1)]);
            let (a_tx, mut a_rx) = mpsc::unbounded_channel();
            fx.load(1, &a_tx, "ra").await;
            ids_until(&mut a_rx, "u-1").await;
            let tap = fx
                .hub
                .chat_mirror
                .tap("s1", &agent_registry::default_agent());
            let queued = screen_from(&with_backgrounds(capture, filled));
            tap.observe(&queued);
            let (entries, removed) = append_past_screens(&mut a_rx).await;
            let pending = pending_of(&entries);
            let [(id, text)] = pending.as_slice() else {
                panic!("look {look}: expected one pending entry, got {entries:?}");
            };
            assert_eq!(text, "/prepare-release", "look {look}");
            assert!(removed.is_empty(), "look {look}: {removed:?}");

            fx.append("conv-a", &[command("u-2", 2, "prepare-release")]);
            let (entries, removed) = append_past_screens(&mut a_rx).await;
            assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-2"]);
            assert_eq!(removed, std::slice::from_ref(id), "look {look}");
            tap.observe(&queued);
            tap.observe(&screen_from(after));
            assert!(
                appends_waiting(&mut a_rx).is_empty(),
                "look {look}: it is back"
            );
        }
    }

    #[tokio::test]
    async fn a_chat_loaded_while_a_command_waits_carries_it() {
        for (look, (capture, filled, _)) in QUEUED_THREE.into_iter().enumerate() {
            let fx = Fixture::new(&format!("chat-queued-load-{look}"), Some("conv-a"));
            fx.append("conv-a", &[user(1), enqueued("also run clippy")]);
            let queued = screen_from(&with_backgrounds(capture, filled));
            fx.hub.sessions.update("s1", |record| {
                record.screen = Some(Arc::new(Mutex::new(queued)));
            });
            let waiting = ["also run clippy", "/prepare-release now"];
            let (a_tx, mut a_rx) = mpsc::unbounded_channel();
            fx.load(1, &a_tx, "ra").await;
            let entries = loop {
                let (entries, ..) = next_chat(&mut a_rx).await;
                if entries.iter().any(|entry| id_of(entry) == "u-1") {
                    break entries;
                }
            };
            let texts = |entries: &[ChatEntry]| -> Vec<String> {
                pending_of(entries)
                    .into_iter()
                    .map(|(_, text)| text)
                    .collect()
            };
            assert_eq!(texts(&entries), waiting, "look {look}: at the read's end");
            let (b_tx, mut b_rx) = mpsc::unbounded_channel();
            fx.load(2, &b_tx, "rb").await;
            let (reply, _, _, request_id) = next_chat(&mut b_rx).await;
            assert_eq!(request_id.as_deref(), Some("rb"));
            assert_eq!(pending_of(&reply), pending_of(&entries), "look {look}");
            assert!(
                appends_waiting(&mut a_rx).is_empty(),
                "nothing is sent twice"
            );
        }
    }

    #[tokio::test]
    async fn a_chat_loaded_under_a_dialog_shows_what_waits_once_it_closes() {
        for (look, (capture, filled, dialog)) in QUEUED_THREE.into_iter().enumerate() {
            let fx = Fixture::new(&format!("chat-queued-dialog-{look}"), Some("conv-a"));
            let lines = [
                user(1),
                enqueued("left behind"),
                enqueued("also run clippy"),
            ];
            fx.append("conv-a", &lines);
            fx.hub.sessions.update("s1", |record| {
                record.screen = Some(Arc::new(Mutex::new(screen_from(dialog))));
            });
            let (a_tx, mut a_rx) = mpsc::unbounded_channel();
            fx.load(1, &a_tx, "ra").await;
            assert_eq!(ids_until(&mut a_rx, "u-1").await, ["u-1"], "look {look}");
            let (b_tx, mut b_rx) = mpsc::unbounded_channel();
            fx.load(2, &b_tx, "rb").await;
            let (reply, ..) = next_chat(&mut b_rx).await;
            assert_eq!(pending_of(&reply), [], "look {look}");

            let tap = fx
                .hub
                .chat_mirror
                .tap("s1", &agent_registry::default_agent());
            tap.observe(&screen_from(&with_backgrounds(capture, filled)));
            let (entries, removed) = append_past_screens(&mut a_rx).await;
            let texts: Vec<String> = pending_of(&entries)
                .into_iter()
                .map(|(_, text)| text)
                .collect();
            assert_eq!(
                texts,
                ["also run clippy", "/prepare-release now"],
                "look {look}"
            );
            assert!(removed.is_empty(), "look {look}: {removed:?}");
        }
    }

    #[tokio::test]
    async fn a_message_queued_in_an_earlier_run_never_shows() {
        let fx = Fixture::new("chat-queued-old", Some("conv-a"));
        fx.append("conv-a", &[enqueued("left behind"), user(1)]);
        let (_, _, idle) = QUEUED[0];
        fx.hub.sessions.update("s1", |record| {
            record.screen = Some(Arc::new(Mutex::new(screen_from(idle))));
        });
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(ids_until(&mut a_rx, "u-1").await, ["u-1"]);
    }

    #[tokio::test]
    async fn a_stopped_session_drops_its_queued_messages() {
        let fx = Fixture::new("chat-queued-stop", Some("conv-a"));
        fx.append("conv-a", &[user(1)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fx.append("conv-a", &[enqueued("also run clippy")]);
        let (entries, _) = next_append(&mut a_rx).await;
        let pending = pending_of(&entries);
        let [(id, text)] = pending.as_slice() else {
            panic!("expected one pending entry, got {entries:?}");
        };
        assert_eq!(text, "also run clippy");
        fx.hub
            .sessions
            .update("s1", |record| record.status = SessionStatus::Stopped);
        let (entries, removed) = next_append(&mut a_rx).await;
        assert!(entries.is_empty(), "{entries:?}");
        assert_eq!(removed, std::slice::from_ref(id));
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(2, &b_tx, "rb").await;
        let (reply, ..) = next_chat(&mut b_rx).await;
        assert_eq!(pending_of(&reply), []);
    }

    #[tokio::test]
    async fn a_new_conversation_starts_with_no_queued_message() {
        let fx = Fixture::new("chat-queued-switch", Some("conv-a"));
        fx.append("conv-a", &[user(1), enqueued("also run clippy")]);
        fx.append("conv-b", &[user(9)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fx.hub.sessions.update("s1", |record| {
            record.conversation_id = Some("conv-b".to_owned());
        });
        let shown = ids_until(&mut a_rx, "u-9").await;
        assert_eq!(shown, ["cleared:conv-b", "u-9"]);
    }

    /// `/compact` as a pending entry, from each way it starts to each way it
    /// ends.
    mod compaction {
        use super::*;
        use crate::chat_mirror::ChatTap;
        use crate::screen::Screen;

        /// The captures of one look: `/compact` running, a command queued in
        /// a turn, and a message queued while `/compact` runs, each with its
        /// rows' backgrounds.
        struct Look {
            name: &'static str,
            running: (&'static str, &'static str),
            queued: (&'static str, &'static str),
            message_queued: (&'static str, &'static str),
        }

        const LOOKS: [Look; 2] = [
            Look {
                name: "plain",
                running: (
                    include_str!("../screen/fixtures/claude--v2358-compacting-w119.txt"),
                    include_str!("../screen/fixtures/claude--v2358-compacting-w119.filled"),
                ),
                queued: (
                    include_str!("../screen/fixtures/claude--v2358-queued-slash-w60.txt"),
                    include_str!("../screen/fixtures/claude--v2358-queued-slash-w60.filled"),
                ),
                message_queued: (
                    include_str!("../screen/fixtures/claude--v2358-compacting-queued-w119.txt"),
                    include_str!("../screen/fixtures/claude--v2358-compacting-queued-w119.filled"),
                ),
            },
            Look {
                name: "themed",
                running: (
                    include_str!("../screen/fixtures/c2358-compacting-w119.txt"),
                    include_str!("../screen/fixtures/c2358-compacting-w119.filled"),
                ),
                queued: (
                    include_str!("../screen/fixtures/c2358-queued-slash-w60.txt"),
                    include_str!("../screen/fixtures/c2358-queued-slash-w60.filled"),
                ),
                message_queued: (
                    include_str!("../screen/fixtures/c2358-compacting-queued-w119.txt"),
                    include_str!("../screen/fixtures/c2358-compacting-queued-w119.filled"),
                ),
            },
        ];

        /// A turn at work with nothing queued.
        const WORKING: (&str, &str) = (
            include_str!("../screen/fixtures/claude--v2358-compacting-auto-verb-w119.txt"),
            include_str!("../screen/fixtures/claude--v2358-compacting-auto-verb-w119.filled"),
        );
        const IDLE: (&str, &str) = (
            include_str!("../screen/fixtures/claude--v2358-compacted-idle-w119.txt"),
            include_str!("../screen/fixtures/claude--v2358-compacted-idle-w119.filled"),
        );

        const COMPACT: &str = "/compact";
        /// The message the `message_queued` captures show waiting.
        const MESSAGE: &str = "Say only the word pear.";

        fn frame((capture, filled): (&str, &str)) -> Screen {
            screen_from(&with_backgrounds(capture, filled.trim_end()))
        }

        impl Look {
            fn running(&self) -> Screen {
                frame(self.running)
            }

            /// `/compact` waiting in the queue of a turn.
            fn queued(&self) -> Screen {
                let (capture, filled) = self.queued;
                assert!(capture.contains("/prepare-release"), "{}", self.name);
                frame((&capture.replace("/prepare-release", COMPACT), filled))
            }
        }

        /// A chat loader of `s1` and the entries it shows.
        struct Watched {
            fx: Fixture,
            tap: ChatTap,
            inbox: Inbox,
            shown: Vec<ChatEntry>,
        }

        impl Watched {
            /// A loader of a chat that holds one prompt.
            async fn new(tag: &str) -> Self {
                let fx = Fixture::new(tag, Some("conv-a"));
                fx.append("conv-a", &[user(1)]);
                Self::of(fx, "u-1").await
            }

            /// A loader of `fx`'s chat, once its first read brought `last`.
            async fn of(fx: Fixture, last: &str) -> Self {
                let (out_tx, inbox) = mpsc::unbounded_channel();
                fx.load(1, &out_tx, "ra").await;
                let tap = fx
                    .hub
                    .chat_mirror
                    .tap("s1", &agent_registry::default_agent());
                let mut watched = Self {
                    fx,
                    tap,
                    inbox,
                    shown: Vec::new(),
                };
                watched.until(last).await;
                watched
            }

            /// [`Self::new`] with `/compact` running in `look`, sent from Chat
            /// or typed in the terminal.
            async fn running(tag: &str, look: &Look, sent: bool) -> Self {
                let tag = format!("compact-{tag}-{}-{sent}", look.name);
                let mut chat = Self::new(&tag).await;
                if sent {
                    chat.send(COMPACT);
                }
                chat.see(&look.running());
                assert_eq!(chat.commands(), [WAITING], "{tag}: running");
                chat
            }

            fn fold(&mut self, msg: DaemonMessage) {
                match msg {
                    DaemonMessage::Chat { entries, .. } => self.shown = entries,
                    DaemonMessage::ChatAppend {
                        entries, removed, ..
                    } => {
                        self.shown.retain(|entry| !removed.contains(&id_of(entry)));
                        for entry in entries {
                            let id = id_of(&entry);
                            match self.shown.iter_mut().find(|held| id_of(held) == id) {
                                Some(held) => *held = entry,
                                None => self.shown.push(entry),
                            }
                        }
                    }
                    DaemonMessage::ChatScreenChanged { .. } => {}
                    other => panic!("expected chat messages, got {other:?}"),
                }
            }

            /// Take messages until entry `last` shows.
            async fn until(&mut self, last: &str) {
                while !self.shown.iter().any(|entry| id_of(entry) == last) {
                    let msg = next_message(&mut self.inbox).await;
                    self.fold(msg);
                }
            }

            /// Take messages until `count` pending entries show.
            async fn until_pending(&mut self, count: usize) {
                while self.pending().len() != count {
                    let msg = next_message(&mut self.inbox).await;
                    self.fold(msg);
                }
            }

            /// The terminal draws `screen`.
            fn see(&mut self, screen: &Screen) {
                self.tap.observe(screen);
                self.take();
            }

            /// Take the messages waiting.
            fn take(&mut self) {
                for msg in drain(&mut self.inbox) {
                    self.fold(msg);
                }
            }

            /// A chat send of `text` is about to be submitted.
            fn send(&mut self, text: &str) {
                let id = self.fx.hub.chat_mirror.note_sent("s1", text);
                assert!(id.is_some(), "the chat is loaded");
                for msg in drain(&mut self.inbox) {
                    self.fold(msg);
                }
            }

            /// `lines` are written to the transcript, `last` the last entry
            /// they add.
            async fn write(&mut self, lines: &[String], last: &str) {
                self.fx.append("conv-a", lines);
                self.until(last).await;
            }

            fn pending(&self) -> Vec<(String, String)> {
                pending_of(&self.shown)
            }

            fn pending_texts(&self) -> Vec<String> {
                self.pending().into_iter().map(|(_, text)| text).collect()
            }

            fn pending_id(&self) -> String {
                let pending = self.pending();
                assert_eq!(pending.len(), 1, "{pending:?}");
                pending[0].0.clone()
            }

            /// Each `/compact` the chat shows, and whether it is pending.
            fn commands(&self) -> Vec<(&str, bool)> {
                self.shown
                    .iter()
                    .filter_map(|entry| match entry {
                        ChatEntry::User { text, pending, .. } if text.starts_with(COMPACT) => {
                            Some((text.as_str(), *pending))
                        }
                        _ => None,
                    })
                    .collect()
            }
        }

        /// `/compact` as a pending entry, and as its own record.
        const WAITING: (&str, bool) = (COMPACT, true);
        const LANDED: (&str, bool) = (COMPACT, false);

        /// The record of a compaction's success, which carries no time so
        /// that it is of the one running.
        fn boundary() -> String {
            serde_json::json!({
                "type": "system", "subtype": "compact_boundary", "uuid": "b-1",
                "content": "Conversation compacted",
            })
            .to_string()
        }

        /// The record of a command's `output`.
        fn output(output: &str) -> String {
            serde_json::json!({
                "type": "system", "subtype": "local_command", "uuid": "o-1",
                "content": output,
            })
            .to_string()
        }

        /// `record` with no time, so that it is of the compaction running.
        fn untimed(record: &str) -> String {
            let mut record: serde_json::Value =
                serde_json::from_str(record).expect("a record is JSON");
            record
                .as_object_mut()
                .expect("a record is an object")
                .remove("timestamp");
            record.to_string()
        }

        /// The record of the `/compact` that ran, its `uuid`.
        fn ran(uuid: &str) -> String {
            untimed(&command(uuid, 5, "compact"))
        }

        /// The records of a `/compact` that succeeded, its command's `uuid`.
        fn success(uuid: &str) -> [String; 2] {
            [boundary(), ran(uuid)]
        }

        #[tokio::test]
        async fn sent_to_an_idle_session_it_shows_until_it_lands() {
            for look in &LOOKS {
                let mut chat = Watched::new(&format!("compact-sent-{}", look.name)).await;
                chat.send(COMPACT);
                assert_eq!(chat.commands(), [WAITING], "{}: sent", look.name);
                let id = chat.pending_id();
                for seen in ["first", "again"] {
                    chat.see(&look.running());
                    assert_eq!(chat.commands(), [WAITING], "{}: {seen}", look.name);
                }
                assert_eq!(chat.pending_id(), id, "{}: one entry", look.name);
                chat.write(&success("u-c"), "u-c").await;
                assert_eq!(chat.commands(), [LANDED], "{}: landed", look.name);
            }
        }

        #[tokio::test]
        async fn typed_in_an_idle_session_it_shows_until_it_lands() {
            for look in &LOOKS {
                let mut chat = Watched::running("typed", look, false).await;
                let id = chat.pending_id();
                chat.see(&look.running());
                assert_eq!(chat.commands(), [WAITING], "{}", look.name);
                assert_eq!(chat.pending_id(), id, "{}: one entry", look.name);
                chat.write(&success("u-c"), "u-c").await;
                assert_eq!(chat.commands(), [LANDED], "{}: landed", look.name);
            }
        }

        #[tokio::test]
        async fn in_the_middle_of_a_turn_it_is_one_entry_from_queue_to_record() {
            for look in &LOOKS {
                for sent in [true, false] {
                    let name = format!("compact-queued-{}-{sent}", look.name);
                    let mut chat = Watched::new(&name).await;
                    chat.see(&frame(WORKING));
                    if sent {
                        chat.send(COMPACT);
                        assert_eq!(chat.commands(), [WAITING], "{name}: sent");
                    }
                    chat.see(&look.queued());
                    assert_eq!(chat.commands(), [WAITING], "{name}: queued");
                    let id = chat.pending_id();
                    // It leaves the queue a moment before the words come.
                    chat.see(&frame(WORKING));
                    assert_eq!(chat.commands(), [WAITING], "{name}: between");
                    chat.see(&look.running());
                    assert_eq!(chat.commands(), [WAITING], "{name}: running");
                    assert_eq!(chat.pending_id(), id, "{name}: one entry");
                    chat.write(&success("u-c"), "u-c").await;
                    assert_eq!(chat.commands(), [LANDED], "{name}: landed");
                }
            }
        }

        #[tokio::test]
        async fn an_automatic_compaction_shows_none() {
            let (capture, filled) = WORKING;
            let words = "· Compacting conversation… (2s · ↓ 280 tokens)";
            assert!(capture.contains("· Thundering…"));
            let automatic = capture.replace("· Thundering…", words);
            let mut chat = Watched::new("compact-automatic").await;
            chat.see(&frame((&automatic, filled)));
            assert_eq!(chat.pending(), []);
            chat.write(&[boundary(), user(2)], "u-2").await;
            assert_eq!(chat.commands(), []);
        }

        #[tokio::test]
        async fn its_instructions_show_with_it() {
            let text = "/compact keep the parser notes";
            for look in &LOOKS {
                let (capture, filled) = look.running;
                let running = frame((&capture.replace(COMPACT, text), filled));
                for sent in [true, false] {
                    let name = format!("compact-args-{}-{sent}", look.name);
                    let mut chat = Watched::new(&name).await;
                    if sent {
                        chat.send(text);
                    }
                    chat.see(&running);
                    assert_eq!(chat.commands(), [(text, true)], "{name}");
                    let record = "<command-name>/compact</command-name>\
                        <command-args>keep the parser notes</command-args>";
                    chat.write(&[untimed(&prompt("u-c", 5, None, record))], "u-c")
                        .await;
                    assert_eq!(chat.commands(), [(text, false)], "{name}: landed");
                }
            }
        }

        #[tokio::test]
        async fn a_success_lands_it_once() {
            for look in &LOOKS {
                for sent in [true, false] {
                    let mut chat = Watched::running("success", look, sent).await;
                    chat.write(&success("u-c"), "u-c").await;
                    assert_eq!(chat.commands(), [LANDED], "{}", look.name);
                    chat.see(&look.running());
                    assert_eq!(chat.commands(), [LANDED], "a frame drawn before the end");
                    chat.see(&frame(IDLE));
                    assert_eq!(chat.commands(), [LANDED], "idle");
                    chat.see(&look.running());
                    assert_eq!(chat.commands(), [LANDED, WAITING], "the next one");
                }
            }
        }

        #[tokio::test]
        async fn a_canceled_and_a_failed_one_land_it_once() {
            let ends = [
                (
                    "esc",
                    "<local-command-stdout>Compaction canceled.</local-command-stdout>",
                ),
                (
                    "api-error",
                    "<local-command-stderr>Error during compaction: API Error</local-command-stderr>",
                ),
            ];
            for (end, text) in ends {
                for look in &LOOKS {
                    for sent in [true, false] {
                        let mut chat = Watched::running(end, look, sent).await;
                        let lines = [ran("u-c"), output(text), user(6)];
                        chat.write(&lines, "u-6").await;
                        assert_eq!(chat.commands(), [LANDED], "{end}: {}", look.name);
                        chat.see(&frame(IDLE));
                        assert_eq!(chat.commands(), [LANDED], "{end}: {}", look.name);
                    }
                }
            }
        }

        #[tokio::test]
        async fn an_api_errors_retries_keep_it() {
            let retry = frame((
                include_str!("../screen/fixtures/claude--v2358-compacting-retry-w119.txt"),
                include_str!("../screen/fixtures/claude--v2358-compacting-retry-w119.filled"),
            ));
            for look in &LOOKS {
                for sent in [true, false] {
                    let mut chat = Watched::running("retry", look, sent).await;
                    let id = chat.pending_id();
                    for (screen, seen) in [
                        (&retry, "a retry"),
                        (&look.running(), "the next attempt"),
                        (&retry, "its retry"),
                    ] {
                        chat.see(screen);
                        assert_eq!(chat.commands(), [WAITING], "{}: {seen}", look.name);
                        assert_eq!(chat.pending_id(), id, "{}: {seen}", look.name);
                    }
                    let text = "<local-command-stderr>Error during compaction: API Error</local-command-stderr>";
                    let lines = [ran("u-c"), output(text), user(6)];
                    chat.write(&lines, "u-6").await;
                    assert_eq!(chat.commands(), [LANDED], "{}: landed", look.name);
                }
            }
        }

        #[tokio::test]
        async fn too_few_messages_to_compact_show_it_once() {
            for sent in [true, false] {
                let mut chat = Watched::new(&format!("compact-few-{sent}")).await;
                let mut before = Vec::new();
                if sent {
                    chat.send(COMPACT);
                    before.push(WAITING);
                }
                // No frame says a compaction runs.
                chat.see(&frame(IDLE));
                assert_eq!(chat.commands(), before, "sent {sent}");
                let text =
                    "<local-command-stdout>Not enough messages to compact.</local-command-stdout>";
                let lines = [ran("u-c"), output(text), user(6)];
                chat.write(&lines, "u-6").await;
                assert_eq!(chat.commands(), [LANDED], "sent {sent}");
            }
        }

        #[tokio::test]
        async fn one_with_no_record_leaves_two_seconds_after_the_spinner() {
            for look in &LOOKS {
                for sent in [true, false] {
                    let mut chat = Watched::running("no-record", look, sent).await;
                    tokio::time::pause();
                    chat.see(&frame(IDLE));
                    assert_eq!(chat.commands(), [WAITING], "{}: sent {sent}", look.name);
                    tokio::time::sleep(Duration::from_millis(1_999)).await;
                    chat.take();
                    assert_eq!(chat.commands(), [WAITING], "{}: sent {sent}", look.name);
                    tokio::time::sleep(Duration::from_millis(2)).await;
                    chat.take();
                    assert_eq!(chat.commands(), [], "{}: sent {sent}", look.name);
                    tokio::time::resume();
                }
            }
        }

        #[tokio::test]
        async fn an_agent_that_ends_takes_it_away() {
            for look in &LOOKS {
                for (sent, runs) in [(true, true), (false, true), (true, false)] {
                    let name = format!("{} sent {sent} runs {runs}", look.name);
                    let mut chat = if runs {
                        Watched::running("exit", look, sent).await
                    } else {
                        let mut chat = Watched::new(&format!("compact-exit-{}", look.name)).await;
                        chat.send(COMPACT);
                        chat
                    };
                    chat.fx
                        .hub
                        .sessions
                        .update("s1", |record| record.status = SessionStatus::Stopped);
                    chat.until_pending(0).await;
                    chat.see(&look.running());
                    assert_eq!(chat.commands(), [], "{name}: the last frame");
                }
            }
        }

        #[tokio::test]
        async fn a_clear_takes_it_away() {
            for look in &LOOKS {
                let mut chat = Watched::running("clear", look, false).await;
                chat.fx.append("conv-b", &[user(9)]);
                chat.fx.hub.sessions.update("s1", |record| {
                    record.conversation_id = Some("conv-b".to_owned());
                });
                chat.until("u-9").await;
                assert_eq!(chat.commands(), [], "{}", look.name);
            }
        }

        /// A daemon that starts again: the chat is read anew with `lines` in
        /// its transcript and `screen` on the terminal.
        async fn restarted(tag: &str, lines: &[String], screen: Screen, last: &str) -> Watched {
            let fx = Fixture::new(tag, Some("conv-a"));
            fx.append("conv-a", lines);
            fx.hub.sessions.update("s1", |record| {
                record.screen = Some(Arc::new(Mutex::new(screen)));
            });
            let mut chat = Watched::of(fx, last).await;
            for msg in drain(&mut chat.inbox) {
                chat.fold(msg);
            }
            chat
        }

        #[tokio::test]
        async fn a_restart_midway_shows_it_again() {
            for look in &LOOKS {
                let name = format!("compact-restart-{}", look.name);
                let lines = [command("u-old", 1, "compact"), user(2)];
                let mut chat = restarted(&name, &lines, look.running(), "u-2").await;
                assert_eq!(chat.commands(), [LANDED, WAITING], "{name}: read");
                let id = chat.pending_id();
                chat.see(&look.running());
                assert_eq!(chat.commands(), [LANDED, WAITING], "{name}: a frame");
                assert_eq!(chat.pending_id(), id, "{name}");
                chat.write(&success("u-c"), "u-c").await;
                assert_eq!(chat.commands(), [LANDED, LANDED], "{name}: landed");
            }
        }

        #[tokio::test]
        async fn a_restart_after_it_ended_shows_only_its_record() {
            for look in &LOOKS {
                for (screen, state) in [(look.running(), "stale"), (frame(IDLE), "idle")] {
                    let name = format!("compact-restart-end-{}-{state}", look.name);
                    let [ended, record] = success("u-c");
                    let lines = [user(1), ended, record];
                    let mut chat = restarted(&name, &lines, screen, "u-c").await;
                    assert_eq!(chat.commands(), [LANDED], "{name}: read");
                    if state == "stale" {
                        chat.see(&look.running());
                        assert_eq!(chat.commands(), [LANDED], "{name}: a late frame");
                    }
                    chat.see(&frame(IDLE));
                    assert_eq!(chat.commands(), [LANDED], "{name}: idle");
                }
            }
        }

        #[tokio::test]
        async fn a_fork_midway_shows_it_again_once() {
            for look in &LOOKS {
                let mut chat = Watched::running("fork", look, false).await;
                chat.fx.append(
                    "conv-c",
                    &[user(1), command("u-old", 1, "compact"), user(2)],
                );
                fork_to(&chat.fx, "conv-c", &["conv-a"]);
                chat.until("u-2").await;
                chat.see(&look.running());
                assert_eq!(chat.commands(), [LANDED, WAITING], "{}", look.name);
                chat.fx.append("conv-c", &success("u-c"));
                chat.until("u-c").await;
                assert_eq!(chat.commands(), [LANDED, LANDED], "{}", look.name);
            }
        }

        #[tokio::test]
        async fn a_message_queued_meanwhile_leaves_it_one_entry() {
            for look in &LOOKS {
                for sent in [true, false] {
                    let mut chat = Watched::running("message", look, sent).await;
                    chat.fx.append("conv-a", &[enqueued(MESSAGE)]);
                    chat.until_pending(2).await;
                    for seen in ["first", "again"] {
                        chat.see(&frame(look.message_queued));
                        assert_eq!(
                            chat.pending_texts(),
                            [COMPACT, MESSAGE],
                            "{}: sent {sent}, {seen}",
                            look.name
                        );
                    }
                    chat.write(&success("u-c"), "u-c").await;
                    chat.see(&frame(look.message_queued));
                    assert_eq!(chat.commands(), [LANDED], "{}: landed", look.name);
                    assert_eq!(chat.pending_texts(), [MESSAGE], "{}: landed", look.name);
                }
            }
        }

        #[tokio::test]
        async fn a_restart_with_a_message_queued_shows_both_once() {
            for look in &LOOKS {
                let name = format!("compact-restart-message-{}", look.name);
                let lines = [user(1), enqueued(MESSAGE)];
                let screen = frame(look.message_queued);
                let chat = restarted(&name, &lines, screen, "u-1").await;
                assert_eq!(chat.pending_texts(), [COMPACT, MESSAGE], "{name}");
            }
        }
    }

    /// The unfilled prompt the screen `text` shows, as the default agent's
    /// plugin reads it.
    fn read_prompt(text: &str) -> Option<ChatPrompt> {
        let agent = agent_registry::default_agent();
        crate::screen::dialogs::read(&agent, &screen_from(text)).and_then(|screen| screen.prompt)
    }

    /// Leave `s1`'s record waiting for approval on `plan`, its screen `text`.
    fn plan_waiting(fx: &Fixture, text: &str, plan: Option<&str>) {
        fx.hub.sessions.update("s1", |record| {
            record.screen = Some(Arc::new(Mutex::new(screen_from(text))));
            record.status = SessionStatus::AwaitingInput;
            record.pending_input = Some(PendingInput::PlanApproval {
                plan: plan.map(str::to_owned),
            });
        });
    }

    /// Leave `s1`'s record waiting for `asked`'s answer, its screen `text`.
    fn question_waiting(fx: &Fixture, text: &str, asked: &str) {
        fx.hub.sessions.update("s1", |record| {
            record.screen = Some(Arc::new(Mutex::new(screen_from(text))));
            record.status = SessionStatus::AwaitingInput;
            record.pending_input = Some(PendingInput::Question {
                questions: vec![PendingQuestion {
                    question: asked.to_owned(),
                    header: String::new(),
                    options: Vec::new(),
                    option_descriptions: Vec::new(),
                    multi_select: false,
                    preview: false,
                }],
            });
        });
    }

    #[tokio::test]
    async fn a_plan_card_takes_the_hooks_text_before_the_screen() {
        let unfilled = read_prompt(PLAN_SCROLLED).expect("the plan dialog is read");
        assert_eq!(unfilled.kind, ChatPromptKind::Plan);
        assert_eq!(unfilled.subject, "", "both `╌` rules are off screen");
        assert_eq!(unfilled.body, "", "the plugin has no plan text of its own");

        let fx = Fixture::new("plan-card-first", None);
        plan_waiting(&fx, PLAN_SCROLLED, Some(PLAN_TEXT));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let (_, _, screen, _) = next_chat(&mut a_rx).await;
        let prompt = screen.prompt.expect("the plan is read");
        assert_eq!(prompt.kind, ChatPromptKind::Plan);
        assert_eq!(prompt.body, PLAN_TEXT);
        assert_eq!(prompt.subject, "Add div to calc.py");
    }

    #[tokio::test]
    async fn a_plan_card_takes_the_hooks_text_after_the_screen() {
        let fx = Fixture::new("plan-card-late", None);
        fx.hub.sessions.update("s1", |record| {
            record.screen = Some(Arc::new(Mutex::new(screen_from(PLAN_SCROLLED))));
        });
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let (_, _, screen, _) = next_chat(&mut a_rx).await;
        assert_eq!(screen.prompt.expect("the plan is read").body, "");

        plan_waiting(&fx, PLAN_SCROLLED, Some(PLAN_TEXT));
        match next_message(&mut a_rx).await {
            DaemonMessage::ChatScreenChanged { screen, .. } => {
                let prompt = screen.prompt.expect("the plan is still on screen");
                assert_eq!(prompt.body, PLAN_TEXT);
                assert_eq!(prompt.subject, "Add div to calc.py");
            }
            other => panic!("expected a ChatScreenChanged, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_plan_card_leaves_no_fill_behind_and_takes_the_next_text() {
        let fx = Fixture::new("plan-card-cleared", None);
        plan_waiting(&fx, PLAN_SCROLLED, Some(PLAN_TEXT));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let (_, _, screen, _) = next_chat(&mut a_rx).await;
        assert_eq!(screen.prompt.expect("the plan is read").body, PLAN_TEXT);

        fx.hub
            .sessions
            .update("s1", |record| record.pending_input = None);
        match next_message(&mut a_rx).await {
            DaemonMessage::ChatScreenChanged { screen, .. } => {
                let prompt = screen.prompt.expect("the plan is still on screen");
                assert_eq!(prompt.body, "", "an answered prompt leaves no fill behind");
                assert_eq!(prompt.subject, "");
            }
            other => panic!("expected a ChatScreenChanged, got {other:?}"),
        }

        fx.hub.sessions.update("s1", |record| {
            record.pending_input = Some(PendingInput::PlanApproval {
                plan: Some("Rename div to divide".to_owned()),
            });
        });
        match next_message(&mut a_rx).await {
            DaemonMessage::ChatScreenChanged { screen, .. } => {
                let prompt = screen.prompt.expect("the plan is still on screen");
                assert_eq!(
                    prompt.body, "Rename div to divide",
                    "the new text, never the old"
                );
                assert_eq!(prompt.subject, "Rename div to divide");
            }
            other => panic!("expected a ChatScreenChanged, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_plan_card_keeps_the_screens_own_text() {
        let unfilled = read_prompt(PLAN_DIALOG).expect("the plan dialog is read");
        assert!(!unfilled.body.is_empty(), "the box is drawn");
        assert_eq!(unfilled.subject, "Add div to calc.py");

        let fx = Fixture::new("plan-card-own", None);
        plan_waiting(&fx, PLAN_DIALOG, Some("A different plan entirely"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let (_, _, screen, _) = next_chat(&mut a_rx).await;
        let prompt = screen.prompt.expect("the plan is read");
        assert_eq!(prompt.body, unfilled.body, "the screen's own text is shown");
        assert_eq!(prompt.subject, unfilled.subject);
    }

    #[tokio::test]
    async fn a_plan_card_keeps_its_id_and_identity_through_the_fill() {
        let unfilled = read_prompt(PLAN_SCROLLED).expect("the plan dialog is read");
        let fx = Fixture::new("plan-card-id", None);
        fx.hub.sessions.update("s1", |record| {
            record.screen = Some(Arc::new(Mutex::new(screen_from(PLAN_SCROLLED))));
        });
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let (_, _, screen, _) = next_chat(&mut a_rx).await;
        let before = screen.prompt.expect("the plan is read");
        assert_eq!(
            fx.hub
                .chat_mirror
                .current_prompt("s1")
                .expect("a prompt is up"),
            (
                before.id.clone(),
                crate::screen::dialogs::prompt_identity(&unfilled)
            ),
            "the identity is the unfilled reading's"
        );

        plan_waiting(&fx, PLAN_SCROLLED, Some(PLAN_TEXT));
        match next_message(&mut a_rx).await {
            DaemonMessage::ChatScreenChanged { screen, .. } => {
                let prompt = screen.prompt.expect("the plan is read");
                assert_eq!(prompt.id, before.id, "the fill does not re-mint the id");
                assert_eq!(prompt.body, PLAN_TEXT);
            }
            other => panic!("expected a ChatScreenChanged, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_tall_question_card_takes_the_hooks_whole_question() {
        let unfilled = read_prompt(TALL_QUESTION).expect("the tall question is read");
        assert_eq!(unfilled.kind, ChatPromptKind::Question);
        assert!(unfilled.questions.is_empty(), "the tab bar is off screen");
        assert!(
            !unfilled.subject.is_empty(),
            "only the question's end is on screen"
        );
        let asked = format!("zulu yankee xray {}", unfilled.subject);

        let fx = Fixture::new("question-card-first", None);
        question_waiting(&fx, TALL_QUESTION, &asked);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let (_, _, screen, _) = next_chat(&mut a_rx).await;
        let prompt = screen.prompt.expect("the question is read");
        assert_eq!(prompt.kind, ChatPromptKind::Question);
        assert_eq!(prompt.subject, asked, "the card shows the whole question");
    }

    #[tokio::test]
    async fn a_tall_question_card_keeps_its_rows_when_the_hook_asks_something_else() {
        let unfilled = read_prompt(TALL_QUESTION).expect("the tall question is read");
        assert!(!unfilled.subject.is_empty(), "the rows are on screen");

        let fx = Fixture::new("question-card-other", None);
        question_waiting(&fx, TALL_QUESTION, "Where should the next release go?");
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let (_, _, screen, _) = next_chat(&mut a_rx).await;
        let prompt = screen.prompt.expect("the question is read");
        assert_eq!(
            prompt.subject, unfilled.subject,
            "the rows as read, never another question's text"
        );
    }

    #[tokio::test]
    async fn a_question_card_read_with_its_bar_keeps_its_own_subject() {
        let unfilled = read_prompt(QUESTION).expect("the question is read");
        assert!(!unfilled.questions.is_empty(), "the bar is in view");
        assert!(!unfilled.subject.is_empty(), "the question is on screen");
        let asked = format!("{} And what about the tests?", unfilled.subject);

        let fx = Fixture::new("question-card-bar", None);
        question_waiting(&fx, QUESTION, &asked);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let (_, _, screen, _) = next_chat(&mut a_rx).await;
        let prompt = screen.prompt.expect("the question is read");
        assert_eq!(
            prompt.subject, unfilled.subject,
            "a dialog drawn with its bar already holds the whole question"
        );
    }

    #[tokio::test]
    async fn the_transcript_answer_replaces_its_live_entry_once() {
        let fx = Fixture::new("chat-live", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;

        fx.deliver(&live_body("P1", "m1", 0, "Hel"));
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(
            entries,
            [ChatEntry::Answer {
                id: "live:m1".to_owned(),
                text: "Hel".to_owned(),
                live: true,
            }]
        );
        assert_eq!(removed, Vec::<String>::new());

        fx.append("conv-a", &[answer("a-1", 2, "Hello")]);
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(
            entries,
            [ChatEntry::Answer {
                id: "a-1".to_owned(),
                text: "Hello".to_owned(),
                live: false,
            }]
        );
        assert_eq!(removed, ["live:m1"]);

        // The late piece of m1 is dropped; m2, sent after it on the same
        // channel, is the next thing the loader hears.
        fx.deliver(&live_body("P1", "m1", 1, "lo"));
        fx.deliver(&live_body("P1", "m2", 0, "More"));
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["live:m2"]);
        assert_eq!(removed, Vec::<String>::new());
        assert!(drain(&mut a_rx).is_empty(), "nothing follows m2");
    }

    #[tokio::test]
    async fn a_replacement_outside_the_reply_window_is_not_sent() {
        let fx = Fixture::new("chat-replace-window", Some("conv-a"));
        let mut lines = vec![tool_call("c-old", 0, "t-old")];
        lines.extend((1..=CHAT_REPLY_CAP).map(user));
        lines.push(tool_call("c-new", CHAT_REPLY_CAP + 1, "t-new"));
        fx.append("conv-a", &lines);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let shown = ids_until(&mut a_rx, "t-new").await;
        assert!(
            !shown.iter().any(|id| id == "t-old"),
            "t-old is past the newest {CHAT_REPLY_CAP}"
        );
        fx.append(
            "conv-a",
            &[
                tool_done("r-old", CHAT_REPLY_CAP + 2, "t-old"),
                tool_done("r-new", CHAT_REPLY_CAP + 3, "t-new"),
            ],
        );
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(
            entries.iter().map(id_of).collect::<Vec<_>>(),
            ["t-new"],
            "only the replacement inside the window is sent"
        );
        assert_eq!(removed, Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_replacement_below_a_loaders_reply_is_not_sent_after_live_rows_end() {
        let fx = Fixture::new("chat-replace-floor", Some("conv-a"));
        // 500 entries, P1's prompt the last one typed.
        let mut lines = vec![tool_call("c-0", 0, "t-0"), tool_call("c-1", 1, "t-1")];
        lines.extend((2..CHAT_REPLY_CAP - 2).map(user));
        lines.push(prompt("u-p1", CHAT_REPLY_CAP - 2, Some("P1"), "go"));
        lines.push(tool_call("c-mark", CHAT_REPLY_CAP - 1, "t-mark"));
        fx.append("conv-a", &lines);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "t-mark").await;
        fx.deliver(&live_body("P1", "m1", 0, "one"));
        fx.deliver(&live_body("P1", "m2", 0, "two"));
        ids_until(&mut a_rx, "live:m2").await;

        // B's reply leaves out the two oldest entries: t-0 and t-1.
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(2, &b_tx, "rb").await;
        let (entries, hidden, _, _) = next_chat(&mut b_rx).await;
        assert_eq!(hidden, 2);
        assert_eq!(entries.first().map(id_of).as_deref(), Some("u-2"));

        // P2 ends both live rows, so the chat is short enough again for t-1
        // to fit a reply, but B never held it.
        fx.append(
            "conv-a",
            &[
                prompt("u-p2", CHAT_REPLY_CAP, Some("P2"), "again"),
                tool_done("r-1", CHAT_REPLY_CAP + 1, "t-1"),
                tool_done("r-mark", CHAT_REPLY_CAP + 2, "t-mark"),
            ],
        );
        let (entries, removed) = next_append(&mut b_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-p2"]);
        assert_eq!(removed, ["live:m1", "live:m2"]);
        let (entries, _) = next_append(&mut b_rx).await;
        assert_eq!(
            entries.iter().map(id_of).collect::<Vec<_>>(),
            ["t-mark"],
            "t-1 was never sent to B"
        );
    }

    #[tokio::test]
    async fn a_loaders_oldest_entry_is_replaced_past_a_long_open_live_row() {
        let fx = Fixture::new("chat-replace-oldest", Some("conv-a"));
        fx.append(
            "conv-a",
            &[
                tool_call("c-0", 0, "t-0"),
                prompt("u-p1", 1, Some("P1"), "go"),
            ],
        );
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-p1").await;
        fx.deliver(&live_body("P1", "m1", 0, "still going"));
        ids_until(&mut a_rx, "live:m1").await;

        // The live row stays open while a reply's worth of entries arrives.
        let last = CHAT_REPLY_CAP + 1;
        let calls: Vec<String> = (2..=last)
            .map(|n| tool_call(&format!("c-{n}"), n, &format!("t-{n}")))
            .collect();
        fx.append("conv-a", &calls);
        ids_until(&mut a_rx, &format!("t-{last}")).await;

        // t-{last}'s result follows, so a missing t-0 shows as the wrong append.
        fx.append(
            "conv-a",
            &[
                tool_done("r-0", last + 1, "t-0"),
                tool_done("r-last", last + 2, &format!("t-{last}")),
            ],
        );
        let (entries, _) = next_append(&mut a_rx).await;
        assert_eq!(
            entries.iter().map(id_of).collect::<Vec<_>>(),
            ["t-0"],
            "A has held t-0 since its first reset"
        );
    }

    #[tokio::test]
    async fn a_new_prompt_ends_the_live_answers_of_earlier_prompts() {
        let fx = Fixture::new("chat-live-ends", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fx.deliver(&live_body("P1", "m1", 0, "Hel"));
        let (entries, _) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["live:m1"]);

        // P1's turn ended with no answer in the transcript (an Esc, a failed
        // turn); the next prompt takes its live answer away.
        fx.append("conv-a", &[prompt("u-2", 2, Some("P2"), "again")]);
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-2"]);
        assert_eq!(removed, ["live:m1"]);

        // A late piece of m1 is dropped; m2, sent after it, is the next thing
        // the loader hears.
        fx.deliver(&live_body("P1", "m1", 1, "lo"));
        fx.deliver(&live_body("P2", "m2", 0, "More"));
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["live:m2"]);
        assert_eq!(removed, Vec::<String>::new());
        assert!(drain(&mut a_rx).is_empty(), "nothing follows m2");
    }

    /// An owner-typed `UserPromptSubmit` beginning `prompt_id`'s turn.
    fn submit_body(prompt_id: &str) -> serde_json::Value {
        serde_json::json!({
            "hook_event_name": "UserPromptSubmit",
            "session_id": "conv-a",
            "prompt_id": prompt_id,
            "prompt": "go",
        })
    }

    /// The record of a turn's end, `uuid`, at second `n`.
    fn turn_end(uuid: &str, n: usize) -> String {
        serde_json::json!({
            "type": "system", "subtype": "turn_duration", "uuid": uuid,
            "timestamp": stamp(n), "durationMs": 4200,
        })
        .to_string()
    }

    #[tokio::test]
    async fn a_reply_hooked_before_any_load_shows_live_until_its_answer() {
        let fx = Fixture::new("chat-kept-first", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        fx.deliver(&submit_body("P1"));
        fx.deliver(&live_body("P1", "m1", 0, "Hel"));
        fx.deliver(&live_body("P1", "m1", 1, "lo"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let shown = ids_until(&mut a_rx, "live:m1").await;
        assert_eq!(shown, ["u-1", "live:m1"]);
        fx.append("conv-a", &[answer("a-1", 2, "Hello")]);
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["a-1"]);
        assert_eq!(removed, ["live:m1"]);
    }

    #[tokio::test]
    async fn a_load_after_some_answers_landed_shows_only_the_rest() {
        let fx = Fixture::new("chat-kept-rest", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        fx.deliver(&submit_body("P1"));
        for message in ["m1", "m2", "m3"] {
            fx.deliver(&live_body("P1", message, 0, message));
        }
        fx.append("conv-a", &[answer("a-1", 2, "m1, in full")]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let shown = ids_until(&mut a_rx, "live:m3").await;
        assert_eq!(
            shown,
            ["u-1", "a-1", "live:m2", "live:m3"],
            "no duplicate of m1"
        );
        fx.append("conv-a", &[answer("a-2", 3, "m2, in full")]);
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["a-2"]);
        assert_eq!(removed, ["live:m2"]);
    }

    #[tokio::test]
    async fn a_turn_ended_before_the_load_shows_no_live_row() {
        let fx = Fixture::new("chat-kept-ended", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        fx.deliver(&submit_body("P1"));
        fx.deliver(&live_body("P1", "m1", 0, "one"));
        fx.deliver(&live_body("P1", "m2", 0, "two"));
        fx.append(
            "conv-a",
            &[
                answer("a-1", 2, "one"),
                answer("a-2", 3, "two"),
                turn_end("e-1", 4),
            ],
        );
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let shown = ids_until(&mut a_rx, "e-1").await;
        assert_eq!(shown, ["u-1", "a-1", "a-2", "e-1"]);
        assert!(drain(&mut a_rx).is_empty(), "no live row follows");
    }

    #[tokio::test]
    async fn a_cleared_conversation_shows_no_kept_line_of_the_old_one() {
        let fx = Fixture::new("chat-kept-cleared", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        fx.deliver(&submit_body("P1"));
        fx.deliver(&live_body("P1", "m1", 0, "old"));
        fx.hub.sessions.update("s1", |record| {
            record.conversation_id = Some("conv-b".to_owned());
        });
        fx.append("conv-b", &[user(3)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let shown = ids_until(&mut a_rx, "u-3").await;
        assert_eq!(shown, ["u-3"]);
        assert!(drain(&mut a_rx).is_empty(), "conv-a's kept line stays out");
    }

    #[tokio::test]
    async fn a_restarted_transcript_keeps_the_kept_live_rows() {
        let fx = Fixture::new("chat-kept-restart", Some("conv-a"));
        fx.append(
            "conv-a",
            &[
                prompt("u-1", 1, Some("P1"), "go"),
                tool_call("c-2", 2, "t-2"),
            ],
        );
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "t-2").await;
        fx.deliver(&submit_body("P1"));
        fx.deliver(&live_body("P1", "m1", 0, "Hel"));
        ids_until(&mut a_rx, "live:m1").await;
        // A shorter file: the tail starts over.
        std::fs::write(
            fx.transcript("conv-a"),
            format!("{}\n", prompt("u-1", 1, Some("P1"), "go")),
        )
        .expect("rewrite the transcript");
        let (entries, _, _, request_id) = next_chat(&mut a_rx).await;
        assert_eq!(request_id, None, "a reset is not a reply");
        assert_eq!(
            entries.iter().map(id_of).collect::<Vec<_>>(),
            ["u-1", "live:m1"]
        );
    }

    #[tokio::test]
    async fn a_lagging_follower_of_a_begun_turn_loses_no_piece() {
        // More pieces than the live-line channel holds.
        const BURST: u64 = 300;
        let fx = Fixture::new("chat-kept-lag", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fx.deliver(&submit_body("P1"));
        fx.deliver(&live_body("P1", "m1", 0, "p0\n"));
        let (entries, _) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["live:m1"]);
        // On this one-thread runtime the follower runs only when the test
        // awaits, so the whole burst lands before it reads any of it.
        for index in 1..=BURST {
            fx.deliver(&live_body("P1", "m1", index, &format!("p{index}\n")));
        }
        // The follower's first read is the lag, which reseeds from the kept
        // lines and resends the answers.
        let (entries, _) = next_append(&mut a_rx).await;
        let m1_text = match entries.as_slice() {
            [ChatEntry::Answer { id, text, .. }] if id == "live:m1" => text.clone(),
            other => panic!("expected m1 resent, got {other:?}"),
        };
        let every = (0..=BURST)
            .map(|index| format!("p{index}\n"))
            .collect::<Vec<_>>()
            .concat();
        assert_eq!(m1_text, every, "the reseed carries every piece");
    }

    #[tokio::test]
    async fn a_discarded_session_forgets_its_kept_lines() {
        let fx = Fixture::new("chat-kept-discard", Some("conv-a"));
        fx.deliver(&submit_body("P1"));
        fx.deliver(&live_body("P1", "m1", 0, "kept"));
        assert_eq!(fx.hub.live_lines.kept("s1", Some("conv-a")).len(), 1);
        let (tx, _rx) = mpsc::unbounded_channel();
        crate::server::sessions::discard_session(&fx.hub, "s1", &[], &tx).await;
        assert_eq!(
            fx.hub.live_lines.kept("s1", Some("conv-a")),
            Vec::<crate::live_lines::PlacedLine>::new()
        );
    }

    #[tokio::test]
    async fn a_second_client_gets_the_kept_rows_from_the_running_mirror() {
        let fx = Fixture::new("chat-kept-second", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        fx.deliver(&submit_body("P1"));
        fx.deliver(&live_body("P1", "m1", 0, "Hel"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(ids_until(&mut a_rx, "live:m1").await, ["u-1", "live:m1"]);
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(2, &b_tx, "rb").await;
        let (entries, _, _, request_id) = next_chat(&mut b_rx).await;
        assert_eq!(request_id.as_deref(), Some("rb"));
        assert_eq!(
            entries.iter().map(id_of).collect::<Vec<_>>(),
            ["u-1", "live:m1"]
        );
        assert!(
            drain(&mut a_rx).is_empty(),
            "the join sends the first client nothing"
        );
        assert!(drain(&mut b_rx).is_empty(), "nothing follows the reply");
    }

    #[tokio::test]
    async fn an_interrupt_keeps_today_s_live_rule_for_kept_lines() {
        let fx = Fixture::new("chat-kept-interrupt", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        fx.deliver(&submit_body("P1"));
        fx.deliver(&live_body("P1", "m1", 0, "on its way"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(ids_until(&mut a_rx, "live:m1").await, ["u-1", "live:m1"]);
        let interrupt = serde_json::json!({
            "type": "user", "uuid": "i-2", "timestamp": stamp(2),
            "message": {"role": "user", "content": "[Request interrupted by user]"},
        })
        .to_string();
        fx.append("conv-a", &[interrupt]);
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["i-2"]);
        assert_eq!(
            removed,
            ["live:m1"],
            "the interrupt ends the kept line's row"
        );
        // m1's late piece is dropped; m2, sent after it on the same channel,
        // is the next thing A hears.
        fx.deliver(&live_body("P1", "m1", 1, " late"));
        fx.deliver(&live_body("P2", "m2", 0, "More"));
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["live:m2"]);
        assert_eq!(removed, Vec::<String>::new());
        // With A gone, B's load builds a new mirror seeded from the kept lines.
        fx.unload(1, &a_tx).await;
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load(2, &b_tx, "rb").await;
        let shown = ids_until(&mut b_rx, "i-2").await;
        assert_eq!(shown, ["u-1", "i-2"], "P1's kept line stays ended");
        assert!(drain(&mut b_rx).is_empty(), "no kept row follows");
    }

    #[tokio::test]
    async fn a_load_after_the_next_prompt_shows_only_its_rows() {
        let fx = Fixture::new("chat-kept-next", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        fx.deliver(&submit_body("P1"));
        fx.deliver(&live_body("P1", "m1", 0, "one"));
        fx.append("conv-a", &[prompt("u-2", 2, Some("P2"), "again")]);
        fx.deliver(&submit_body("P2"));
        fx.deliver(&live_body("P2", "m2", 0, "two"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        let shown = ids_until(&mut a_rx, "live:m2").await;
        assert_eq!(shown, ["u-1", "u-2", "live:m2"], "P1's kept line stays out");
        assert!(drain(&mut a_rx).is_empty(), "nothing follows");
    }

    #[tokio::test]
    async fn an_abandoned_session_forgets_its_kept_lines() {
        let fx = Fixture::new("chat-kept-abandoned", Some("conv-a"));
        fx.deliver(&submit_body("P1"));
        fx.deliver(&live_body("P1", "m1", 0, "kept"));
        assert_eq!(fx.hub.live_lines.kept("s1", Some("conv-a")).len(), 1);
        crate::server::recovery::discard_abandoned(&fx.hub, "s1");
        assert_eq!(
            fx.hub.live_lines.kept("s1", Some("conv-a")),
            Vec::<crate::live_lines::PlacedLine>::new()
        );
    }

    #[tokio::test]
    async fn a_pathless_switch_seeds_and_sends_the_kept_rows() {
        let fx = Fixture::new("chat-kept-pathless", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        // A submit naming no conversation begins an untagged turn.
        fx.deliver(&serde_json::json!({
            "hook_event_name": "UserPromptSubmit",
            "prompt_id": "P9",
            "prompt": "go",
        }));
        fx.deliver(&live_body("P9", "m9", 0, "untagged"));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        assert_eq!(ids_until(&mut a_rx, "live:m9").await, ["u-1", "live:m9"]);
        fx.hub
            .sessions
            .update("s1", |record| record.conversation_id = None);
        let (entries, _, _, request_id) = next_chat(&mut a_rx).await;
        assert_eq!(request_id, None, "a reset is not a reply");
        assert_eq!(entries, Vec::<ChatEntry>::new());
        let (entries, removed) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["live:m9"]);
        assert_eq!(removed, Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_lagging_live_follower_keeps_the_lines_its_channel_kept() {
        // More pieces than the live-line channel holds.
        const BURST: u64 = 300;
        let fx = Fixture::new("chat-live-lag", Some("conv-a"));
        fx.append("conv-a", &[prompt("u-1", 1, Some("P1"), "go")]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fx.deliver(&live_body("P1", "m1", 0, "p0\n"));
        let (entries, _) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["live:m1"]);

        // On this one-thread runtime the follower runs only when the test
        // awaits, so the whole burst lands before it reads any of it.
        for index in 1..=BURST {
            fx.deliver(&live_body("P1", "m1", index, &format!("p{index}\n")));
        }
        // The follower's first read is the lag, which resends the answers.
        let (entries, _) = next_append(&mut a_rx).await;
        let mut m1_text = match entries.as_slice() {
            [ChatEntry::Answer { id, text, .. }] if id == "live:m1" => text.clone(),
            other => panic!("expected m1 resent, got {other:?}"),
        };
        // m2 follows everything the channel kept.
        fx.deliver(&live_body("P1", "m2", 0, "marker"));
        let mut marker = false;
        while !marker {
            match next_message(&mut a_rx).await {
                DaemonMessage::ChatAppend { entries, .. } => {
                    for entry in entries {
                        match entry {
                            ChatEntry::Answer { id, text, .. } if id == "live:m1" => m1_text = text,
                            ChatEntry::Answer { id, .. } if id == "live:m2" => marker = true,
                            _ => {}
                        }
                    }
                }
                other => panic!("expected a ChatAppend, got {other:?}"),
            }
        }
        let pieces: Vec<u64> = m1_text
            .lines()
            .map(|piece| {
                piece
                    .trim_start_matches('p')
                    .parse()
                    .expect("a piece's index")
            })
            .collect();
        let (&first, kept) = pieces.split_first().expect("m1 has its first piece");
        assert_eq!(first, 0);
        let start = *kept.first().expect("the pieces after the lag are merged");
        assert!(
            start > 1,
            "the channel dropped the oldest pieces: {pieces:?}"
        );
        assert_eq!(
            kept,
            (start..=BURST).collect::<Vec<_>>(),
            "every piece the channel kept is merged"
        );
    }

    #[tokio::test]
    async fn load_summary_echoes_its_request_id() {
        let fx = Fixture::new("summary-reply", Some("conv-a"));
        fx.append("conv-a", &[user(1), tool_call("c-1", 2, "t-1"), user(3)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load_summary(1, &a_tx, "ra").await;
        summary_until(&mut a_rx, "u-3").await;
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load_summary(2, &b_tx, "rb").await;
        let (lines, request_id) = next_summary(&mut b_rx).await;
        assert_eq!(request_id.as_deref(), Some("rb"));
        assert_eq!(line_ids(&lines), ["u-1", "u-3"]);
        assert_eq!(
            (lines[0].from_entry.as_str(), lines[0].to_entry.as_str()),
            ("u-1", "t-1")
        );
        assert_eq!(lines[0].text, "line 1 (<1m, 1 tool)");
        assert_eq!(lines[1].text, "line 3 (<1m)");
        assert!(drain(&mut a_rx).is_empty(), "B's load sends A nothing");
    }

    #[tokio::test]
    async fn summary_append_sends_only_changed_lines() {
        let fx = Fixture::new("summary-append", Some("conv-a"));
        fx.append("conv-a", &[user(1), user(2)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load_summary(1, &a_tx, "ra").await;
        summary_until(&mut a_rx, "u-2").await;
        fx.append("conv-a", &[tool_call("c-3", 3, "t-3")]);
        let lines = next_summary_append(&mut a_rx).await;
        assert_eq!(line_ids(&lines), ["u-2"], "u-1's line did not change");
        assert_eq!(lines[0].to_entry, "t-3");
        assert_eq!(lines[0].text, "line 2 (<1m, 1 tool)");
        assert!(drain(&mut a_rx).is_empty(), "one append per change");
    }

    #[tokio::test]
    async fn chat_loaders_get_no_summary_messages_and_back() {
        let fx = Fixture::new("summary-apart", Some("conv-a"));
        fx.append("conv-a", &[user(1)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        // Each fold fails on a message of the other kind.
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-1").await;
        fx.load_summary(2, &b_tx, "rb").await;
        summary_until(&mut b_rx, "u-1").await;
        fx.append("conv-a", &[user(2)]);
        let (entries, _) = next_append(&mut a_rx).await;
        assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-2"]);
        assert_eq!(line_ids(&next_summary_append(&mut b_rx).await), ["u-2"]);
        assert!(
            drain(&mut a_rx).is_empty(),
            "the chat loader hears no summary"
        );
        assert!(
            drain(&mut b_rx).is_empty(),
            "the summary loader hears no chat"
        );
    }

    #[tokio::test]
    async fn the_mirror_lives_while_either_load_holds() {
        let fx = Fixture::new("summary-lifetime", Some("conv-a"));
        fx.append("conv-a", &[user(1)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "rc").await;
        fx.load_summary(1, &a_tx, "rs").await;
        let (mut ids, mut lines) = (Vec::new(), Vec::new());
        while !(ids.iter().any(|id| id == "u-1") && line_ids(&lines).contains(&"u-1")) {
            match next_message(&mut a_rx).await {
                msg @ (DaemonMessage::Chat { .. } | DaemonMessage::ChatAppend { .. }) => {
                    fold(&mut ids, msg);
                }
                msg => fold_summary(&mut lines, msg),
            }
        }
        fx.unload(1, &a_tx).await;
        assert_eq!(
            fx.hub.chat_mirror.mirror_count(),
            1,
            "the summary still holds the mirror"
        );
        fx.append("conv-a", &[user(2)]);
        assert_eq!(line_ids(&next_summary_append(&mut a_rx).await), ["u-2"]);
        assert!(
            drain(&mut a_rx).is_empty(),
            "the unloaded chat hears nothing"
        );
        fx.unload_summary(1, &a_tx).await;
        assert_eq!(fx.hub.chat_mirror.tail_count(), 0);
        assert_eq!(fx.hub.chat_mirror.mirror_count(), 0);
        no_live_task_remains(&fx.hub).await;
    }

    /// Wait until no summary request is queued or running.
    async fn no_summary_job_remains(hub: &Hub) {
        tokio::time::timeout(HANG, async {
            while hub.chat_mirror.summary_jobs_pending() > 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("hung: a summary request never finished");
    }

    /// The lines a summary loader shows once line `id` comes from the model.
    async fn model_line_until(inbox: &mut Inbox, id: &str) -> Vec<StretchLine> {
        let mut shown = Vec::new();
        while !shown
            .iter()
            .any(|line: &StretchLine| line.id == id && line.source == SummarySource::Model)
        {
            fold_summary(&mut shown, next_message(inbox).await);
        }
        shown
    }

    fn line<'a>(lines: &'a [StretchLine], id: &str) -> &'a StretchLine {
        lines
            .iter()
            .find(|line| line.id == id)
            .expect("the line is shown")
    }

    /// Two turns, the first closed by the second.
    fn two_turns() -> Vec<String> {
        vec![user(1), answer("a-1", 2, "Fixed the login bug"), user(3)]
    }

    #[tokio::test]
    async fn a_closed_stretch_gets_its_model_line() {
        let fake = Arc::new(FakeCaller::default());
        let fx = Fixture::with_summarizer("summary-model", Some("conv-a"), Arc::clone(&fake));
        fx.append("conv-a", &two_turns());
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load_summary(1, &a_tx, "ra").await;
        let shown = model_line_until(&mut a_rx, "u-1").await;
        assert_eq!(line(&shown, "u-1").text, FAKE_NOTIFICATION);
        assert_eq!(
            line(&shown, "u-3").source,
            SummarySource::Template,
            "the open stretch waits"
        );
        assert_eq!(fake.calls(), 1);
        let prompts = fake.prompts();
        assert!(
            prompts[0].contains("line 1\nFixed the login bug"),
            "the stretch's text is sent: {}",
            prompts[0]
        );
    }

    #[tokio::test]
    async fn an_unchanged_stretch_makes_no_call() {
        let fake = Arc::new(FakeCaller::default());
        let fx = Fixture::with_summarizer("summary-unchanged", Some("conv-a"), Arc::clone(&fake));
        fx.append("conv-a", &two_turns());
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load_summary(1, &a_tx, "ra").await;
        model_line_until(&mut a_rx, "u-1").await;

        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load_summary(2, &b_tx, "rb").await;
        let (lines, _) = next_summary(&mut b_rx).await;
        assert_eq!(
            line(&lines, "u-1").text,
            FAKE_NOTIFICATION,
            "a new loader gets the model line"
        );

        fx.append("conv-a", &[answer("a-4", 4, "And the docs")]);
        assert_eq!(line_ids(&next_summary_append(&mut a_rx).await), ["u-3"]);
        no_summary_job_remains(&fx.hub).await;
        assert_eq!(fake.calls(), 1, "the closed stretch is not asked for again");
    }

    #[tokio::test]
    async fn a_failure_keeps_the_template() {
        let fake = Arc::new(FakeCaller::failing());
        let fx = Fixture::with_summarizer("summary-failure", Some("conv-a"), Arc::clone(&fake));
        fx.append("conv-a", &two_turns());
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load_summary(1, &a_tx, "ra").await;
        let mut shown = summary_until(&mut a_rx, "u-3").await;
        no_summary_job_remains(&fx.hub).await;
        assert_eq!(fake.calls(), 1);

        fx.append("conv-a", &[answer("a-4", 4, "And the docs")]);
        fold_summary(&mut shown, next_message(&mut a_rx).await);
        no_summary_job_remains(&fx.hub).await;
        for msg in drain(&mut a_rx) {
            fold_summary(&mut shown, msg);
        }
        assert_eq!(line(&shown, "u-1").source, SummarySource::Template);
        assert_eq!(line(&shown, "u-1").text, "line 1 (<1m)");
        assert_eq!(
            fake.calls(),
            1,
            "a miss is not retried while its text stands"
        );
    }

    #[tokio::test]
    async fn the_cap_keeps_the_template() {
        let fake = Arc::new(FakeCaller::default());
        let fx = Fixture::with_summarizer("summary-cap", Some("conv-a"), Arc::clone(&fake));
        let settings = SummarizerSettings {
            daily_cap_usd: 0.0,
            ..fx.hub.state.summarizer_settings()
        };
        fx.hub
            .state
            .set_summarizer_settings(settings)
            .expect("the settings save");
        fx.append("conv-a", &two_turns());
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load_summary(1, &a_tx, "ra").await;
        let mut shown = summary_until(&mut a_rx, "u-3").await;
        no_summary_job_remains(&fx.hub).await;
        for msg in drain(&mut a_rx) {
            fold_summary(&mut shown, msg);
        }
        assert_eq!(line(&shown, "u-1").source, SummarySource::Template);
        assert_eq!(fake.calls(), 0, "the cap makes no provider call");
    }

    /// Wait until the fake has been called `calls` times.
    async fn calls_reach(fake: &FakeCaller, calls: usize) {
        tokio::time::timeout(HANG, async {
            while fake.calls() < calls {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("hung: the summarizer was never called");
    }

    /// Let each gated call through until no summary request is queued or
    /// running.
    async fn release_until_idle(hub: &Hub, gate: &tokio::sync::Notify) {
        tokio::time::timeout(HANG, async {
            while hub.chat_mirror.summary_jobs_pending() > 0 {
                gate.notify_one();
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("hung: a summary request never finished");
    }

    #[tokio::test]
    async fn a_second_load_keeps_queued_requests() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let fake = Arc::new(FakeCaller::gated(Arc::clone(&gate)));
        let fx = Fixture::with_summarizer("summary-requeue", Some("conv-a"), Arc::clone(&fake));
        fx.append("conv-a", &two_turns());
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load_summary(1, &a_tx, "ra").await;
        let mut shown = summary_until(&mut a_rx, "u-3").await;
        calls_reach(&fake, 1).await;

        // u-1's call waits at the gate while 22 more turns queue u-3 and u-4
        // behind it, past the newest 20 closed stretches.
        let turns: Vec<String> = (4..=25).map(user).collect();
        fx.append("conv-a", &turns);
        while !line_ids(&shown).contains(&"u-25") {
            fold_summary(&mut shown, next_message(&mut a_rx).await);
        }
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load_summary(2, &b_tx, "rb").await;
        next_summary(&mut b_rx).await;

        release_until_idle(&fx.hub, &gate).await;
        for msg in drain(&mut a_rx) {
            fold_summary(&mut shown, msg);
        }
        for id in ["u-1", "u-3", "u-4"] {
            assert_eq!(
                line(&shown, id).source,
                SummarySource::Model,
                "{id}'s queued request is kept"
            );
        }
    }

    #[tokio::test]
    async fn unloading_the_summary_stops_requests() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let fake = Arc::new(FakeCaller::gated(Arc::clone(&gate)));
        let fx = Fixture::with_summarizer("summary-unload", Some("conv-a"), Arc::clone(&fake));
        let turns: Vec<String> = (1..=5).map(user).collect();
        fx.append("conv-a", &turns);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "rc").await;
        ids_until(&mut a_rx, "u-5").await;
        let (b_tx, mut b_rx) = mpsc::unbounded_channel();
        fx.load_summary(2, &b_tx, "rs").await;
        summary_until(&mut b_rx, "u-5").await;
        calls_reach(&fake, 1).await;

        fx.unload_summary(2, &b_tx).await;
        assert_eq!(
            fx.hub.chat_mirror.mirror_count(),
            1,
            "the chat still holds the mirror"
        );
        release_until_idle(&fx.hub, &gate).await;
        assert_eq!(fake.calls(), 1, "only the call in flight ran");
    }

    /// The lines reach the mirror through its tail hook, so no file is read
    /// and the paused clock's schedule is the only one.
    #[tokio::test(start_paused = true)]
    async fn the_open_stretch_waits_for_quiet() {
        let fake = Arc::new(FakeCaller::default());
        let fx = Fixture::with_summarizer("summary-quiet", None, Arc::clone(&fake));
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load_summary(1, &a_tx, "ra").await;
        let started = tokio::time::Instant::now();
        let mirror = fx.hub.chat_mirror.clone();
        let epoch = mirror.epoch("s1").expect("s1 is mirrored");
        mirror.tail_line("s1", epoch, &user(1));
        mirror.tail_line("s1", epoch, &answer("a-1", 2, "Working on it"));
        drain(&mut a_rx);

        tokio::time::advance(Duration::from_secs(29)).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
        assert_eq!(fake.calls(), 0, "no call before the stretch is quiet");
        assert!(drain(&mut a_rx).is_empty());

        let lines = next_summary_append(&mut a_rx).await;
        assert_eq!(line_ids(&lines), ["u-1"]);
        assert_eq!(lines[0].source, SummarySource::Model);
        assert_eq!(fake.calls(), 1);
        assert!(
            started.elapsed() >= Duration::from_secs(30),
            "the call waited for 30 s of quiet"
        );
    }

    /// One thread delivers tail lines while another loads the chat again and
    /// again; each loader, folding its reply and appends in order, shows
    /// every line exactly once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_line_racing_a_load_is_sent_once() {
        const LOADERS: u64 = 20;
        // Under the reply cap, so a reply always carries the whole chat.
        const MOST_LINES: usize = 450;
        let fx = Fixture::new("chat-race", Some("conv-a"));
        fx.append("conv-a", &[user(0)]);
        let (a_tx, mut a_rx) = mpsc::unbounded_channel();
        fx.load(1, &a_tx, "ra").await;
        ids_until(&mut a_rx, "u-0").await;
        let mirror = fx.hub.chat_mirror.clone();
        let epoch = mirror.epoch("s1").expect("s1 is mirrored");
        let start = Arc::new(Barrier::new(2));
        let loading = Arc::new(AtomicBool::new(true));
        let writer = {
            let (mirror, start, loading) =
                (mirror.clone(), Arc::clone(&start), Arc::clone(&loading));
            tokio::task::spawn_blocking(move || {
                start.wait();
                let mut written = 0;
                loop {
                    written += 1;
                    mirror.tail_line("s1", epoch, &user(written));
                    if written == MOST_LINES || !loading.load(Ordering::SeqCst) {
                        return written;
                    }
                }
            })
        };
        let loader = tokio::task::spawn_blocking(move || {
            start.wait();
            let inboxes: Vec<Inbox> = (10..10 + LOADERS)
                .map(|connection| {
                    let (tx, rx) = mpsc::unbounded_channel();
                    mirror
                        .load("s1", Some("r-race".to_owned()), connection, &tx)
                        .expect("s1 loads");
                    rx
                })
                .collect();
            loading.store(false, Ordering::SeqCst);
            inboxes
        });
        let written = writer.await.expect("the writer finishes");
        let inboxes = loader.await.expect("the loads finish");
        let expected: HashSet<String> = (0..=written).map(|n| format!("u-{n}")).collect();
        for mut inbox in inboxes {
            let mut ids = Vec::new();
            for msg in drain(&mut inbox) {
                fold(&mut ids, msg);
            }
            let unique: HashSet<String> = ids.iter().cloned().collect();
            assert_eq!(unique.len(), ids.len(), "no line is sent twice");
            assert_eq!(unique, expected, "no line is missed");
        }
    }

    /// Chat sends typed into a recording PTY while the test plays the TUI:
    /// after each key it draws the captured frame that key brought up.
    mod send {
        use super::*;
        use crate::chat_mirror::test_lines::queued;
        use crate::history::test_support::{FakeExit, recording_pty};
        use crate::inject::enter_seam;
        use crate::pty::PtyHandle;
        use crate::screen::{Screen, SharedScreen};
        use crate::sync::lock;
        use crate::typing_lane::Holder;
        use protocol::PendingInput;
        use protocol::error_codes::{BUSY, CHAT_REFUSED};

        /// Main with the agents panel and a Heads up, the box empty and
        /// holding the keys.
        const V176: &str = include_str!("../screen/fixtures/v176-main-heads-up-box-keys.txt");
        /// Sleeper A's view with a Heads up for main.
        const V174: &str = include_str!("../screen/fixtures/v174-agent-view-heads-up-builtin.txt");
        /// Main in view, the panel holding the keys.
        const V175: &str = include_str!("../screen/fixtures/v175-main-heads-up-panel-keys.txt");
        /// Main while a turn runs, the box empty.
        const C32: &str = include_str!("../screen/fixtures/c32-ask-chat.txt");
        /// The model picker, which reads as a dialog.
        const V140: &str = include_str!("../screen/fixtures/v140-model-picker.txt");
        /// The `/btw` overlay, which reads as an overlay.
        const V141_BTW: &str = include_str!("../screen/fixtures/v141-btw.txt");

        /// v174's mode line, under the box of Sleeper A's view.
        const V174_MODE_LINE: &str =
            "  ⏵⏵ auto mode on (shift+tab to cycle) · ← 3 agents · ↓ to manage";

        const DOWN: &[u8] = b"\x1b[B";
        const UP: &[u8] = b"\x1b[A";
        const ENTER: &[u8] = b"\r";

        /// Built from v174: the panel holds the keys with its cursor on
        /// `main`, the agent still in view. No capture shows this frame.
        fn v174_panel_on_main() -> String {
            assert!(V174.contains(V174_MODE_LINE) && V174.contains("  ◯ main"));
            V174.replacen(V174_MODE_LINE, "  ↑/↓ to select · Enter to view", 1)
                .replacen("  ◯ main", "❯ ◯ main", 1)
        }

        /// `capture` with `text` typed in its empty box: the paste shown, or
        /// a draft. Built: the captures that show text in the box are of a
        /// Claude Code whose rule over the box named the session, which reads
        /// as an agent in view.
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

        /// The session's terminal, whose TUI the test plays.
        struct Terminal {
            pty: Arc<PtyHandle>,
            screen: SharedScreen,
            input: mpsc::UnboundedReceiver<Vec<u8>>,
            exit: FakeExit,
        }

        impl Terminal {
            /// Draw each of `captures` in turn and send them as one piece of
            /// output, the way the TUI paints and the watcher draws it.
            async fn show_all(&self, captures: &[&str]) {
                let bytes: Vec<u8> = captures
                    .iter()
                    .flat_map(|capture| self.draw(capture))
                    .collect();
                self.exit.chunk(bytes).await;
            }

            async fn show(&self, capture: &str) {
                self.show_all(&[capture]).await;
            }

            /// Draw `capture` whole on the grid, sized as `screen_from` sizes
            /// it; the bytes that draw it.
            fn draw(&self, capture: &str) -> Vec<u8> {
                draw_on(&self.screen, capture)
            }

            /// The next write typed into the terminal.
            async fn typed(&mut self) -> Vec<u8> {
                tokio::time::timeout(HANG, self.input.recv())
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
                tokio::time::timeout(HANG, async {
                    while self.pty.typing().holder().is_some() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("hung: the typing lane was never given back");
            }

            /// Wait until the lane's holder marks its turn settling.
            async fn lane_settling(&self) {
                tokio::time::timeout(HANG, async {
                    while !self.pty.typing().holder_settling() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("hung: the turn never marked itself settling");
            }
        }

        /// Draw `capture` whole on `screen`, sized as `screen_from` sizes it;
        /// the bytes that draw it.
        fn draw_on(screen: &SharedScreen, capture: &str) -> Vec<u8> {
            let rows: Vec<&str> = capture.lines().collect();
            let widest = rows.iter().map(|row| visible_width(row)).max();
            let cols = u16::try_from(widest.unwrap_or(0) + 4).expect("a capture fits a grid");
            let height = u16::try_from(rows.len() + 2).expect("a capture fits a grid");
            let bytes = format!("\x1b[H\x1b[2J{}", rows.join("\r\n")).into_bytes();
            let mut screen = lock(screen);
            screen.resize(cols, height);
            screen.feed(&bytes);
            bytes
        }

        /// How many cells `row` shows, its escape sequences aside.
        fn visible_width(row: &str) -> usize {
            let mut width = 0;
            let mut chars = row.chars();
            while let Some(c) = chars.next() {
                if c == '\x1b' {
                    for c in chars.by_ref() {
                        if c.is_ascii_alphabetic() {
                            break;
                        }
                    }
                } else {
                    width += 1;
                }
            }
            width
        }

        impl Fixture {
            /// [`Fixture::new`] with `s1` given a recording PTY and a grid
            /// that shows `first`.
            fn with_terminal(
                tag: &str,
                conversation: Option<&str>,
                first: &str,
            ) -> (Self, Terminal) {
                let fixture = Self::new(tag, conversation);
                let (pty, input, exit) = recording_pty();
                let terminal = Terminal {
                    pty,
                    screen: Arc::new(Mutex::new(Screen::new(1, 1))),
                    input,
                    exit,
                };
                terminal.draw(first);
                fixture.hub.sessions.update("s1", |record| {
                    record.pty = Some(Arc::clone(&terminal.pty));
                    record.screen = Some(Arc::clone(&terminal.screen));
                });
                (fixture, terminal)
            }

            async fn send(&self, out_tx: &Outbox, text: &str) {
                let msg = ClientMessage::ChatSend {
                    session_id: "s1".to_owned(),
                    text: text.to_owned(),
                    request_id: Some("r-send".to_owned()),
                };
                dispatch_on(&self.hub, msg, 9, out_tx).await;
            }

            /// Ask to pull `s1`'s draft into the chat, as request `r-pull`.
            async fn pull_draft(&self, out_tx: &Outbox) {
                let msg = ClientMessage::ChatPullDraft {
                    session_id: "s1".to_owned(),
                    request_id: Some("r-pull".to_owned()),
                };
                dispatch_on(&self.hub, msg, 9, out_tx).await;
            }

            /// Ask to send `s1`'s draft as it stands, as request `r-send`.
            async fn send_draft(&self, out_tx: &Outbox) {
                let msg = ClientMessage::ChatSendDraft {
                    session_id: "s1".to_owned(),
                    request_id: Some("r-send".to_owned()),
                };
                dispatch_on(&self.hub, msg, 9, out_tx).await;
            }

            /// Ask to clear `s1`'s draft, as request `r-clear`.
            async fn clear_draft(&self, out_tx: &Outbox) {
                let msg = ClientMessage::ChatClearDraft {
                    session_id: "s1".to_owned(),
                    request_id: Some("r-clear".to_owned()),
                };
                dispatch_on(&self.hub, msg, 9, out_tx).await;
            }
        }

        /// `capture` with `from` replaced by `to` once, which it must hold.
        fn edited(capture: &str, from: &str, to: &str) -> String {
            assert!(capture.contains(from), "the capture shows {from:?}");
            capture.replacen(from, to, 1)
        }

        fn paste(text: &str) -> Vec<u8> {
            format!("\x1b[200~{text}\x1b[201~").into_bytes()
        }

        /// Send `text` on main's empty box and play it through: the paste,
        /// the frame showing it, the Enter and the frame after it, until the
        /// send gives the lane back.
        async fn send_through(fx: &Fixture, term: &mut Terminal, out_tx: &Outbox, text: &str) {
            fx.send(out_tx, text).await;
            assert_eq!(term.typed().await, paste(text));
            term.show(&with_box(V176, text)).await;
            assert_eq!(term.typed().await, ENTER);
            term.show(V176).await;
            term.lane_free().await;
        }

        /// The code and message of `msg`, which must be the send's `Error`.
        fn refusal_of(msg: DaemonMessage) -> (String, String) {
            match msg {
                DaemonMessage::Error {
                    message,
                    code,
                    request_id,
                } => {
                    assert_eq!(request_id.as_deref(), Some("r-send"));
                    (code.unwrap_or_default(), message)
                }
                other => panic!("expected an Error, got {other:?}"),
            }
        }

        /// `msg` must be the delivered send's `ChatSent` for `s1` carrying
        /// `request_id`.
        fn sent(msg: DaemonMessage, request_id: &str) {
            match msg {
                DaemonMessage::ChatSent {
                    session_id,
                    request_id: id,
                } => {
                    assert_eq!(session_id, "s1");
                    assert_eq!(id, request_id);
                }
                other => panic!("expected a ChatSent, got {other:?}"),
            }
        }

        async fn next_refusal(inbox: &mut Inbox) -> (String, String) {
            refusal_of(next_message(inbox).await)
        }

        fn refused(code: &str, message: &str) -> (String, String) {
            (code.to_owned(), message.to_owned())
        }

        /// The pending entries the `ChatAppend`s waiting on `inbox` add: id
        /// and text.
        fn pending_added(inbox: &mut Inbox) -> Vec<(String, String)> {
            drain(inbox)
                .into_iter()
                .flat_map(|msg| match msg {
                    DaemonMessage::ChatAppend { entries, .. } => entries,
                    _ => Vec::new(),
                })
                .filter_map(|entry| match entry {
                    ChatEntry::User {
                        id,
                        text,
                        pending: true,
                    } => Some((id, text)),
                    _ => None,
                })
                .collect()
        }

        #[tokio::test]
        async fn a_chat_send_while_the_first_prompt_is_held_is_refused() {
            let (fx, mut term) = Fixture::with_terminal("send-first-prompt-held", None, V176);
            term.pty.set_first_prompt_held(true);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hello there").await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(
                    BUSY,
                    "This session's first prompt is still waiting to be typed."
                )
            );
            assert_eq!(
                term.typed_now(),
                Vec::<Vec<u8>>::new(),
                "nothing reaches the terminal ahead of the first prompt"
            );
        }

        #[tokio::test]
        async fn a_ready_box_gets_the_paste_then_enter() {
            let (fx, mut term) = Fixture::with_terminal("send-ready", Some("conv-a"), V176);
            fx.append("conv-a", &[user(1)]);
            let (a_tx, mut a_rx) = mpsc::unbounded_channel();
            fx.load(1, &a_tx, "ra").await;
            ids_until(&mut a_rx, "u-1").await;
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hello there").await;
            assert_eq!(
                term.typed().await,
                paste("hello there"),
                "the message is one bracketed paste"
            );
            assert!(
                term.typed_now().is_empty(),
                "no Enter before a frame shows the paste"
            );
            assert!(
                pending_added(&mut a_rx).is_empty(),
                "no entry before the Enter"
            );
            term.show(&with_box(V176, "hello there")).await;
            assert_eq!(term.typed().await, ENTER);
            let added = pending_added(&mut a_rx);
            assert!(
                matches!(added.as_slice(), [(id, text)]
                    if id.starts_with("pending:") && text == "hello there"),
                "the pending entry reached the loader before the Enter: {added:?}"
            );
            term.show(V176).await;
            term.lane_free().await;
            sent(next_message(&mut s_rx).await, "r-send");
            assert!(drain(&mut s_rx).is_empty(), "nothing follows the ChatSent");
        }

        #[tokio::test]
        async fn a_send_right_after_anothers_enter_is_typed_next() {
            let (fx, mut term) = Fixture::with_terminal("send-after-enter", None, V176);
            let (first_tx, _first_rx) = mpsc::unbounded_channel();
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&first_tx, "first").await;
            assert_eq!(term.typed().await, paste("first"));
            term.show(&with_box(V176, "first")).await;
            assert_eq!(term.typed().await, ENTER);
            // No frame has followed the Enter: the first send still has the lane.
            assert_eq!(term.pty.typing().holder(), Some(Holder::ChatSend));
            term.lane_settling().await;
            fx.send(&s_tx, "second").await;
            term.show(C32).await;
            tokio::select! {
                refusal = next_message(&mut s_rx) => panic!("the second send was refused: {refusal:?}"),
                typed = term.typed() => assert_eq!(typed, paste("second")),
            }
        }

        #[tokio::test]
        async fn a_delivered_send_answers_with_one_chat_sent_for_its_id() {
            let (fx, mut term) = Fixture::with_terminal("send-answered", None, V176);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            send_through(&fx, &mut term, &s_tx, "hello").await;
            sent(next_message(&mut s_rx).await, "r-send");
            assert!(drain(&mut s_rx).is_empty(), "only the one ChatSent");
        }

        #[tokio::test]
        async fn a_refused_send_answers_with_its_error_alone() {
            let (fx, mut term) = Fixture::with_terminal("send-refused-alone", None, PERMISSION);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(CHAT_REFUSED, "a dialog is open in the terminal")
            );
            assert!(drain(&mut s_rx).is_empty(), "no ChatSent follows the Error");
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        #[tokio::test]
        async fn a_send_without_a_request_id_answers_nothing() {
            let (fx, mut term) = Fixture::with_terminal("send-no-id", None, V176);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            let msg = ClientMessage::ChatSend {
                session_id: "s1".to_owned(),
                text: "hello".to_owned(),
                request_id: None,
            };
            dispatch_on(&fx.hub, msg, 9, &s_tx).await;
            assert_eq!(term.typed().await, paste("hello"));
            term.show(&with_box(V176, "hello")).await;
            assert_eq!(term.typed().await, ENTER);
            term.show(V176).await;
            term.lane_free().await;
            assert!(
                drain(&mut s_rx).is_empty(),
                "a send with no id is answered with nothing"
            );
        }

        /// On a paused clock: a send behind a send that is not settling is
        /// refused at once; a clear, a pull and an answer behind a settling
        /// send are refused at once; only a send waits for the settling one.
        #[tokio::test(start_paused = true)]
        async fn a_settling_send_refuses_every_chat_writer_but_another_send() {
            let (fx, mut term) = Fixture::with_terminal("send-settling-busy", None, V176);
            let busy = refused(BUSY, "another message is being typed");
            let plain = term
                .pty
                .typing()
                .try_take(Holder::ChatSend)
                .expect("a free lane");
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            let answer = at_once(&mut s_rx).await.expect("a send is refused at once");
            assert_eq!(
                refusal_of(answer),
                busy,
                "a send behind a send not settling"
            );
            drop(plain);

            let held = term
                .pty
                .typing()
                .try_take(Holder::ChatSend)
                .expect("a free lane");
            held.settling();
            fx.send(&s_tx, "hi").await;
            assert!(
                at_once(&mut s_rx).await.is_none(),
                "a send waits out the settling send"
            );
            let (c_tx, mut c_rx) = mpsc::unbounded_channel();
            fx.clear_draft(&c_tx).await;
            let clear = at_once(&mut c_rx)
                .await
                .expect("a clear is refused at once");
            assert_eq!(clear_refusal(clear), busy, "a clear behind a settling send");
            let (p_tx, mut p_rx) = mpsc::unbounded_channel();
            fx.pull_draft(&p_tx).await;
            let pull = at_once(&mut p_rx).await.expect("a pull is refused at once");
            assert_eq!(pull_refusal(pull), busy, "a pull behind a settling send");
            let answer = ClientMessage::ChatAnswer {
                session_id: "s1".to_owned(),
                prompt_id: "p1".to_owned(),
                answer: protocol::ChatAnswerKind::Submit,
                request_id: Some("r-send".to_owned()),
            };
            dispatch_on(&fx.hub, answer, 9, &s_tx).await;
            let answer = at_once(&mut s_rx)
                .await
                .expect("an answer is refused at once");
            assert_eq!(refusal_of(answer), busy, "an answer behind a settling send");
            assert!(term.typed_now().is_empty(), "nothing is typed");
            drop(held);
        }

        /// On a paused clock: a settling holder that never lets go refuses
        /// the waiting send once its wait for the lane is spent.
        #[tokio::test(start_paused = true)]
        async fn a_settling_send_that_never_lets_go_refuses_a_waiting_send() {
            let (fx, mut term) = Fixture::with_terminal("send-settling-hold", None, V176);
            let held = term
                .pty
                .typing()
                .try_take(Holder::ChatSend)
                .expect("a free lane");
            held.settling();
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            assert!(
                at_once(&mut s_rx).await.is_none(),
                "the send waits for the settling turn"
            );
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(BUSY, "another message is being typed")
            );
            assert!(term.typed_now().is_empty(), "nothing is typed");
            drop(held);
        }

        /// On a paused clock: only one send waits behind a settling send. A
        /// second is refused at once and types nothing; once the settling
        /// turn ends the first send is typed, and its own settling turn lets
        /// the next send wait again, so the waiting flag does not leak into
        /// the next turn.
        #[tokio::test(start_paused = true)]
        async fn only_one_send_waits_behind_a_settling_send() {
            let (fx, mut term) = Fixture::with_terminal("send-one-waiter", None, V176);
            let held = term
                .pty
                .typing()
                .try_take(Holder::ChatSend)
                .expect("a free lane");
            held.settling();
            let (first_tx, mut first_rx) = mpsc::unbounded_channel();
            fx.send(&first_tx, "first").await;
            assert!(
                at_once(&mut first_rx).await.is_none(),
                "the first send waits for the settling turn"
            );
            let (second_tx, mut second_rx) = mpsc::unbounded_channel();
            fx.send(&second_tx, "second").await;
            let refusal = at_once(&mut second_rx)
                .await
                .expect("the second waiting send is refused at once");
            assert_eq!(
                refusal_of(refusal),
                refused(BUSY, "another message is being typed")
            );
            assert!(
                term.typed_now().is_empty(),
                "nothing is typed while one send waits"
            );
            drop(held);
            assert_eq!(
                term.typed().await,
                paste("first"),
                "the first waiting send goes next"
            );
            term.show(&with_box(V176, "first")).await;
            assert_eq!(term.typed().await, ENTER);
            term.lane_settling().await;
            let (third_tx, mut third_rx) = mpsc::unbounded_channel();
            fx.send(&third_tx, "third").await;
            assert!(
                at_once(&mut third_rx).await.is_none(),
                "the next settling turn lets another send wait"
            );
            term.show(V176).await;
            assert_eq!(
                term.typed().await,
                paste("third"),
                "the third send waits and goes next"
            );
            term.show(&with_box(V176, "third")).await;
            assert_eq!(term.typed().await, ENTER);
            term.show(V176).await;
            term.lane_free().await;
            sent(next_message(&mut first_rx).await, "r-send");
            sent(next_message(&mut third_rx).await, "r-send");
        }

        #[tokio::test]
        async fn a_working_session_gets_it_too_and_the_entry_waits_for_its_record() {
            let (fx, mut term) = Fixture::with_terminal("send-working", Some("conv-a"), C32);
            fx.append("conv-a", &[user(1)]);
            let (a_tx, mut a_rx) = mpsc::unbounded_channel();
            fx.load(1, &a_tx, "ra").await;
            ids_until(&mut a_rx, "u-1").await;
            let (s_tx, _s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "and then this").await;
            assert_eq!(term.typed().await, paste("and then this"));
            term.show(&with_box(C32, "and then this")).await;
            assert_eq!(term.typed().await, ENTER, "the CLI queues it");
            let added = pending_added(&mut a_rx);
            let [(pending, _)] = added.as_slice() else {
                panic!("expected one pending entry, got {added:?}");
            };
            fx.append("conv-a", &[queued("q-2", Some(2), "and then this")]);
            let (entries, removed) = next_append(&mut a_rx).await;
            assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["q-2"]);
            assert_eq!(
                removed,
                std::slice::from_ref(pending),
                "the record replaces the entry"
            );
        }

        #[tokio::test]
        async fn a_dialog_a_draft_and_an_overlay_type_nothing() {
            let draft = with_box(V176, "half a thought");
            let cases = [
                ("dialog", PERMISSION, "a dialog is open in the terminal"),
                ("model picker", V140, "a dialog is open in the terminal"),
                ("draft", draft.as_str(), "a draft is in the terminal's box"),
                ("overlay", V141_BTW, "the terminal is not at its prompt"),
            ];
            for (name, frame, why) in cases {
                let (fx, mut term) = Fixture::with_terminal(&format!("send-{name}"), None, frame);
                let (s_tx, mut s_rx) = mpsc::unbounded_channel();
                fx.send(&s_tx, "hi").await;
                assert_eq!(
                    next_refusal(&mut s_rx).await,
                    refused(CHAT_REFUSED, why),
                    "{name}"
                );
                assert!(term.typed_now().is_empty(), "{name}: nothing is typed");
            }
        }

        #[tokio::test]
        async fn an_agent_in_view_returns_first() {
            let (fx, mut term) = Fixture::with_terminal("send-agent-view", None, V174);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "back in main").await;
            assert_eq!(term.typed().await, DOWN, "Down to the panel");
            term.show(&v174_panel_on_main()).await;
            assert_eq!(term.typed().await, ENTER, "Enter on main");
            term.show(V175).await;
            assert_eq!(term.typed().await, UP, "Up to the box");
            term.show(V176).await;
            assert_eq!(
                term.typed().await,
                paste("back in main"),
                "the paste comes once main is in view"
            );
            term.show(&with_box(V176, "back in main")).await;
            assert_eq!(term.typed().await, ENTER);
            term.show(V176).await;
            term.lane_free().await;
            sent(next_message(&mut s_rx).await, "r-send");
            assert!(drain(&mut s_rx).is_empty(), "nothing follows the ChatSent");
        }

        #[tokio::test]
        async fn a_view_that_stays_on_the_agent_refuses_without_a_paste() {
            let (fx, mut term) = Fixture::with_terminal("send-stays", None, V174);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            let mut keys = Vec::new();
            let refusal = loop {
                tokio::select! {
                    key = term.input.recv() => {
                        keys.push(key.expect("the PTY is open"));
                        term.show(V174).await;
                    }
                    msg = next_message(&mut s_rx) => break refusal_of(msg),
                }
            };
            assert_eq!(
                refusal,
                refused(
                    CHAT_REFUSED,
                    "the terminal could not return to the main conversation"
                )
            );
            keys.extend(term.typed_now());
            assert!(
                !keys.is_empty() && keys.iter().all(|key| key == DOWN),
                "only the drive's keys, no paste: {keys:?}"
            );
        }

        #[tokio::test]
        async fn no_enter_until_the_paste_shows() {
            let (fx, mut term) = Fixture::with_terminal("send-no-paste", None, V176);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            assert_eq!(term.typed().await, paste("hi"));
            let refusal = tokio::time::timeout(HANG, async {
                loop {
                    term.show(V176).await;
                    let next = tokio::time::timeout(Duration::from_millis(100), s_rx.recv());
                    if let Ok(msg) = next.await {
                        return msg.expect("the outbox is open");
                    }
                }
            })
            .await
            .expect("hung: the send was never refused");
            assert_eq!(
                refusal_of(refusal),
                refused(
                    CHAT_REFUSED,
                    "the message did not appear in the box; it may be left there"
                )
            );
            assert!(term.typed_now().is_empty(), "no Enter");
        }

        #[tokio::test]
        async fn a_dialog_drawn_before_the_enter_stops_it() {
            let (fx, mut term) = Fixture::with_terminal("send-late-dialog", None, V176);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            let screen = Arc::clone(&term.screen);
            enter_seam::set(&term.pty, move || {
                draw_on(&screen, PERMISSION);
            });
            fx.send(&s_tx, "hi").await;
            assert_eq!(term.typed().await, paste("hi"));
            term.show(&with_box(V176, "hi")).await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(
                    CHAT_REFUSED,
                    "a dialog is open in the terminal; the message was left in the box"
                ),
                "the paste showed, then the dialog came up before the Enter"
            );
            assert!(term.typed_now().is_empty(), "no Enter");
        }

        #[tokio::test]
        async fn a_prompt_raised_before_the_enter_stops_it() {
            let (fx, mut term) = Fixture::with_terminal("send-late-prompt", None, V176);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            let sessions = Arc::clone(&fx.hub.sessions);
            enter_seam::set(&term.pty, move || {
                sessions.update("s1", |record| {
                    record.pending_input = Some(PendingInput::Permission {
                        tool_name: "Bash".to_owned(),
                        summary: "ls".to_owned(),
                    });
                });
            });
            fx.send(&s_tx, "hi").await;
            assert_eq!(term.typed().await, paste("hi"));
            term.show(&with_box(V176, "hi")).await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(
                    CHAT_REFUSED,
                    "Claude is waiting for an answer in the terminal; the message was left in the box"
                )
            );
            assert!(term.typed_now().is_empty(), "no Enter");
        }

        #[tokio::test]
        async fn a_user_draft_that_starts_like_the_placeholder_refuses() {
            let draft = with_box(V176, "Try \"npm test\" again");
            let (fx, mut term) = Fixture::with_terminal("send-try-draft", None, &draft);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(CHAT_REFUSED, "a draft is in the terminal's box")
            );
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        /// Main's idle box showing the agent's suggested next prompt, drawn
        /// dim, and the same box with `hello` typed over it.
        const SUGGESTION: &str = include_str!("../screen/fixtures/claude--suggestion.txt");
        const SUGGESTION_TYPED: &str =
            include_str!("../screen/fixtures/claude--suggestion-typed.txt");

        #[tokio::test]
        async fn a_send_over_a_suggestion_is_sent() {
            let (fx, mut term) = Fixture::with_terminal("send-suggestion", None, SUGGESTION);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hello").await;
            assert_eq!(term.typed().await, paste("hello"));
            term.show(SUGGESTION_TYPED).await;
            assert_eq!(term.typed().await, ENTER);
            term.show(SUGGESTION).await;
            term.lane_free().await;
            sent(next_message(&mut s_rx).await, "r-send");
            assert!(drain(&mut s_rx).is_empty(), "nothing follows the ChatSent");
        }

        #[tokio::test]
        async fn a_draft_typed_over_a_suggestion_refuses() {
            let (fx, mut term) =
                Fixture::with_terminal("send-suggestion-typed", None, SUGGESTION_TYPED);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(CHAT_REFUSED, "a draft is in the terminal's box")
            );
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        /// Main's box holding a one-line draft.
        const DRAFT_ONE_LINE: &str = include_str!("../screen/fixtures/claude--draft-one-line.txt");
        /// Main's box holding two lines joined by a typed newline.
        const DRAFT_TWO_LINES: &str =
            include_str!("../screen/fixtures/claude--draft-two-lines.txt");
        /// Main's box holding a paste drawn as its placeholder.
        const DRAFT_PASTED: &str = include_str!("../screen/fixtures/claude--draft-pasted.txt");
        /// Main's box holding a draft taller than it shows.
        const DRAFT_SCROLLED: &str = include_str!("../screen/fixtures/claude--draft-scrolled.txt");
        /// Main's box holding an image's placeholder.
        const V186: &str = include_str!("../screen/fixtures/v186-main-image-draft.txt");

        const CLEAR_LINE: &[u8] = &[0x15];
        const ONE_LINE_TEXT: &str = "add a done command to todo.py";
        const TWO_LINE_TEXT: &str = "add a done command\nthen a list command";

        /// The one-line draft's box emptied: only its prompt is left.
        fn one_line_cleared() -> String {
            edited(DRAFT_ONE_LINE, "❯\u{a0}add a done command to todo.py", "❯")
        }

        /// The text and `cleared` of `msg`, which must be the pull's
        /// `ChatDraft` for `s1`.
        fn pulled(msg: DaemonMessage) -> (String, bool) {
            match msg {
                DaemonMessage::ChatDraft {
                    session_id,
                    request_id,
                    text,
                    cleared,
                } => {
                    assert_eq!(session_id, "s1");
                    assert_eq!(request_id.as_deref(), Some("r-pull"));
                    (text, cleared)
                }
                other => panic!("expected a ChatDraft, got {other:?}"),
            }
        }

        /// The code and message of `msg`, which must be the pull's `Error`.
        fn pull_refusal(msg: DaemonMessage) -> (String, String) {
            match msg {
                DaemonMessage::Error {
                    message,
                    code,
                    request_id,
                } => {
                    assert_eq!(request_id.as_deref(), Some("r-pull"));
                    (code.unwrap_or_default(), message)
                }
                other => panic!("expected an Error, got {other:?}"),
            }
        }

        /// Pull the draft of a terminal showing `first`: the refusal, and
        /// that nothing was typed.
        async fn pull_refused_on(tag: &str, first: &str) -> (String, String) {
            let (fx, mut term) = Fixture::with_terminal(tag, None, first);
            let (p_tx, mut p_rx) = mpsc::unbounded_channel();
            fx.pull_draft(&p_tx).await;
            let refusal = pull_refusal(next_message(&mut p_rx).await);
            assert!(term.typed_now().is_empty(), "{tag}: nothing is typed");
            refusal
        }

        /// Start pulling the one-line draft and see its first ctrl+u.
        async fn pull_one_line(tag: &str) -> (Fixture, Terminal, Inbox) {
            let (fx, mut term) = Fixture::with_terminal(tag, None, DRAFT_ONE_LINE);
            let (p_tx, p_rx) = mpsc::unbounded_channel();
            fx.pull_draft(&p_tx).await;
            assert_eq!(term.typed().await, CLEAR_LINE, "the first ctrl+u");
            (fx, term, p_rx)
        }

        #[tokio::test]
        async fn a_one_line_draft_is_pulled_with_one_clear() {
            let (_fx, mut term, mut p_rx) = pull_one_line("pull-one-line").await;
            term.show(&one_line_cleared()).await;
            assert_eq!(
                pulled(next_message(&mut p_rx).await),
                (ONE_LINE_TEXT.to_owned(), true)
            );
            term.lane_free().await;
            assert!(term.typed_now().is_empty(), "nothing more is typed");
        }

        #[tokio::test]
        async fn a_two_line_draft_is_pulled_line_by_line() {
            let (fx, mut term) = Fixture::with_terminal("pull-two-lines", None, DRAFT_TWO_LINES);
            let (p_tx, mut p_rx) = mpsc::unbounded_channel();
            fx.pull_draft(&p_tx).await;
            let second_row_emptied = edited(DRAFT_TWO_LINES, "  then a list command", "  ");
            let second_row_gone = edited(DRAFT_TWO_LINES, "\x1b[0m  then a list command\n", "");
            let emptied = edited(&second_row_gone, "❯\u{a0}add a done command", "❯");
            for frame in [&second_row_emptied, &second_row_gone, &emptied] {
                assert_eq!(term.typed().await, CLEAR_LINE);
                term.show(frame).await;
            }
            assert_eq!(
                pulled(next_message(&mut p_rx).await),
                (TWO_LINE_TEXT.to_owned(), true)
            );
            term.lane_free().await;
            assert!(term.typed_now().is_empty(), "no fourth press");
        }

        /// After the first press the box scrolls to show a line the pull
        /// never read, which a further press would delete.
        #[tokio::test]
        async fn a_line_it_never_read_coming_into_view_stops_the_pull() {
            let scrolled = edited(
                &edited(DRAFT_TWO_LINES, "add a done command", "an older line"),
                "then a list command",
                "add a done command",
            );
            let (fx, mut term) = Fixture::with_terminal("pull-unread-line", None, DRAFT_TWO_LINES);
            let (p_tx, mut p_rx) = mpsc::unbounded_channel();
            fx.pull_draft(&p_tx).await;
            assert_eq!(term.typed().await, CLEAR_LINE, "the first ctrl+u");
            term.show(&scrolled).await;
            assert_eq!(
                pulled(next_message(&mut p_rx).await),
                (TWO_LINE_TEXT.to_owned(), false)
            );
            term.lane_free().await;
            assert!(term.typed_now().is_empty(), "no second press");
        }

        #[tokio::test]
        async fn a_pasted_draft_is_refused_before_any_key() {
            let pasted = "the draft holds pasted text or an image; \
                          send it as it stands or clear it";
            for (tag, first) in [("pull-pasted", DRAFT_PASTED), ("pull-image", V186)] {
                assert_eq!(
                    pull_refused_on(tag, first).await,
                    refused(CHAT_REFUSED, pasted),
                    "{tag}"
                );
            }
        }

        #[tokio::test]
        async fn a_scrolled_draft_is_refused_before_any_key() {
            assert_eq!(
                pull_refused_on("pull-scrolled", DRAFT_SCROLLED).await,
                refused(
                    CHAT_REFUSED,
                    "the draft is taller than the box shows; \
                     send it as it stands or clear it in the terminal"
                )
            );
        }

        #[tokio::test]
        async fn an_empty_box_or_a_suggestion_has_no_draft_to_pull() {
            for (tag, first) in [
                ("pull-empty", V176),
                ("pull-suggestion", SUGGESTION),
                ("pull-working", C32),
            ] {
                assert_eq!(
                    pull_refused_on(tag, first).await,
                    refused(CHAT_REFUSED, "the terminal's box holds no draft"),
                    "{tag}"
                );
            }
        }

        #[tokio::test]
        async fn a_dialog_or_an_overlay_pulls_nothing() {
            assert_eq!(
                pull_refused_on("pull-dialog", PERMISSION).await,
                refused(CHAT_REFUSED, "a dialog is open in the terminal")
            );
            assert_eq!(
                pull_refused_on("pull-overlay", V141_BTW).await,
                refused(CHAT_REFUSED, "the terminal is not at its prompt")
            );
            assert_eq!(
                pull_refused_on("pull-picker", V140).await,
                refused(CHAT_REFUSED, "a dialog is open in the terminal")
            );
        }

        #[tokio::test]
        async fn a_draft_in_an_agents_view_is_not_pulled() {
            let draft = edited(
                V174,
                "❯\u{a0}Message @general-purpose…",
                "❯ a draft for the agent",
            );
            assert_eq!(
                pull_refused_on("pull-agent-view", &draft).await,
                refused(
                    CHAT_REFUSED,
                    "the draft is in an agent's view, not the main conversation"
                )
            );
        }

        #[tokio::test]
        async fn a_prompt_pending_before_a_pull_refuses() {
            let (fx, mut term) = Fixture::with_terminal("pull-pending", None, DRAFT_ONE_LINE);
            fx.hub.sessions.update("s1", |record| {
                record.pending_input = Some(PendingInput::Permission {
                    tool_name: "Bash".to_owned(),
                    summary: "ls".to_owned(),
                });
            });
            let (p_tx, mut p_rx) = mpsc::unbounded_channel();
            fx.pull_draft(&p_tx).await;
            assert_eq!(
                pull_refusal(next_message(&mut p_rx).await),
                refused(
                    CHAT_REFUSED,
                    "Claude is waiting for an answer in the terminal"
                )
            );
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        #[tokio::test]
        async fn an_owner_key_mid_pull_stops_it_and_returns_the_text() {
            let (_fx, mut term, mut p_rx) = pull_one_line("pull-owner-key").await;
            term.pty.typing().owner_typed();
            term.show(DRAFT_ONE_LINE).await;
            assert_eq!(
                pulled(next_message(&mut p_rx).await),
                (ONE_LINE_TEXT.to_owned(), false)
            );
            term.lane_free().await;
            assert!(term.typed_now().is_empty(), "no second press");
        }

        /// On a paused clock, so the press's wait for output runs out at
        /// once.
        #[tokio::test(start_paused = true)]
        async fn a_press_that_changes_nothing_ends_the_pull() {
            let (_fx, mut term, mut p_rx) = pull_one_line("pull-no-output").await;
            assert_eq!(
                pulled(next_message(&mut p_rx).await),
                (ONE_LINE_TEXT.to_owned(), false)
            );
            term.lane_free().await;
            assert!(term.typed_now().is_empty(), "one press");
        }

        #[tokio::test]
        async fn a_box_that_keeps_its_draft_stops_at_the_cap() {
            let (_fx, mut term, mut p_rx) = pull_one_line("pull-cap").await;
            term.show(DRAFT_ONE_LINE).await;
            for press in 2..=4 {
                assert_eq!(term.typed().await, CLEAR_LINE, "press {press}");
                term.show(DRAFT_ONE_LINE).await;
            }
            assert_eq!(
                pulled(next_message(&mut p_rx).await),
                (ONE_LINE_TEXT.to_owned(), false)
            );
            term.lane_free().await;
            assert!(term.typed_now().is_empty(), "2·1+2 presses, no more");
        }

        #[tokio::test]
        async fn a_dialog_mid_pull_stops_it() {
            let (_fx, mut term, mut p_rx) = pull_one_line("pull-dialog-mid").await;
            term.show(PERMISSION).await;
            assert_eq!(
                pulled(next_message(&mut p_rx).await),
                (ONE_LINE_TEXT.to_owned(), false)
            );
            term.lane_free().await;
            assert!(term.typed_now().is_empty(), "no more presses");
        }

        #[tokio::test]
        async fn a_prompt_raised_mid_pull_stops_it() {
            let (fx, mut term, mut p_rx) = pull_one_line("pull-prompt-mid").await;
            fx.hub.sessions.update("s1", |record| {
                record.pending_input = Some(PendingInput::Permission {
                    tool_name: "Bash".to_owned(),
                    summary: "ls".to_owned(),
                });
            });
            term.show(DRAFT_ONE_LINE).await;
            assert_eq!(
                pulled(next_message(&mut p_rx).await),
                (ONE_LINE_TEXT.to_owned(), false)
            );
            term.lane_free().await;
            assert!(term.typed_now().is_empty(), "no more presses");
        }

        #[tokio::test]
        async fn a_removed_session_mid_pull_returns_its_text() {
            let (fx, mut term, mut p_rx) = pull_one_line("pull-removed").await;
            fx.hub.sessions.remove("s1");
            term.show(DRAFT_ONE_LINE).await;
            assert_eq!(
                pulled(next_message(&mut p_rx).await),
                (ONE_LINE_TEXT.to_owned(), false)
            );
            term.lane_free().await;
            assert!(term.typed_now().is_empty(), "no more presses");
        }

        /// The ceiling passes while the pull waits on its first press.
        #[tokio::test]
        async fn a_ceiling_after_a_press_returns_the_text() {
            let (fx, mut term) = Fixture::with_terminal("pull-ceiling", None, DRAFT_ONE_LINE);
            let target =
                crate::server::chat::send_target(&fx.hub, "s1").expect("s1 has a terminal");
            let (p_tx, _p_rx) = mpsc::unbounded_channel();
            tokio::time::pause();
            let pulling = tokio::spawn(async move {
                crate::chat_draft::pull_within(&target, &p_tx, crate::view_drive::KEY_WAIT / 2)
                    .await
            });
            assert_eq!(term.typed().await, CLEAR_LINE);
            let pulled = pulling.await.expect("the pull ran");
            assert_eq!(
                pulled.map(|pulled| (pulled.text, pulled.cleared)),
                Ok((ONE_LINE_TEXT.to_owned(), false))
            );
            assert!(term.typed_now().is_empty(), "one press");
        }

        #[tokio::test]
        async fn a_pull_while_a_send_holds_the_lane_is_busy() {
            let (fx, mut term) = Fixture::with_terminal("pull-busy", None, DRAFT_ONE_LINE);
            let _held = term
                .pty
                .typing()
                .try_take(Holder::ChatSend)
                .expect("a free lane");
            let (p_tx, mut p_rx) = mpsc::unbounded_channel();
            fx.pull_draft(&p_tx).await;
            assert_eq!(
                pull_refusal(next_message(&mut p_rx).await),
                refused(BUSY, "another message is being typed")
            );
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        #[tokio::test]
        async fn a_send_or_an_answer_during_a_pull_is_busy() {
            let (fx, mut term) = Fixture::with_terminal("pull-held", None, DRAFT_ONE_LINE);
            let _held = term
                .pty
                .typing()
                .try_take(Holder::ChatPull)
                .expect("a free lane");
            let pulling = refused(BUSY, "the terminal's draft is being pulled into the chat");
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            assert_eq!(next_refusal(&mut s_rx).await, pulling, "a send");
            let answer = ClientMessage::ChatAnswer {
                session_id: "s1".to_owned(),
                prompt_id: "p1".to_owned(),
                answer: protocol::ChatAnswerKind::Submit,
                request_id: Some("r-send".to_owned()),
            };
            dispatch_on(&fx.hub, answer, 9, &s_tx).await;
            assert_eq!(next_refusal(&mut s_rx).await, pulling, "an answer");
            fx.send_draft(&s_tx).await;
            assert_eq!(next_refusal(&mut s_rx).await, pulling, "a draft's send");
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        /// The code and message of `msg`, which must be the clear's `Error`.
        fn clear_refusal(msg: DaemonMessage) -> (String, String) {
            match msg {
                DaemonMessage::Error {
                    message,
                    code,
                    request_id,
                } => {
                    assert_eq!(request_id.as_deref(), Some("r-clear"));
                    (code.unwrap_or_default(), message)
                }
                other => panic!("expected an Error, got {other:?}"),
            }
        }

        /// Clear the draft of a terminal showing `first`, whose box reads
        /// `emptied` after the first press: one press, and no answer.
        async fn cleared_with_one_press(tag: &str, first: &str, emptied: &str) {
            let (fx, mut term) = Fixture::with_terminal(tag, None, first);
            let (c_tx, mut c_rx) = mpsc::unbounded_channel();
            fx.clear_draft(&c_tx).await;
            assert_eq!(term.typed().await, CLEAR_LINE, "{tag}: the first ctrl+u");
            term.show(emptied).await;
            term.lane_free().await;
            assert!(term.typed_now().is_empty(), "{tag}: one press");
            assert!(drain(&mut c_rx).is_empty(), "{tag}: nothing answers");
        }

        #[tokio::test]
        async fn a_clear_empties_a_typed_draft_and_answers_nothing() {
            cleared_with_one_press("clear-one-line", DRAFT_ONE_LINE, &one_line_cleared()).await;
        }

        #[tokio::test]
        async fn a_clear_empties_a_pasted_and_an_image_draft() {
            let pasted = edited(
                DRAFT_PASTED,
                "❯\u{a0}fix these: [Pasted text #1 +40 lines]  then sort them",
                "❯",
            );
            cleared_with_one_press("clear-pasted", DRAFT_PASTED, &pasted).await;
            let image = edited(
                V186,
                "❯\u{a0}[Image #1] what colour is this square? Reply with one word.",
                "❯",
            );
            cleared_with_one_press("clear-image", V186, &image).await;
        }

        #[tokio::test]
        async fn a_clear_refuses_a_scrolled_draft_before_any_key() {
            let (fx, mut term) = Fixture::with_terminal("clear-scrolled", None, DRAFT_SCROLLED);
            let (c_tx, mut c_rx) = mpsc::unbounded_channel();
            fx.clear_draft(&c_tx).await;
            assert_eq!(
                clear_refusal(next_message(&mut c_rx).await),
                refused(
                    CHAT_REFUSED,
                    "the draft is taller than the box shows; \
                     send it as it stands or clear it in the terminal"
                )
            );
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        /// On a paused clock, so the press's wait for output runs out at
        /// once: the terminal never answers the first press.
        #[tokio::test(start_paused = true)]
        async fn a_clear_that_leaves_part_of_the_draft_says_so() {
            let (fx, mut term) = Fixture::with_terminal("clear-partial", None, DRAFT_ONE_LINE);
            let (c_tx, mut c_rx) = mpsc::unbounded_channel();
            fx.clear_draft(&c_tx).await;
            assert_eq!(term.typed().await, CLEAR_LINE, "the first ctrl+u");
            assert_eq!(
                clear_refusal(next_message(&mut c_rx).await),
                refused(
                    CHAT_REFUSED,
                    "part of the draft is still in the terminal's box; \
                     clear the rest in the terminal"
                )
            );
            term.lane_free().await;
            assert!(term.typed_now().is_empty(), "one press");
        }

        /// The first message on `inbox` if it comes before a 1 ms timer: on
        /// a paused clock no timer fires while a task can still run, so a
        /// message means the writer answered without waiting for the lane.
        async fn at_once(inbox: &mut Inbox) -> Option<DaemonMessage> {
            tokio::select! {
                biased;
                msg = inbox.recv() => msg,
                () = tokio::time::sleep(Duration::from_millis(1)) => None,
            }
        }

        /// On a paused clock, so the view switch gives the lane back inside
        /// the clear's wait for it, whatever the machine's load.
        #[tokio::test(start_paused = true)]
        async fn a_draft_clear_waits_out_a_view_switch() {
            let (fx, mut term) = Fixture::with_terminal("clear-view", None, DRAFT_ONE_LINE);
            let viewing = term
                .pty
                .typing()
                .try_take(Holder::ViewReturn)
                .expect("a free lane");
            let (c_tx, mut c_rx) = mpsc::unbounded_channel();
            fx.clear_draft(&c_tx).await;
            assert!(
                at_once(&mut c_rx).await.is_none(),
                "the clear waits for the lane"
            );
            assert!(
                term.typed_now().is_empty(),
                "nothing is typed while it waits"
            );
            drop(viewing);
            assert_eq!(term.typed().await, CLEAR_LINE, "the clear went on");
            term.show(&one_line_cleared()).await;
            term.lane_free().await;
            assert!(drain(&mut c_rx).is_empty(), "nothing answers the clear");
        }

        /// On a paused clock, as `a_second_send_is_busy`: a refusal before a
        /// 1 ms timer is one that never waited for the lane.
        #[tokio::test(start_paused = true)]
        async fn a_draft_clear_is_busy_at_once_behind_a_chat_writer() {
            let (fx, mut term) = Fixture::with_terminal("clear-busy", None, DRAFT_ONE_LINE);
            let clearing = "the terminal's draft is being cleared from the chat";
            for (holder, text) in [
                (Holder::ChatSend, "another message is being typed"),
                (Holder::ChatAnswer, "another message is being typed"),
                (
                    Holder::ChatPull,
                    "the terminal's draft is being pulled into the chat",
                ),
                (Holder::ChatClear, clearing),
            ] {
                let _held = term.pty.typing().try_take(holder).expect("a free lane");
                let (c_tx, mut c_rx) = mpsc::unbounded_channel();
                fx.clear_draft(&c_tx).await;
                let refusal = at_once(&mut c_rx).await.expect("refused at once");
                assert_eq!(clear_refusal(refusal), refused(BUSY, text), "{holder:?}");
            }
            let _clearing = term
                .pty
                .typing()
                .try_take(Holder::ChatClear)
                .expect("a free lane");
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            let send = at_once(&mut s_rx).await.expect("a send is refused at once");
            assert_eq!(refusal_of(send), refused(BUSY, clearing), "a send");
            fx.send_draft(&s_tx).await;
            let send = at_once(&mut s_rx)
                .await
                .expect("a draft's send is refused at once");
            assert_eq!(refusal_of(send), refused(BUSY, clearing), "a draft's send");
            fx.pull_draft(&s_tx).await;
            let pull = at_once(&mut s_rx).await.expect("a pull is refused at once");
            assert_eq!(pull_refusal(pull), refused(BUSY, clearing), "a pull");
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        /// On a paused clock, so the owner's key lands after the clear took
        /// the lane and before its settled reading lets it press.
        #[tokio::test(start_paused = true)]
        async fn a_draft_clear_refuses_an_owner_key_before_its_first_press() {
            let (fx, mut term) = Fixture::with_terminal("clear-owner-key", None, DRAFT_ONE_LINE);
            let (c_tx, mut c_rx) = mpsc::unbounded_channel();
            fx.clear_draft(&c_tx).await;
            for _ in 0..1000 {
                if term.pty.typing().holder() == Some(Holder::ChatClear) {
                    break;
                }
                tokio::task::yield_now().await;
            }
            assert_eq!(
                term.pty.typing().holder(),
                Some(Holder::ChatClear),
                "the clear took the lane"
            );
            term.pty.typing().owner_typed();
            assert_eq!(
                clear_refusal(next_message(&mut c_rx).await),
                refused(CHAT_REFUSED, "someone typed in the terminal")
            );
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        #[tokio::test]
        async fn chat_pull_and_send_draft_are_handled() {
            let fx = Fixture::new("pull-no-terminal", None);
            let (tx, mut rx) = mpsc::unbounded_channel();
            for msg in [
                ClientMessage::ChatPullDraft {
                    session_id: "nope".to_owned(),
                    request_id: Some("r-pull".to_owned()),
                },
                ClientMessage::ChatSendDraft {
                    session_id: "nope".to_owned(),
                    request_id: Some("r-pull".to_owned()),
                },
            ] {
                dispatch_on(&fx.hub, msg, 9, &tx).await;
                assert_eq!(
                    pull_refusal(next_message(&mut rx).await),
                    refused(protocol::error_codes::NOT_FOUND, "unknown session: nope")
                );
            }
            fx.pull_draft(&tx).await;
            assert_eq!(
                pull_refusal(next_message(&mut rx).await),
                refused(
                    protocol::error_codes::NO_SCREEN,
                    "the session has no terminal"
                )
            );
            fx.send_draft(&tx).await;
            assert_eq!(
                next_refusal(&mut rx).await,
                refused(
                    protocol::error_codes::NO_SCREEN,
                    "the session has no terminal"
                )
            );
        }

        /// Send the draft of a terminal showing `first` on a loaded chat: the
        /// pending entries the Enter added, once the send gave the lane back
        /// unrefused.
        async fn draft_sent_on(tag: &str, first: &str) -> Vec<(String, String)> {
            let (fx, mut term) = Fixture::with_terminal(tag, Some("conv-a"), first);
            fx.append("conv-a", &[user(1)]);
            let (a_tx, mut a_rx) = mpsc::unbounded_channel();
            fx.load(1, &a_tx, "ra").await;
            ids_until(&mut a_rx, "u-1").await;
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send_draft(&s_tx).await;
            assert_eq!(term.typed().await, ENTER, "{tag}: one Enter");
            term.show(V176).await;
            term.lane_free().await;
            assert!(
                drain(&mut s_rx).is_empty(),
                "{tag}: the send was not refused"
            );
            assert!(term.typed_now().is_empty(), "{tag}: nothing but the Enter");
            pending_added(&mut a_rx)
        }

        #[tokio::test]
        async fn a_draft_is_sent_with_one_enter() {
            let added = draft_sent_on("draft-send", DRAFT_ONE_LINE).await;
            assert!(
                matches!(added.as_slice(), [(id, text)]
                    if id.starts_with("pending:") && text == ONE_LINE_TEXT),
                "the pending entry carries the draft: {added:?}"
            );
        }

        #[tokio::test]
        async fn a_multi_row_draft_is_sent_with_no_pending_entry() {
            let added = draft_sent_on("draft-send-two", DRAFT_TWO_LINES).await;
            assert!(added.is_empty(), "{added:?}");
        }

        #[tokio::test]
        async fn a_pasted_draft_is_sent_as_it_stands() {
            let added = draft_sent_on("draft-send-pasted", DRAFT_PASTED).await;
            assert!(added.is_empty(), "{added:?}");
        }

        #[tokio::test]
        async fn send_draft_refuses_an_empty_box_and_a_suggestion() {
            for (tag, first) in [("draft-send-empty", V176), ("draft-send-sugg", SUGGESTION)] {
                let (fx, mut term) = Fixture::with_terminal(tag, None, first);
                let (s_tx, mut s_rx) = mpsc::unbounded_channel();
                fx.send_draft(&s_tx).await;
                assert_eq!(
                    next_refusal(&mut s_rx).await,
                    refused(CHAT_REFUSED, "the terminal's box holds no draft"),
                    "{tag}"
                );
                assert!(term.typed_now().is_empty(), "{tag}: nothing is typed");
            }
        }

        #[tokio::test]
        async fn send_draft_refuses_while_the_first_prompt_is_held() {
            let (fx, mut term) = Fixture::with_terminal("draft-send-held", None, DRAFT_ONE_LINE);
            term.pty.set_first_prompt_held(true);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send_draft(&s_tx).await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(
                    BUSY,
                    "This session's first prompt is still waiting to be typed."
                )
            );
            assert!(term.typed_now().is_empty(), "no Enter");
        }

        #[tokio::test]
        async fn an_owner_key_before_the_draft_enter_stops_it() {
            let (fx, mut term) = Fixture::with_terminal("draft-send-owner", None, DRAFT_ONE_LINE);
            let pty = Arc::clone(&term.pty);
            enter_seam::set(&term.pty, move || pty.typing().owner_typed());
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send_draft(&s_tx).await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(CHAT_REFUSED, "someone typed in the terminal")
            );
            assert!(term.typed_now().is_empty(), "no Enter");
        }

        #[tokio::test]
        async fn a_dialog_drawn_before_the_draft_enter_stops_it() {
            let (fx, mut term) = Fixture::with_terminal("draft-send-dialog", None, DRAFT_ONE_LINE);
            let screen = Arc::clone(&term.screen);
            enter_seam::set(&term.pty, move || {
                draw_on(&screen, PERMISSION);
            });
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send_draft(&s_tx).await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(CHAT_REFUSED, "a dialog is open in the terminal")
            );
            assert!(term.typed_now().is_empty(), "no Enter");
        }

        #[tokio::test]
        async fn a_message_that_starts_like_the_placeholder_is_sent() {
            let (fx, mut term) = Fixture::with_terminal("send-try-text", None, V176);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            send_through(&fx, &mut term, &s_tx, "Try \"npm test\" again").await;
            sent(next_message(&mut s_rx).await, "r-send");
            assert!(drain(&mut s_rx).is_empty(), "nothing follows the ChatSent");
        }

        #[tokio::test]
        async fn a_message_shaped_like_the_placeholder_never_shows() {
            let text = "Try \"npm test\"";
            let (fx, mut term) = Fixture::with_terminal("send-try-whole", None, V176);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, text).await;
            assert_eq!(term.typed().await, paste(text));
            let refusal = tokio::time::timeout(HANG, async {
                loop {
                    term.show(&with_box(V176, text)).await;
                    let next = tokio::time::timeout(Duration::from_millis(100), s_rx.recv());
                    if let Ok(msg) = next.await {
                        return msg.expect("the outbox is open");
                    }
                }
            })
            .await
            .expect("hung: the send was never refused");
            assert_eq!(
                refusal_of(refusal),
                refused(
                    CHAT_REFUSED,
                    "the message did not appear in the box; it may be left there"
                ),
                "the box reads as its placeholder"
            );
            assert!(term.typed_now().is_empty(), "no Enter");
        }

        #[tokio::test]
        async fn a_draft_with_a_blank_first_row_refuses_in_an_agents_view() {
            let placeholder = "❯\u{a0}Message @general-purpose…";
            assert!(V174.contains(placeholder));
            let draft = V174.replacen(placeholder, "❯\n  the rest of a draft", 1);
            let (fx, mut term) = Fixture::with_terminal("send-blank-first-row", None, &draft);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(CHAT_REFUSED, "a draft is in the terminal's box")
            );
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        #[tokio::test]
        async fn a_compaction_command_adds_its_pending_entry() {
            for (tag, text) in [
                ("send-compact", "/compact"),
                ("send-compact-args", "/compact keep the plan"),
            ] {
                let (fx, mut term) = Fixture::with_terminal(tag, Some("conv-a"), V176);
                fx.append("conv-a", &[user(1)]);
                let (a_tx, mut a_rx) = mpsc::unbounded_channel();
                fx.load(1, &a_tx, "ra").await;
                ids_until(&mut a_rx, "u-1").await;
                let (s_tx, mut s_rx) = mpsc::unbounded_channel();
                send_through(&fx, &mut term, &s_tx, text).await;
                sent(next_message(&mut s_rx).await, "r-send");
                let added = pending_added(&mut a_rx);
                assert!(
                    matches!(added.as_slice(), [(_, shown)] if shown == text),
                    "{text}: {added:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_drafted_compaction_command_adds_its_pending_entry() {
            let added = draft_sent_on("draft-send-compact", &with_box(V176, "/compact")).await;
            assert!(
                matches!(added.as_slice(), [(_, shown)] if shown == "/compact"),
                "{added:?}"
            );
            let added = draft_sent_on("draft-send-command", &with_box(V176, "/clear")).await;
            assert!(added.is_empty(), "{added:?}");
        }

        #[tokio::test]
        async fn a_command_adds_no_pending_entry() {
            let (fx, mut term) = Fixture::with_terminal("send-command", Some("conv-a"), V176);
            fx.append("conv-a", &[user(1)]);
            let (a_tx, mut a_rx) = mpsc::unbounded_channel();
            fx.load(1, &a_tx, "ra").await;
            ids_until(&mut a_rx, "u-1").await;
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            send_through(&fx, &mut term, &s_tx, "/clear").await;
            send_through(&fx, &mut term, &s_tx, " !ls").await;
            sent(next_message(&mut s_rx).await, "r-send");
            sent(next_message(&mut s_rx).await, "r-send");
            assert!(
                drain(&mut s_rx).is_empty(),
                "nothing follows the two ChatSents"
            );
            assert_eq!(
                pending_added(&mut a_rx),
                Vec::<(String, String)>::new(),
                "only a compaction's command waits in the chat"
            );
        }

        #[tokio::test]
        async fn an_ended_agent_refuses() {
            type End = fn(&mut crate::session::SessionRecord);
            let ended: [(&str, End); 2] = [
                ("announced", |record| record.agent_exit_announced = true),
                ("shell-named", |record| {
                    record.program_name = record.shell_label.clone();
                }),
            ];
            for (name, end) in ended {
                let (fx, mut term) =
                    Fixture::with_terminal(&format!("send-ended-{name}"), None, V176);
                fx.hub.sessions.update("s1", |record| {
                    record.agent_in_shell = true;
                    record.shell_label = Some("pwsh".to_owned());
                    end(record);
                });
                let (s_tx, mut s_rx) = mpsc::unbounded_channel();
                fx.send(&s_tx, "hi").await;
                assert_eq!(
                    next_refusal(&mut s_rx).await,
                    refused(CHAT_REFUSED, "the agent is not running in this session"),
                    "{name}"
                );
                assert!(term.typed_now().is_empty(), "{name}: nothing is typed");
            }
        }

        #[tokio::test]
        async fn an_owner_key_mid_send_stops_it() {
            let (fx, mut term) = Fixture::with_terminal("send-owner-key", None, V176);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            assert_eq!(term.typed().await, paste("hi"));
            term.pty.typing().owner_typed();
            term.show(&with_box(V176, "hi")).await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(
                    CHAT_REFUSED,
                    "someone typed in the terminal; the message was left in the box"
                )
            );
            assert!(term.typed_now().is_empty(), "no Enter");
        }

        #[tokio::test]
        async fn a_pending_prompt_refuses() {
            let (fx, mut term) = Fixture::with_terminal("send-pending-prompt", None, V176);
            fx.hub.sessions.update("s1", |record| {
                record.pending_input = Some(PendingInput::Permission {
                    tool_name: "Bash".to_owned(),
                    summary: "ls".to_owned(),
                });
            });
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(
                    CHAT_REFUSED,
                    "Claude is waiting for an answer in the terminal"
                )
            );
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        /// On a paused clock, so the refusal racing a 1 ms timer shows by the
        /// order of events whether the send waited for the lane: no timer
        /// fires while a task can still run.
        #[tokio::test(start_paused = true)]
        async fn a_second_send_is_busy() {
            let (fx, mut term) = Fixture::with_terminal("send-busy", None, V176);
            let _held = term
                .pty
                .typing()
                .try_take(Holder::ChatSend)
                .expect("a free lane");
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            let first = tokio::select! {
                biased;
                msg = s_rx.recv() => msg,
                () = tokio::time::sleep(Duration::from_millis(1)) => None,
            };
            let refusal = first.expect("the send was refused before any wait for the lane");
            assert_eq!(
                refusal_of(refusal),
                refused(BUSY, "another message is being typed")
            );
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        #[tokio::test]
        async fn a_send_waits_out_a_view_switch_then_refuses_busy() {
            let (fx, mut term) = Fixture::with_terminal("send-busy-view", None, V176);
            let _held = term
                .pty
                .typing()
                .try_take(Holder::ViewReturn)
                .expect("a free lane");
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            fx.send(&s_tx, "hi").await;
            assert_eq!(
                next_refusal(&mut s_rx).await,
                refused(BUSY, "the terminal is switching views")
            );
            assert!(term.typed_now().is_empty(), "nothing is typed");
        }

        #[tokio::test]
        async fn two_identical_sends_clear_in_order() {
            let (fx, mut term) = Fixture::with_terminal("send-twice", Some("conv-a"), V176);
            fx.append("conv-a", &[user(1)]);
            let (a_tx, mut a_rx) = mpsc::unbounded_channel();
            fx.load(1, &a_tx, "ra").await;
            ids_until(&mut a_rx, "u-1").await;
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            send_through(&fx, &mut term, &s_tx, "same").await;
            send_through(&fx, &mut term, &s_tx, "same").await;
            sent(next_message(&mut s_rx).await, "r-send");
            sent(next_message(&mut s_rx).await, "r-send");
            assert!(
                drain(&mut s_rx).is_empty(),
                "nothing follows the two ChatSents"
            );
            let pending: Vec<String> = pending_added(&mut a_rx)
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            assert_eq!(pending.len(), 2, "{pending:?}");
            fx.append("conv-a", &[prompt("u-2", 2, None, "same")]);
            let (entries, removed) = next_append(&mut a_rx).await;
            assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-2"]);
            assert_eq!(removed, [pending[0].clone()], "the oldest goes first");
            fx.append("conv-a", &[prompt("u-3", 3, None, " same ")]);
            let (entries, removed) = next_append(&mut a_rx).await;
            assert_eq!(entries.iter().map(id_of).collect::<Vec<_>>(), ["u-3"]);
            assert_eq!(removed, [pending[1].clone()]);
        }

        #[tokio::test]
        async fn an_unloaded_chat_adds_no_pending_entry() {
            let (fx, mut term) = Fixture::with_terminal("send-unloaded", Some("conv-a"), V176);
            fx.append("conv-a", &[user(1)]);
            let (s_tx, mut s_rx) = mpsc::unbounded_channel();
            send_through(&fx, &mut term, &s_tx, "solo").await;
            sent(next_message(&mut s_rx).await, "r-send");
            assert!(drain(&mut s_rx).is_empty(), "nothing follows the ChatSent");
            let (a_tx, mut a_rx) = mpsc::unbounded_channel();
            fx.load(1, &a_tx, "ra").await;
            let shown = ids_until(&mut a_rx, "u-1").await;
            assert_eq!(shown, ["u-1"], "no pending entry was kept for a later load");
        }

        /// Chat answers typed into a recording PTY while the test plays the
        /// TUI, as the sends are.
        mod answer {
            use super::*;
            use crate::screen::dialogs::{read, recipe_for};
            use protocol::error_codes::{INVALID_REQUEST, NO_SCREEN};
            use protocol::{ChatAnswerKind, SessionStatus};

            const V01: &str = include_str!("../screen/fixtures/v01-start.txt");
            const MCP_SERVER: &str =
                include_str!("../screen/fixtures/claude--mcp-server-prompt.txt");
            const V21: &str = include_str!("../screen/fixtures/v21-perm-bash.txt");
            const V22: &str = include_str!("../screen/fixtures/v22-perm-bash.txt");
            const V23: &str = include_str!("../screen/fixtures/v23-amend-open.txt");
            const V24: &str = include_str!("../screen/fixtures/v24-amend-typed.txt");
            const V32: &str = include_str!("../screen/fixtures/v32-ask-q2.txt");
            const V33: &str = include_str!("../screen/fixtures/v33-ask-q2-toggled.txt");
            const V38: &str = include_str!("../screen/fixtures/v38-ask-q3.txt");
            const V42: &str = include_str!("../screen/fixtures/v42-ask-review.txt");
            const V51: &str = include_str!("../screen/fixtures/v51-plan-dialog.txt");
            const V52: &str = include_str!("../screen/fixtures/v52-plan-feedback-open.txt");
            const V53: &str = include_str!("../screen/fixtures/v53-plan-feedback-typed.txt");
            const V152: &str = include_str!("../screen/fixtures/v152-heads-up-collapsed.txt");
            const OFFER_CLIPPED: &str =
                include_str!("../screen/fixtures/claude--v2330-heads-up-offer-60x20-clipped.txt");
            const OFFER_REVEALED: &str = include_str!(
                "../screen/fixtures/claude--v2330-heads-up-offer-60x20-after-ctrlx-tab.txt"
            );
            const EXPLAINED: &str = include_str!("../screen/fixtures/v2319-heads-up-explained.txt");
            const CHAT_IN_MAIN_FILLED: &str =
                include_str!("../screen/fixtures/v171-main-chat-in-main-draft-carried.txt");
            const OFFER_DIGIT_IN_BOX: &str = include_str!(
                "../screen/fixtures/claude--v2330-heads-up-offer-60x20-clipped-digit1-unfocused.txt"
            );
            const V192: &str =
                include_str!("../screen/fixtures/v192-agent-view-ask-with-chat-about-this.txt");

            const TAB: &[u8] = b"\t";
            const LEFT: &[u8] = b"\x1b[D";

            /// Load `s1`'s chat on connection 1: the id the mirror gave the
            /// prompt on screen, and the loader's inbox.
            async fn loaded(fx: &Fixture) -> (String, Inbox) {
                let (a_tx, mut a_rx) = mpsc::unbounded_channel();
                fx.load(1, &a_tx, "ra").await;
                let (_, _, screen, _) = next_chat(&mut a_rx).await;
                let prompt = screen.prompt.expect("the screen shows a prompt");
                (prompt.id, a_rx)
            }

            async fn answer(fx: &Fixture, out_tx: &Outbox, prompt_id: &str, kind: ChatAnswerKind) {
                let msg = ClientMessage::ChatAnswer {
                    session_id: "s1".to_owned(),
                    prompt_id: prompt_id.to_owned(),
                    answer: kind,
                    request_id: Some("r-answer".to_owned()),
                };
                dispatch_on(&fx.hub, msg, 9, out_tx).await;
            }

            /// Load the chat on a terminal showing `first` and answer its
            /// prompt with `kind`.
            async fn answer_on(tag: &str, first: &str, kind: ChatAnswerKind) -> Answering {
                let (fx, term) = Fixture::with_terminal(tag, None, first);
                let (prompt_id, loader) = loaded(&fx).await;
                let (s_tx, s_rx) = mpsc::unbounded_channel();
                answer(&fx, &s_tx, &prompt_id, kind).await;
                Answering {
                    fx,
                    term,
                    prompt_id,
                    loader,
                    s_tx,
                    s_rx,
                }
            }

            /// An answer under way: the session, its terminal, the chat's
            /// loader and the answer's own inbox.
            struct Answering {
                fx: Fixture,
                term: Terminal,
                prompt_id: String,
                loader: Inbox,
                s_tx: Outbox,
                s_rx: Inbox,
            }

            impl Answering {
                /// The next write is `bytes`.
                async fn typed(&mut self, bytes: &[u8], what: &str) {
                    assert_eq!(self.term.typed().await, bytes, "{what}");
                }

                /// The answer still holds the lane and types nothing more
                /// until the screen moves.
                fn waits(&mut self, what: &str) {
                    assert_eq!(
                        self.term.pty.typing().holder(),
                        Some(Holder::ChatAnswer),
                        "{what}: the answer holds the lane"
                    );
                    assert!(
                        self.term.typed_now().is_empty(),
                        "{what}: no key before the screen moves"
                    );
                }

                /// The answer ends and gives the lane back, unrefused.
                async fn answered(&mut self) {
                    self.term.lane_free().await;
                    assert!(
                        drain(&mut self.s_rx).is_empty(),
                        "the answer was not refused"
                    );
                }

                async fn refusal(&mut self) -> (String, String) {
                    answer_refusal(next_message(&mut self.s_rx).await)
                }
            }

            /// The code and message of `msg`, which must be the answer's
            /// `Error`.
            fn answer_refusal(msg: DaemonMessage) -> (String, String) {
                match msg {
                    DaemonMessage::Error {
                        message,
                        code,
                        request_id,
                    } => {
                        assert_eq!(request_id.as_deref(), Some("r-answer"));
                        (code.unwrap_or_default(), message)
                    }
                    other => panic!("expected an Error, got {other:?}"),
                }
            }

            fn option(number: u32) -> ChatAnswerKind {
                ChatAnswerKind::Option { number }
            }

            #[tokio::test]
            async fn permission_allow_and_deny_type_their_digit() {
                for (number, digit) in [(1, b"1"), (4, b"4")] {
                    let mut a =
                        answer_on(&format!("answer-perm-{number}"), PERMISSION, option(number))
                            .await;
                    a.typed(digit, "the option's digit, no Enter").await;
                    a.waits("the digit");
                    a.term.show(C32).await;
                    a.answered().await;
                }
            }

            #[tokio::test]
            async fn a_single_choice_question_types_its_digit() {
                let mut a = answer_on("answer-single", QUESTION, option(2)).await;
                a.typed(b"2", "the option's digit").await;
                a.waits("the digit");
                a.term.show(C32).await;
                a.answered().await;
            }

            #[tokio::test]
            async fn type_something_moves_to_its_row_then_types() {
                let text = || ChatAnswerKind::TypeSomething {
                    text: "fuzz tests".to_owned(),
                };
                let mut a = answer_on("answer-type-something", QUESTION, text()).await;
                for n in 1..=3 {
                    a.typed(DOWN, &format!("Down {n}")).await;
                }
                a.waits("the Downs");
                let on_row = edited(
                    &edited(QUESTION, "  ❯ 1. sub", "    1. sub"),
                    "    4. Type something.",
                    "  ❯ 4. Type something.",
                );
                a.term.show(&on_row).await;
                a.typed(b"A", "A enters vim's insert mode").await;
                a.term
                    .show(&edited(&on_row, "  ❯ 4. Type something.", "  ❯ 4. A"))
                    .await;
                a.typed(b"\x7f", "Backspace takes the A back").await;
                a.term.show(&on_row).await;
                a.typed(b"fuzz tests", "the text, as typed").await;
                a.waits("the text");
                a.term
                    .show(&edited(
                        &on_row,
                        "  ❯ 4. Type something.",
                        "  ❯ 4. fuzz tests",
                    ))
                    .await;
                a.typed(ENTER, "then Enter, once the field shows the text")
                    .await;
                a.waits("the Enter");
                a.term.show(C32).await;
                a.answered().await;
            }

            #[tokio::test]
            async fn a_multi_select_toggles_then_submits() {
                let mut a =
                    answer_on("answer-multi", V33, ChatAnswerKind::Toggle { number: 3 }).await;
                a.typed(b"3", "the option's digit").await;
                a.waits("the toggle");
                let unticked = edited(V33, "  3. [✔] edge cases", "  3. [ ] edge cases");
                a.term.show(&unticked).await;
                a.answered().await;

                // A tick is not a new prompt: the id stays.
                answer(&a.fx, &a.s_tx, &a.prompt_id, ChatAnswerKind::Submit).await;
                for n in 1..=5 {
                    a.typed(DOWN, &format!("Down {n}")).await;
                }
                a.waits("the Downs to Next");
                a.term
                    .show(&edited(&unticked, "❯ 1. [✔] add", "  1. [✔] add"))
                    .await;
                a.typed(ENTER, "Enter on Next").await;
                a.waits("the Enter");
                a.term.show(V38).await;
                a.answered().await;
            }

            #[tokio::test]
            async fn a_plan_is_approved_with_its_digit() {
                let mut a = answer_on("answer-plan", V51, option(1)).await;
                a.typed(b"1", "the option's digit").await;
                a.waits("the digit");
                a.term.show(C32).await;
                a.answered().await;
            }

            #[tokio::test]
            async fn plan_feedback_opens_its_field_then_types() {
                let kind = ChatAnswerKind::TypeSomething {
                    text: "also test div(6, 3) == 2".to_owned(),
                };
                let mut a = answer_on("answer-plan-feedback", V51, kind).await;
                a.typed(b"3", "the feedback option's digit").await;
                a.waits("the digit");
                a.term.show(V52).await;
                a.typed(b"also test div(6, 3) == 2", "the text").await;
                a.waits("the text");
                a.term.show(V53).await;
                a.typed(ENTER, "then Enter, once the field shows the text")
                    .await;
                a.waits("the Enter");
                a.term.show(C32).await;
                a.answered().await;
            }

            #[tokio::test]
            async fn trust_moves_its_cursor_then_enters() {
                let mut a = answer_on("answer-trust", V01, option(2)).await;
                a.typed(DOWN, "Down to the second row").await;
                a.waits("the Down");
                let on_yes = edited(
                    &edited(V01, " ❯ No, exit", "   No, exit"),
                    "   Yes, I trust this folder",
                    " ❯ Yes, I trust this folder",
                );
                a.term.show(&on_yes).await;
                a.typed(ENTER, "then Enter").await;
                a.waits("the Enter");
                a.term.show(C32).await;
                a.answered().await;
            }

            #[tokio::test]
            async fn mcp_server_moves_its_cursor_then_enters() {
                let mut a = answer_on("answer-mcp-server", MCP_SERVER, option(1)).await;
                a.typed(UP, "Up to the second row").await;
                a.typed(UP, "Up to the first row").await;
                a.waits("the Ups");
                let on_use = edited(
                    &edited(
                        MCP_SERVER,
                        "  ❯ Continue without using this MCP server",
                        "    Continue without using this MCP server",
                    ),
                    "    Use this MCP server",
                    "  ❯ Use this MCP server",
                );
                a.term.show(&on_use).await;
                a.typed(ENTER, "then Enter").await;
                a.waits("the Enter");
                a.term.show(C32).await;
                a.answered().await;
            }

            #[tokio::test]
            async fn a_heads_up_types_its_bare_digit() {
                let mut a = answer_on("answer-heads-up", V152, option(2)).await;
                a.typed(b"2", "the bare digit").await;
                a.waits("the digit");
                a.term.show(C32).await;
                a.answered().await;
            }

            #[tokio::test]
            async fn a_heads_up_chat_in_main_session_that_fills_the_box_is_taken() {
                let mut a = answer_on("answer-heads-up-chat-in-main", EXPLAINED, option(2)).await;
                a.typed(b"2", "the bare digit").await;
                a.waits("the digit");
                a.term.show(CHAT_IN_MAIN_FILLED).await;
                a.answered().await;
            }

            #[tokio::test]
            async fn a_clipped_heads_up_reveals_its_choices() {
                let mut a = answer_on(
                    "answer-heads-up-reveal",
                    OFFER_CLIPPED,
                    ChatAnswerKind::Reveal,
                )
                .await;
                a.typed(b"\x18", "ctrl+x").await;
                a.typed(TAB, "then Tab, in the same step").await;
                a.waits("the chord");
                a.term.show(OFFER_REVEALED).await;
                a.answered().await;
                assert!(a.term.typed_now().is_empty(), "the keys are typed once");
            }

            #[tokio::test]
            async fn a_reveal_that_shows_no_choices_was_not_taken() {
                let mut a = answer_on(
                    "answer-heads-up-unrevealed",
                    OFFER_CLIPPED,
                    ChatAnswerKind::Reveal,
                )
                .await;
                a.typed(b"\x18", "ctrl+x").await;
                a.typed(TAB, "then Tab").await;
                a.term.show(OFFER_DIGIT_IN_BOX).await;
                assert_eq!(a.refusal().await, refused(CHAT_REFUSED, NOT_TAKEN));
                assert!(a.term.typed_now().is_empty(), "the keys are typed once");
            }

            #[tokio::test]
            async fn a_heads_up_digit_left_in_the_box_was_not_taken() {
                let mut a =
                    answer_on("answer-heads-up-digit-in-box", OFFER_REVEALED, option(1)).await;
                a.typed(b"1", "the bare digit").await;
                a.term.show(OFFER_DIGIT_IN_BOX).await;
                assert_eq!(a.refusal().await, refused(CHAT_REFUSED, NOT_TAKEN));
                assert!(a.term.typed_now().is_empty(), "nothing more is typed");
            }

            #[tokio::test]
            async fn allow_with_text_tabs_then_types_with_no_pending_entry() {
                let kind = ChatAnswerKind::AllowWithText {
                    text: "but print 6*8 instead".to_owned(),
                };
                // v23 is v22's Bash dialog with its amend field open.
                let mut a = answer_on("answer-allow-text", V22, kind).await;
                a.typed(TAB, "Tab opens the amend field").await;
                a.waits("the Tab");
                a.term.show(V23).await;
                a.typed(b"but print 6*8 instead", "the text").await;
                a.waits("the text");
                a.term.show(V24).await;
                a.typed(ENTER, "then Enter, once the field shows the text")
                    .await;
                a.waits("the Enter");
                a.term.show(C32).await;
                a.answered().await;
                assert!(
                    pending_added(&mut a.loader).is_empty(),
                    "the amend adds no pending entry"
                );
            }

            #[tokio::test]
            async fn deny_then_send_waits_for_the_box() {
                let deny = || ChatAnswerKind::DenyWithText {
                    text: "use 6*8".to_owned(),
                };
                let mut a = answer_on("answer-deny-send", PERMISSION, deny()).await;
                a.typed(b"4", "the No option's digit").await;
                a.waits("the denial");
                a.term.show(C32).await;
                a.typed(&paste("use 6*8"), "the message, once the box is back")
                    .await;
                a.term.show(&with_box(C32, "use 6*8")).await;
                a.typed(ENTER, "then Enter").await;
                let added = pending_added(&mut a.loader);
                assert!(
                    matches!(added.as_slice(), [(id, text)]
                        if id.starts_with("pending:") && text == "use 6*8"),
                    "the message is a pending entry, as a send's is: {added:?}"
                );
                a.term.show(C32).await;
                a.answered().await;

                let mut a = answer_on("answer-deny-no-box", PERMISSION, deny()).await;
                a.typed(b"4", "the No option's digit").await;
                a.term.show(V140).await;
                assert_eq!(
                    a.refusal().await,
                    refused(CHAT_REFUSED, DENIED_NOT_SENT),
                    "the dialog went, but the box never came back"
                );
                assert!(a.term.typed_now().is_empty(), "no paste");
            }

            const DENIED_NOT_SENT: &str = "the denial was typed, but the message was not sent";
            const NOT_TAKEN: &str = "the terminal did not take the answer";
            const PROMPT_GONE: &str = "the prompt is no longer up";

            fn deny_with(text: &str) -> ChatAnswerKind {
                ChatAnswerKind::DenyWithText {
                    text: text.to_owned(),
                }
            }

            #[tokio::test]
            async fn a_denial_the_screen_never_shows_was_not_taken() {
                let mut a = answer_on("answer-deny-unseen", PERMISSION, deny_with("x")).await;
                a.typed(b"4", "the No option's digit").await;
                assert_eq!(a.refusal().await, refused(CHAT_REFUSED, NOT_TAKEN));
                assert!(a.term.typed_now().is_empty(), "no paste");
            }

            #[tokio::test]
            async fn a_denial_followed_by_another_dialog_is_not_sent() {
                let mut a = answer_on("answer-deny-next", PERMISSION, deny_with("x")).await;
                a.typed(b"4", "the No option's digit").await;
                a.term.show(V21).await;
                assert_eq!(a.refusal().await, refused(CHAT_REFUSED, DENIED_NOT_SENT));
                assert!(a.term.typed_now().is_empty(), "no paste");
            }

            /// On a clock paused once the chat has loaded, so the ceiling
            /// expires, by the order of the timers alone, while the answer
            /// waits for the box after the dialog went.
            #[tokio::test]
            async fn a_ceiling_after_the_denial_says_it_was_typed() {
                let (fx, mut term) =
                    Fixture::with_terminal("answer-deny-ceiling", None, PERMISSION);
                let (prompt_id, _loader) = loaded(&fx).await;
                let target =
                    crate::server::chat::send_target(&fx.hub, "s1").expect("s1 has a terminal");
                tokio::time::pause();
                let answering = tokio::spawn(async move {
                    crate::chat_answer::answer_within(
                        &target,
                        &prompt_id,
                        &deny_with("x"),
                        crate::view_drive::KEY_WAIT / 2,
                    )
                    .await
                });
                assert_eq!(term.typed().await, b"4", "the No option's digit");
                term.show(V140).await;
                let answered = answering.await.expect("the answer ran");
                assert_eq!(
                    answered.map_err(|refusal| (refusal.code.to_owned(), refusal.message)),
                    Err(refused(CHAT_REFUSED, DENIED_NOT_SENT))
                );
                assert!(term.typed_now().is_empty(), "no paste");
            }

            #[tokio::test]
            async fn a_tab_that_only_repaints_stops_the_amend() {
                let kind = ChatAnswerKind::AllowWithText {
                    text: "but print 6*8 instead".to_owned(),
                };
                let mut a = answer_on("answer-allow-repaint", V22, kind).await;
                a.typed(TAB, "Tab opens the amend field").await;
                a.term.show(V22).await;
                assert_eq!(a.refusal().await, refused(CHAT_REFUSED, NOT_TAKEN));
                assert!(a.term.typed_now().is_empty(), "the text is never typed");
            }

            #[tokio::test]
            async fn a_feedback_digit_that_changes_nothing_stops_the_feedback() {
                let kind = ChatAnswerKind::TypeSomething {
                    text: "also test div".to_owned(),
                };
                let mut a = answer_on("answer-plan-repaint", V51, kind).await;
                a.typed(b"3", "the feedback option's digit").await;
                a.term.show(V51).await;
                assert_eq!(a.refusal().await, refused(CHAT_REFUSED, NOT_TAKEN));
                assert!(a.term.typed_now().is_empty(), "the text is never typed");
            }

            #[tokio::test]
            async fn a_return_to_another_prompt_types_no_answer() {
                let mut a = answer_on("answer-return-other", V174, option(2)).await;
                a.typed(DOWN, "Down to the panel").await;
                a.term.show(&v174_panel_on_main()).await;
                a.typed(ENTER, "Enter on main").await;
                a.term.show(V175).await;
                a.typed(UP, "Up to the box").await;
                // A dialog in main fails the return itself; a Heads up whose
                // options differ is a prompt the return reaches.
                a.term
                    .show(&edited(V176, "2: Knew this already", "2: Seen it"))
                    .await;
                assert_eq!(a.refusal().await, refused(CHAT_REFUSED, PROMPT_GONE));
                assert!(a.term.typed_now().is_empty(), "no digit");
            }

            #[tokio::test]
            async fn bad_text_in_an_agents_view_is_refused_before_any_key() {
                let kind = ChatAnswerKind::TypeSomething {
                    text: "a\x1b[Bb".to_owned(),
                };
                let mut a = answer_on("answer-agent-bad-text", V174, kind).await;
                assert_eq!(
                    a.refusal().await,
                    refused(INVALID_REQUEST, "the message holds a control character")
                );
                assert!(a.term.typed_now().is_empty(), "nothing is typed");
            }

            #[tokio::test]
            async fn a_permission_answer_followed_by_the_next_dialog_clears_it() {
                let mut a = answer_pending("answer-next-dialog", &bash_prompt("python -c")).await;
                // v21 is the next dialog: the file's creation, after c23's Bash.
                a.term.show(V21).await;
                a.answered().await;
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::Idle, None),
                    "the next dialog shows the answered one gone"
                );
            }

            #[tokio::test]
            async fn a_question_answer_moving_to_the_next_question_keeps_it_pending() {
                let pending = question_prompt("colour");
                let mut a = answer_question_pending("answer-next-question", &pending).await;
                a.term.show(V32).await;
                a.answered().await;
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::AwaitingInput, Some(pending)),
                    "the next question is the same card's next step"
                );
            }

            #[tokio::test]
            async fn a_question_answer_moving_to_the_review_keeps_it_pending() {
                let pending = question_prompt("colour");
                let mut a = answer_question_pending("answer-next-review", &pending).await;
                a.term.show(V42).await;
                a.answered().await;
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::AwaitingInput, Some(pending)),
                    "the review is the same card's last step"
                );
            }

            /// Answer the review of a hook-driven `s1` whose record holds
            /// `pending` with `kind`, up to the `keys` it types.
            async fn answer_review(
                tag: &str,
                pending: &PendingInput,
                kind: ChatAnswerKind,
                keys: &[u8],
            ) -> Answering {
                let (fx, term) = Fixture::with_terminal(tag, None, V42);
                fx.hub.sessions.update("s1", |record| {
                    record.hook_driven = true;
                    record.status = SessionStatus::AwaitingInput;
                    record.pending_input = Some(pending.clone());
                });
                let (prompt_id, loader) = loaded(&fx).await;
                let (s_tx, s_rx) = mpsc::unbounded_channel();
                answer(&fx, &s_tx, &prompt_id, kind).await;
                let mut a = Answering {
                    fx,
                    term,
                    prompt_id,
                    loader,
                    s_tx,
                    s_rx,
                };
                a.typed(keys, "the answer's key").await;
                a.waits("the answer's key");
                a
            }

            /// Go back from the review of a card of three questions, show
            /// `then`, and check the record still waits on the card.
            async fn back_from_the_review_keeps_it(tag: &str, then: &str) {
                let pending = questions_prompt(&["Next fn", "Tests", "Style"]);
                let mut a = answer_review(tag, &pending, ChatAnswerKind::Back, LEFT).await;
                a.term.show(then).await;
                a.answered().await;
                assert!(a.term.typed_now().is_empty(), "the left arrow alone");
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::AwaitingInput, Some(pending)),
                    "going back answers nothing"
                );
            }

            #[tokio::test]
            async fn back_from_the_review_to_its_last_question_keeps_it_pending() {
                back_from_the_review_keeps_it("review-back-question", V38).await;
            }

            #[tokio::test]
            async fn back_from_the_review_with_no_dialog_shown_keeps_it_pending() {
                back_from_the_review_keeps_it("review-back-gone", C32).await;
            }

            #[tokio::test]
            async fn submitting_the_review_clears_it() {
                let pending = questions_prompt(&["Next fn", "Tests", "Style"]);
                let mut a = answer_review("review-submit", &pending, option(1), b"1").await;
                a.term.show(C32).await;
                a.answered().await;
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::Idle, None),
                    "the submitted review is the card answered"
                );
            }

            #[tokio::test]
            async fn a_question_answer_with_the_dialog_gone_clears_it() {
                let mut a =
                    answer_question_pending("answer-question-gone", &question_prompt("colour"))
                        .await;
                a.term.show(C32).await;
                a.answered().await;
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::Idle, None),
                    "no prompt and no dialog is the question answered"
                );
            }

            /// A question prompt the record waits on, with one question per
            /// header, as the hook of a card of several questions names them.
            fn questions_prompt(headers: &[&str]) -> PendingInput {
                PendingInput::Question {
                    questions: headers
                        .iter()
                        .map(|header| protocol::PendingQuestion {
                            question: format!("Which {header}?"),
                            header: (*header).to_owned(),
                            options: vec!["Red".to_owned(), "Blue".to_owned()],
                            option_descriptions: Vec::new(),
                            multi_select: false,
                            preview: false,
                        })
                        .collect(),
                }
            }

            #[tokio::test]
            async fn a_question_answer_on_a_card_of_several_questions_keeps_it_pending() {
                // The hook named three questions, so answering one step is
                // never the card's end: its next question or its review
                // follows. A reading after the key that shows no dialog is not
                // the card answered.
                let pending = questions_prompt(&["Next fn", "Tests", "Style"]);
                let mut a = answer_question_pending("answer-card-goes-on", &pending).await;
                a.term.show(C32).await;
                a.answered().await;
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::AwaitingInput, Some(pending)),
                    "a card of three questions waits on until its review is answered \
                     or its own tool's PostToolUse ends it"
                );
            }

            #[tokio::test]
            async fn a_heads_up_answer_leaves_mains_pending_prompt() {
                let pending = bash_prompt("python -c");
                let (fx, term) = Fixture::with_terminal("answer-heads-up-pending", None, V152);
                fx.hub.sessions.update("s1", |record| {
                    record.hook_driven = true;
                    record.status = SessionStatus::AwaitingInput;
                    record.pending_input = Some(pending.clone());
                });
                let (prompt_id, loader) = loaded(&fx).await;
                let (s_tx, s_rx) = mpsc::unbounded_channel();
                answer(&fx, &s_tx, &prompt_id, option(2)).await;
                let mut a = Answering {
                    fx,
                    term,
                    prompt_id,
                    loader,
                    s_tx,
                    s_rx,
                };
                a.typed(b"2", "the bare digit").await;
                a.term.show(C32).await;
                a.answered().await;
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::AwaitingInput, Some(pending)),
                    "a Heads up is not the prompt main waits on"
                );
            }

            #[tokio::test]
            async fn a_hook_arriving_mid_answer_is_cleared() {
                let (fx, term) = Fixture::with_terminal("answer-late-hook", None, PERMISSION);
                fx.hub
                    .sessions
                    .update("s1", |record| record.hook_driven = true);
                let (prompt_id, loader) = loaded(&fx).await;
                let (s_tx, s_rx) = mpsc::unbounded_channel();
                answer(&fx, &s_tx, &prompt_id, option(1)).await;
                let mut a = Answering {
                    fx,
                    term,
                    prompt_id,
                    loader,
                    s_tx,
                    s_rx,
                };
                a.typed(b"1", "the digit").await;
                a.waits("the digit");
                a.fx.hub.sessions.update("s1", |record| {
                    record.status = SessionStatus::AwaitingInput;
                    record.pending_input = Some(bash_prompt("python -c"));
                });
                a.term.show(C32).await;
                a.answered().await;
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::Idle, None),
                    "the hook was for the dialog the answer took"
                );
            }

            #[tokio::test]
            async fn an_unreadable_screen_after_the_last_key_is_refused() {
                let mut a = answer_on("answer-unreadable", V152, option(2)).await;
                a.typed(b"2", "the bare digit").await;
                a.term.show("  Thinking it over\n  still going").await;
                assert_eq!(a.refusal().await, refused(CHAT_REFUSED, NOT_TAKEN));
            }

            #[tokio::test]
            async fn a_denial_with_a_message_is_refused_in_an_agents_view() {
                let mut a = answer_on("answer-agent-deny", V192, deny_with("x")).await;
                assert_eq!(
                    a.refusal().await,
                    refused(
                        CHAT_REFUSED,
                        "a denial with a message works only in the main conversation"
                    )
                );
                assert!(a.term.typed_now().is_empty(), "nothing is typed");
            }

            #[tokio::test]
            async fn a_stale_prompt_id_is_refused() {
                let gone = refused(CHAT_REFUSED, "the prompt is no longer up");
                let (fx, mut term) = Fixture::with_terminal("answer-stale-id", None, PERMISSION);
                let (prompt_id, _loader) = loaded(&fx).await;
                let (s_tx, mut s_rx) = mpsc::unbounded_channel();
                answer(&fx, &s_tx, &format!("{prompt_id}-old"), option(1)).await;
                assert_eq!(
                    answer_refusal(next_message(&mut s_rx).await),
                    gone,
                    "another prompt's id"
                );
                term.draw(V51);
                answer(&fx, &s_tx, &prompt_id, option(1)).await;
                assert_eq!(
                    answer_refusal(next_message(&mut s_rx).await),
                    gone,
                    "the grid shows another dialog than the mirror's"
                );
                assert!(term.typed_now().is_empty(), "nothing is typed");

                let (fx, mut term) = Fixture::with_terminal("answer-unloaded", None, PERMISSION);
                answer(&fx, &s_tx, &prompt_id, option(1)).await;
                assert_eq!(
                    answer_refusal(next_message(&mut s_rx).await),
                    gone,
                    "a chat nobody loads has no prompt ids"
                );
                assert!(term.typed_now().is_empty(), "nothing is typed");
            }

            #[tokio::test]
            async fn a_screen_that_does_not_move_stops_the_recipe() {
                let kind = ChatAnswerKind::AllowWithText {
                    text: "x".to_owned(),
                };
                let mut a = answer_on("answer-still", V22, kind).await;
                a.typed(TAB, "the first group").await;
                assert_eq!(
                    a.refusal().await,
                    refused(CHAT_REFUSED, "the terminal did not take the answer")
                );
                assert!(a.term.typed_now().is_empty(), "no second group");
            }

            const PICKER: &str =
                include_str!("../screen/fixtures/claude--v2.1.329-model-picker.txt");
            const PICKER_EFFORT_RIGHT: &str =
                include_str!("../screen/fixtures/claude--v2.1.329-model-picker-effort-right.txt");
            const RIGHT: &[u8] = b"\x1b[C";

            fn adjust(raise: bool) -> ChatAnswerKind {
                ChatAnswerKind::Adjust { raise }
            }

            #[tokio::test]
            async fn an_effort_step_past_the_end_is_answered() {
                let mut a = answer_on("answer-adjust-end", PICKER, adjust(true)).await;
                a.typed(RIGHT, "the right arrow").await;
                a.answered().await;
                assert!(a.term.typed_now().is_empty(), "one arrow, no Enter");
            }

            #[tokio::test]
            async fn two_effort_steps_back_to_back_are_both_answered() {
                let mut a = answer_on("answer-adjust-twice", PICKER, adjust(true)).await;
                a.typed(RIGHT, "the first arrow").await;
                answer(&a.fx, &a.s_tx, &a.prompt_id, adjust(true)).await;
                a.term.show(PICKER_EFFORT_RIGHT).await;
                a.typed(RIGHT, "the second arrow, once the lane is free")
                    .await;
                a.answered().await;
                assert!(a.term.typed_now().is_empty(), "two arrows, no Enter");
            }

            #[test]
            fn no_recipe_sends_esc() {
                let agent = agent_registry::default_agent();
                let captures = [
                    PERMISSION, V21, V23, QUESTION, V32, V33, V42, V51, V52, V01, V152, V174, V192,
                ];
                let text = || "x".to_owned();
                let mut kinds = vec![
                    ChatAnswerKind::Submit,
                    ChatAnswerKind::Back,
                    ChatAnswerKind::Skip,
                    ChatAnswerKind::TypeSomething { text: text() },
                    ChatAnswerKind::AllowWithText { text: text() },
                    ChatAnswerKind::DenyWithText { text: text() },
                ];
                for number in 0..=6 {
                    kinds.push(option(number));
                    kinds.push(ChatAnswerKind::Toggle { number });
                }
                let mut built = 0;
                for capture in captures {
                    let prompt = read(&agent, &screen_from(capture))
                        .and_then(|screen| screen.prompt)
                        .expect("the capture shows a prompt");
                    for kind in &kinds {
                        let Ok(recipe) = recipe_for(&agent, &prompt, kind) else {
                            continue;
                        };
                        built += 1;
                        for step in &recipe.steps {
                            let bytes: Vec<u8> = step
                                .keys
                                .iter()
                                .flat_map(agent_api::Key::to_bytes)
                                .collect();
                            for key in &step.keys {
                                assert_ne!(key.to_bytes(), b"\x1b", "{kind:?}: a lone Esc");
                            }
                            assert!(
                                !bytes.windows(2).any(|pair| pair == b"\x1b\x1b"),
                                "{kind:?}: Esc Esc in {bytes:?}"
                            );
                            assert!(!bytes.contains(&0x03), "{kind:?}: ctrl+c in {bytes:?}");
                        }
                    }
                }
                assert!(built > 20, "the table builds recipes: {built}");
            }

            #[tokio::test]
            async fn a_heads_up_in_an_agents_view_returns_first() {
                let mut a = answer_on("answer-agent-view", V174, option(2)).await;
                a.typed(DOWN, "Down to the panel").await;
                a.term.show(&v174_panel_on_main()).await;
                a.typed(ENTER, "Enter on main").await;
                a.term.show(V175).await;
                a.typed(UP, "Up to the box").await;
                a.term.show(V176).await;
                a.typed(b"2", "the digit, once main is in view").await;
                a.waits("the digit");
                a.term.show(C32).await;
                a.answered().await;
            }

            #[tokio::test]
            async fn a_dialog_in_an_agents_view_is_answered_in_place() {
                let mut a = answer_on("answer-agent-dialog", V192, option(1)).await;
                a.typed(b"1", "the digit, with no return first").await;
                a.waits("the digit");
                a.term.show(C32).await;
                a.answered().await;
            }

            #[tokio::test]
            async fn a_held_lane_refuses_busy() {
                let (fx, mut term) = Fixture::with_terminal("answer-busy", None, PERMISSION);
                let (prompt_id, _loader) = loaded(&fx).await;
                let _held = term
                    .pty
                    .typing()
                    .try_take(Holder::ChatSend)
                    .expect("a free lane");
                let (s_tx, mut s_rx) = mpsc::unbounded_channel();
                answer(&fx, &s_tx, &prompt_id, option(1)).await;
                assert_eq!(
                    answer_refusal(next_message(&mut s_rx).await),
                    refused(BUSY, "another message is being typed")
                );
                assert!(term.typed_now().is_empty(), "nothing is typed");
            }

            #[tokio::test]
            async fn an_owner_key_mid_answer_stops_it() {
                let kind = ChatAnswerKind::AllowWithText {
                    text: "x".to_owned(),
                };
                let mut a = answer_on("answer-owner-key", V22, kind).await;
                a.typed(TAB, "the first group").await;
                a.term.pty.typing().owner_typed();
                a.term.show(V23).await;
                assert_eq!(
                    a.refusal().await,
                    refused(CHAT_REFUSED, "someone typed in the terminal")
                );
                assert!(a.term.typed_now().is_empty(), "no second group");
            }

            const REWIND_CONFIRM: &str =
                include_str!("../screen/fixtures/claude--v2330-rewind-confirm-code.txt");
            const REWIND_CONFIRM_DOWN: &str =
                include_str!("../screen/fixtures/claude--v2330-rewind-confirm-code-down.txt");

            #[tokio::test]
            async fn a_restore_whose_screen_repaints_late_is_still_noted() {
                let mut a = answer_on("answer-restore-late", REWIND_CONFIRM, option(2)).await;
                a.typed(DOWN, "the cursor moves to Restore conversation")
                    .await;
                a.term.show(REWIND_CONFIRM_DOWN).await;
                a.typed(ENTER, "Enter picks it").await;
                // The screen repaints only after the answer stopped waiting.
                assert_eq!(
                    a.refusal().await,
                    refused(CHAT_REFUSED, "the terminal did not take the answer")
                );
                let (message, age) =
                    a.fx.hub
                        .chat_mirror
                        .pending_restore("s1")
                        .expect("the restore is noted once its Enter is sent");
                assert_eq!(message, "WRITEFILE please create cats.md");
                assert!(age.is_some(), "the choice screen's age row is kept");
            }

            #[tokio::test]
            async fn a_refused_restore_is_not_noted() {
                let mut a = answer_on("answer-restore-owner", REWIND_CONFIRM, option(2)).await;
                a.typed(DOWN, "the cursor moves to Restore conversation")
                    .await;
                a.term.pty.typing().owner_typed();
                a.term.show(REWIND_CONFIRM_DOWN).await;
                assert_eq!(
                    a.refusal().await,
                    refused(CHAT_REFUSED, "someone typed in the terminal")
                );
                assert!(a.term.typed_now().is_empty(), "no Enter");
                assert_eq!(
                    a.fx.hub.chat_mirror.pending_restore("s1"),
                    None,
                    "a restore whose Enter was never sent is not noted"
                );
            }

            /// A question prompt the record waits on, with one question.
            fn question_prompt(header: &str) -> PendingInput {
                PendingInput::Question {
                    questions: vec![protocol::PendingQuestion {
                        question: format!("Which {header}?"),
                        header: header.to_owned(),
                        options: vec!["Red".to_owned(), "Blue".to_owned()],
                        option_descriptions: Vec::new(),
                        multi_select: false,
                        preview: false,
                    }],
                }
            }

            fn bash_prompt(summary: &str) -> PendingInput {
                PendingInput::Permission {
                    tool_name: "Bash".to_owned(),
                    summary: summary.to_owned(),
                }
            }

            /// The status and pending input of `s1`'s record.
            fn waiting(fx: &Fixture) -> (SessionStatus, Option<PendingInput>) {
                let record = fx.hub.sessions.get("s1").expect("s1 is registered");
                let record = lock(&record);
                (record.status, record.pending_input.clone())
            }

            /// Answer the permission dialog of a hook-driven `s1` whose
            /// record holds `pending`, up to its digit.
            async fn answer_pending(tag: &str, pending: &PendingInput) -> Answering {
                let (fx, term) = Fixture::with_terminal(tag, None, PERMISSION);
                fx.hub.sessions.update("s1", |record| {
                    record.hook_driven = true;
                    record.status = SessionStatus::AwaitingInput;
                    record.pending_input = Some(pending.clone());
                });
                let (prompt_id, loader) = loaded(&fx).await;
                let (s_tx, s_rx) = mpsc::unbounded_channel();
                answer(&fx, &s_tx, &prompt_id, option(1)).await;
                let mut a = Answering {
                    fx,
                    term,
                    prompt_id,
                    loader,
                    s_tx,
                    s_rx,
                };
                a.typed(b"1", "the digit").await;
                a.waits("the digit");
                a
            }

            /// Answer a question step of a hook-driven `s1` whose record
            /// holds `pending`, up to its digit.
            async fn answer_question_pending(tag: &str, pending: &PendingInput) -> Answering {
                let (fx, term) = Fixture::with_terminal(tag, None, QUESTION);
                fx.hub.sessions.update("s1", |record| {
                    record.hook_driven = true;
                    record.status = SessionStatus::AwaitingInput;
                    record.pending_input = Some(pending.clone());
                });
                let (prompt_id, loader) = loaded(&fx).await;
                let (s_tx, s_rx) = mpsc::unbounded_channel();
                answer(&fx, &s_tx, &prompt_id, option(1)).await;
                let mut a = Answering {
                    fx,
                    term,
                    prompt_id,
                    loader,
                    s_tx,
                    s_rx,
                };
                a.typed(b"1", "the digit").await;
                a.waits("the digit");
                a
            }

            #[tokio::test]
            async fn the_answer_clears_the_pending_prompt() {
                let pending = bash_prompt("python -c");
                let mut a = answer_pending("answer-clears", &pending).await;
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::AwaitingInput, Some(pending)),
                    "nothing is cleared while the dialog is up"
                );
                a.term.show(C32).await;
                a.answered().await;
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::Idle, None),
                    "the dialog's going clears the prompt"
                );
                assert_eq!(
                    a.term.pty.typing().owner_epoch(),
                    0,
                    "an answer is no owner key"
                );
            }

            #[tokio::test]
            async fn a_different_pending_prompt_is_left() {
                let mut a = answer_pending("answer-leaves", &bash_prompt("python -c")).await;
                let next = bash_prompt("rm notes.txt");
                a.fx.hub.sessions.update("s1", |record| {
                    record.pending_input = Some(next.clone());
                });
                a.term.show(C32).await;
                a.answered().await;
                assert_eq!(
                    waiting(&a.fx),
                    (SessionStatus::AwaitingInput, Some(next)),
                    "a prompt raised under the answer is not the one it answered"
                );
            }

            #[tokio::test]
            async fn chat_answer_is_handled() {
                let fx = Fixture::new("answer-no-terminal", None);
                let (a_tx, mut a_rx) = mpsc::unbounded_channel();
                answer(&fx, &a_tx, "p1", ChatAnswerKind::Submit).await;
                assert_eq!(
                    answer_refusal(next_message(&mut a_rx).await),
                    refused(NO_SCREEN, "the session has no terminal")
                );
                let (fx, _term) = Fixture::with_terminal("answer-bad-text", None, QUESTION);
                let (prompt_id, _loader) = loaded(&fx).await;
                let cases = [
                    ("a\x1b[Bb", "the message holds a control character"),
                    ("a\nb", "the answer holds a control character"),
                ];
                for (text, why) in cases {
                    let kind = ChatAnswerKind::TypeSomething {
                        text: text.to_owned(),
                    };
                    answer(&fx, &a_tx, &prompt_id, kind).await;
                    assert_eq!(
                        answer_refusal(next_message(&mut a_rx).await),
                        refused(INVALID_REQUEST, why),
                        "{text:?}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect and fail on an unexpected message"
)]
mod search_files_tests {
    use super::super::test_support::{
        self, CLAUDE_HOME_LOCK, ScratchClaudeHome, ScratchDir, dispatch_on, idle_record,
        next_message, test_hub,
    };
    use super::{
        LS_FILES, MAX_FILE_MATCHES, SEARCH_LIMITS, SearchAsk, form_matches, listed_files,
        match_cap, parse_listing, rank_matches, search_folder,
    };
    use crate::file_tail::hooks::make_dir_link;
    #[cfg(windows)]
    use crate::file_tail::hooks::make_junction;
    use crate::folder_pack;
    use protocol::{
        CatalogEntryKind, CatalogEntrySource, ClientMessage, DaemonMessage, SessionMode,
    };
    use std::path::Path;
    use tokio::runtime::Handle;
    use tokio::sync::mpsc;

    /// `list` as owned strings.
    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|path| (*path).to_owned()).collect()
    }

    /// Run `step` as the daemon runs a search: on a blocking thread, driving
    /// git from there.
    async fn off_worker<T: Send + 'static>(step: impl FnOnce(Handle) -> T + Send + 'static) -> T {
        tokio::task::spawn_blocking(move || step(Handle::current()))
            .await
            .expect("the search thread joins")
    }

    /// Write `contents` to `path`, making its folders.
    fn write(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, contents).expect("write file");
    }

    /// Run `git -C repo args`, failing the test when git refuses.
    fn git(repo: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn search_files_ranks_name_prefix_then_segment_prefix_then_substring() {
        let found = paths(&[
            "README.md",
            "notes/calibration.md",
            "crates/lib/mod.rs",
            "src/lib.rs",
            "SRC/LIB.md",
            "src/helpers.rs",
        ]);
        let (matches, truncated) = rank_matches(&found, "lib", MAX_FILE_MATCHES);
        assert!(!truncated);
        assert_eq!(
            matches,
            [
                "SRC/LIB.md",
                "src/lib.rs",
                "crates/lib/mod.rs",
                "notes/calibration.md"
            ]
        );
    }

    #[test]
    fn search_files_breaks_ties_by_length_then_name() {
        let found = paths(&["dir/a.txt", "a.txt", "z/a.txt", "ab.txt", "aa.txt"]);
        let (matches, truncated) = rank_matches(&found, "a", MAX_FILE_MATCHES);
        assert!(!truncated);
        assert_eq!(
            matches,
            ["a.txt", "aa.txt", "ab.txt", "z/a.txt", "dir/a.txt"]
        );
    }

    #[test]
    fn search_files_caps_at_fifty_and_says_truncated() {
        let found: Vec<String> = (0..60).map(|index| format!("f{index:02}.txt")).collect();
        let first_fifty: Vec<String> = (0..50).map(|index| format!("f{index:02}.txt")).collect();
        for limit in [None, Some(0), Some(500)] {
            let (matches, truncated) = rank_matches(&found, "f", match_cap(limit));
            assert_eq!(matches, first_fifty, "limit {limit:?}");
            assert!(truncated, "limit {limit:?}");
        }
        let (five, truncated) = rank_matches(&found, "f", match_cap(Some(5)));
        assert_eq!(five, first_fifty[..5]);
        assert!(truncated);
        let (matches, truncated) = rank_matches(&first_fifty, "f", match_cap(None));
        assert_eq!(matches, first_fifty);
        assert!(!truncated, "fifty of fifty is not truncated");
    }

    #[test]
    fn search_files_with_an_empty_query_lists_the_first_paths() {
        let found = paths(&["b.txt", "aaaa.txt", "a.txt", "B/zz.txt"]);
        let (matches, truncated) = rank_matches(&found, "", MAX_FILE_MATCHES);
        assert!(!truncated);
        assert_eq!(matches, ["a.txt", "aaaa.txt", "b.txt", "B/zz.txt"]);
        let (two, truncated) = rank_matches(&found, "", 2);
        assert_eq!(two, ["a.txt", "aaaa.txt"]);
        assert!(truncated);
    }

    #[tokio::test]
    async fn search_files_lists_tracked_and_untracked_but_not_ignored() {
        let scratch = ScratchDir::new("files-git");
        let repo = scratch.path().join("repo");
        std::fs::create_dir_all(&repo).expect("create the repo folder");
        test_support::git_init(&repo);
        write(&repo.join(".gitignore"), "ignored.txt\n");
        write(&repo.join("tracked.txt"), "tracked");
        write(&repo.join("untracked.txt"), "untracked");
        write(&repo.join("ignored.txt"), "ignored");
        git(&repo, &["add", ".gitignore", "tracked.txt"]);
        let (mut files, stopped) = off_worker(move |git| listed_files(&repo, SEARCH_LIMITS, &git))
            .await
            .expect("the listing reads");
        assert!(!stopped);
        files.sort_unstable();
        assert_eq!(files, [".gitignore", "tracked.txt", "untracked.txt"]);
    }

    #[tokio::test]
    async fn search_files_walks_a_folder_that_is_not_a_git_tree() {
        let scratch = ScratchDir::new("files-walk");
        let folder = scratch.path().join("plain");
        write(&folder.join("keep.txt"), "keep");
        write(&folder.join("node_modules").join("pkg").join("a.js"), "a");
        write(&folder.join("target").join("debug").join("b.bin"), "b");
        let (files, stopped) = off_worker(move |git| listed_files(&folder, SEARCH_LIMITS, &git))
            .await
            .expect("the walk passes");
        assert!(!stopped);
        assert_eq!(files, ["keep.txt"]);
    }

    #[tokio::test]
    async fn a_path_outside_the_session_folder_is_never_listed() {
        let scratch = ScratchDir::new("files-outside");
        let folder = scratch.path().join("folder");
        let outside = scratch.path().join("outside");
        write(&folder.join("inside.txt"), "inside");
        write(&outside.join("secret.txt"), "secret");
        if !make_dir_link(&folder.join("linked"), &outside) {
            return;
        }
        let (files, stopped) = off_worker(move |git| listed_files(&folder, SEARCH_LIMITS, &git))
            .await
            .expect("the walk passes");
        assert!(!stopped);
        assert_eq!(files, ["inside.txt"]);
    }

    #[test]
    fn search_files_forms_each_reference_through_the_agent() {
        let agent = agent_registry::default_agent();
        let matches = form_matches(paths(&["src/lib.rs"]), &agent);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].path, "src/lib.rs");
        let plugin = agent_registry::plugin(&agent).expect("the default agent is registered");
        assert_eq!(matches[0].reference, plugin.file_reference("src/lib.rs"));
        assert_eq!(matches[0].reference, "@src/lib.rs");
    }

    #[tokio::test]
    async fn search_files_for_an_unknown_session_answers_nothing() {
        let (hub, _scratch) = test_hub("files-unknown");
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let request = ClientMessage::SearchFiles {
            session_id: "nope".to_owned(),
            query: "lib".to_owned(),
            limit: None,
            request_id: Some("req-1".to_owned()),
        };
        dispatch_on(&hub, request, 1, &out_tx).await;
        match next_message(&mut out_rx).await {
            DaemonMessage::FileMatches {
                session_id,
                matches,
                truncated,
                request_id,
            } => {
                assert_eq!(session_id, "nope");
                assert_eq!(matches.len(), 0);
                assert!(!truncated);
                assert_eq!(request_id.as_deref(), Some("req-1"));
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    }

    #[tokio::test]
    async fn search_files_answers_the_request_id() {
        let (hub, scratch) = test_hub("files-answer");
        let folder = scratch.path().join("proj");
        write(&folder.join("lib.rs"), "lib");
        let mut record = idle_record("s1");
        record.current_cwd = Some(folder.display().to_string());
        hub.sessions.insert(record);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let request = ClientMessage::SearchFiles {
            session_id: "s1".to_owned(),
            query: "LIB".to_owned(),
            limit: Some(1),
            request_id: Some("req-42".to_owned()),
        };
        dispatch_on(&hub, request, 1, &out_tx).await;
        match next_message(&mut out_rx).await {
            DaemonMessage::FileMatches {
                session_id,
                matches,
                truncated,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(request_id.as_deref(), Some("req-42"));
                assert_eq!(matches.len(), 1);
                assert_eq!(matches[0].path, "lib.rs");
                assert_eq!(matches[0].reference, "@lib.rs");
                assert!(!truncated);
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    }

    #[tokio::test]
    async fn list_catalog_answers_the_sessions_commands_and_skills() {
        let _home_lock = CLAUDE_HOME_LOCK.lock().await;
        let _home = ScratchClaudeHome::new("catalog-answer");
        let (hub, scratch) = test_hub("catalog-answer");
        let folder = scratch.path().join("proj");
        write(
            &folder.join(".claude/commands/deploy.md"),
            "Ship the build.\n",
        );
        let mut record = idle_record("s1");
        record.current_cwd = Some(folder.display().to_string());
        hub.sessions.insert(record);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let request = ClientMessage::ListCatalog {
            session_id: "s1".to_owned(),
            request_id: None,
        };
        dispatch_on(&hub, request, 1, &out_tx).await;
        match next_message(&mut out_rx).await {
            DaemonMessage::Catalog {
                session_id,
                entries,
                ..
            } => {
                assert_eq!(session_id, "s1");
                let deploy = entries
                    .iter()
                    .find(|entry| entry.name == "deploy")
                    .expect("the catalog lists the project's deploy command");
                assert_eq!(deploy.kind, CatalogEntryKind::Command);
                assert_eq!(deploy.source, CatalogEntrySource::Project);
                assert_eq!(deploy.description.as_deref(), Some("Ship the build."));
                let compact = entries
                    .iter()
                    .find(|entry| entry.name == "compact")
                    .expect("the catalog lists the built-in compact");
                assert_eq!(compact.source, CatalogEntrySource::BuiltIn);
                assert!(!compact.opens_terminal);
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    }

    #[tokio::test]
    async fn list_catalog_for_an_unknown_session_answers_empty() {
        let (hub, _scratch) = test_hub("catalog-unknown");
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let request = ClientMessage::ListCatalog {
            session_id: "nope".to_owned(),
            request_id: Some("req-1".to_owned()),
        };
        dispatch_on(&hub, request, 1, &out_tx).await;
        match next_message(&mut out_rx).await {
            DaemonMessage::Catalog {
                session_id,
                entries,
                request_id,
            } => {
                assert_eq!(session_id, "nope");
                assert_eq!(entries.len(), 0);
                assert_eq!(request_id.as_deref(), Some("req-1"));
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    }

    #[tokio::test]
    async fn list_catalog_for_a_plain_shell_answers_empty() {
        let (hub, scratch) = test_hub("catalog-shell");
        let folder = scratch.path().join("proj");
        write(
            &folder.join(".claude/commands/deploy.md"),
            "Ship the build.\n",
        );
        let mut record = idle_record("sh1");
        record.mode = SessionMode::PlainShell;
        record.current_cwd = Some(folder.display().to_string());
        hub.sessions.insert(record);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let request = ClientMessage::ListCatalog {
            session_id: "sh1".to_owned(),
            request_id: Some("req-sh".to_owned()),
        };
        dispatch_on(&hub, request, 1, &out_tx).await;
        match next_message(&mut out_rx).await {
            DaemonMessage::Catalog {
                session_id,
                entries,
                request_id,
            } => {
                assert_eq!(session_id, "sh1");
                assert_eq!(entries.len(), 0);
                assert_eq!(request_id.as_deref(), Some("req-sh"));
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    }

    #[tokio::test]
    async fn list_catalog_answers_the_request_id() {
        let _home_lock = CLAUDE_HOME_LOCK.lock().await;
        let _home = ScratchClaudeHome::new("catalog-request");
        let (hub, scratch) = test_hub("catalog-request");
        let folder = scratch.path().join("proj");
        std::fs::create_dir_all(&folder).expect("create the session folder");
        let mut record = idle_record("s1");
        record.current_cwd = Some(folder.display().to_string());
        hub.sessions.insert(record);
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let request = ClientMessage::ListCatalog {
            session_id: "s1".to_owned(),
            request_id: Some("req-42".to_owned()),
        };
        dispatch_on(&hub, request, 1, &out_tx).await;
        match next_message(&mut out_rx).await {
            DaemonMessage::Catalog {
                session_id,
                entries,
                request_id,
            } => {
                assert_eq!(session_id, "s1");
                assert_eq!(request_id.as_deref(), Some("req-42"));
                assert!(entries.iter().any(|entry| entry.name == "compact"));
            }
            other => panic!("unexpected reply: {other:?}"),
        }
    }

    /// Link `link` to the folder `target` as the OS's own directory link: on
    /// Windows a junction, whose contents git lists as if they were the
    /// repository's, and a symlink elsewhere. Whether one was made.
    fn make_search_link(link: &Path, target: &Path) -> bool {
        #[cfg(windows)]
        {
            make_junction(link, target)
        }
        #[cfg(not(windows))]
        {
            make_dir_link(link, target)
        }
    }

    /// A repository holding `inside.txt`, and beside it a folder outside the
    /// repository holding `secret.txt`, linked into it as `linked`: whether
    /// the link could be made at all (Windows without junctions).
    fn repo_with_an_outside_link(tag: &str) -> Option<(ScratchDir, std::path::PathBuf)> {
        let scratch = ScratchDir::new(tag);
        let repo = scratch.path().join("repo");
        let outside = scratch.path().join("outside");
        std::fs::create_dir_all(&repo).expect("create the repo folder");
        std::fs::create_dir_all(&outside).expect("create the outside folder");
        test_support::git_init(&repo);
        write(&repo.join("inside.txt"), "inside");
        write(&outside.join("secret.txt"), "secret");
        make_search_link(&repo.join("linked"), &outside).then_some((scratch, repo))
    }

    #[tokio::test]
    async fn search_files_drops_a_git_listed_path_under_a_folder_link() {
        let Some((scratch, repo)) = repo_with_an_outside_link("files-linked") else {
            return;
        };
        let _scratch = scratch;
        let (files, stopped) = off_worker(move |git| listed_files(&repo, SEARCH_LIMITS, &git))
            .await
            .expect("the listing reads");
        assert!(!stopped);
        assert_eq!(files, ["inside.txt"]);
    }

    #[test]
    fn search_files_lists_a_conflicted_path_once() {
        let listed = "conflict.txt\0conflict.txt\0conflict.txt\0other.txt\0";
        assert_eq!(parse_listing(listed), ["conflict.txt", "other.txt"]);
        assert!(LS_FILES.contains(&"--deduplicate"), "{LS_FILES:?}");
    }

    #[tokio::test]
    async fn search_files_searches_what_a_stopped_walk_listed() {
        let scratch = ScratchDir::new("files-stopped");
        let folder = scratch.path().join("plain");
        for name in ["one.txt", "two.txt", "three.txt"] {
            write(&folder.join(name), "x");
        }
        let agent = agent_registry::default_agent();
        let limits = folder_pack::Limits {
            files: 2,
            bytes: u64::MAX,
            visits: 200_000,
        };
        let answer = off_worker(move |git| {
            let ask = SearchAsk {
                query: "",
                cap: MAX_FILE_MATCHES,
                limits,
            };
            search_folder(&folder, &ask, &agent, &git)
        })
        .await
        .expect("the search runs");
        assert_eq!(answer.matches.len(), 2, "the files listed before the stop");
        assert!(answer.truncated, "a stopped walk answers truncated");
        let names = ["one.txt", "two.txt", "three.txt"];
        for found in &answer.matches {
            assert!(names.contains(&found.path.as_str()), "{}", found.path);
        }
    }
}
