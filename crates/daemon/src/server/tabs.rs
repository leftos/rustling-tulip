//! Tabs and pane layouts: the tab and layout messages, diff, viewer and follow tabs, and keeping layouts in step with sessions.
use super::connection::ConnCtx;
use super::git::repo_path_or_err;
use super::{Hub, StateEvent, TabEvent};
use crate::gate_state::NoGateLog;
use crate::registry::{reorder_containers, set_session_order};
use chrono::Utc;
use protocol::{
    ClientMessage, DaemonMessage, FollowSource, HostArrangement, HostLayout, HostRebind,
    InitLayoutKind, TabContent, TabEntry,
};
use tokio::sync::mpsc;
use tracing::{info, warn};

/// Handle the tab and layout messages `dispatch` routes here.
#[expect(
    clippy::too_many_lines,
    reason = "one arm per routed message, moved verbatim from dispatch"
)]
pub(super) fn handle(hub: &Hub, msg: ClientMessage, ctx: &ConnCtx<'_>) -> anyhow::Result<()> {
    let ConnCtx {
        out_tx,
        client_id,
        client_name,
        ..
    } = *ctx;
    match msg {
        ClientMessage::OpenDiffTab {
            id,
            repo_id,
            path,
            against,
            worktree_path,
            host,
        } => {
            let key = DiffTabKey {
                repo_id: &repo_id,
                path: &path,
                against: against.as_deref(),
                worktree_path: worktree_path.as_deref(),
                host: host.as_deref(),
            };
            let outcome = open_diff_tab(hub, client_id, &key);
            match outcome {
                Ok(outcome) => {
                    if let Some(new_tab) = outcome.created {
                        hub.emit_tab(client_id, TabEvent::Updated(new_tab));
                    }
                    let _ = out_tx.send(DaemonMessage::DiffTabOpened {
                        id,
                        tab_id: outcome.tab_id,
                    });
                }
                Err(err) => {
                    let _ = out_tx.send(DaemonMessage::Error {
                        message: format!("open diff tab failed: {err:#}"),
                        request_id: Some(id),
                        code: Some(protocol::error_codes::OPEN_FAILED.to_owned()),
                    });
                }
            }
        }
        ClientMessage::OpenViewerTab { id, path } => {
            let outcome = open_viewer_tab(hub, client_id, &path);
            match outcome {
                Ok(outcome) => {
                    if let Some(new_tab) = outcome.created {
                        hub.emit_tab(client_id, TabEvent::Updated(new_tab));
                    }
                    let _ = out_tx.send(DaemonMessage::ViewerTabOpened {
                        id,
                        tab_id: outcome.tab_id,
                    });
                }
                Err(err) => {
                    let _ = out_tx.send(DaemonMessage::Error {
                        message: format!("open viewer tab failed: {err:#}"),
                        request_id: Some(id),
                        code: Some(protocol::error_codes::OPEN_FAILED.to_owned()),
                    });
                }
            }
        }
        ClientMessage::OpenFollowTab {
            id,
            source,
            host,
            name,
        } => match open_follow_tab(hub, client_id, source, host, name.as_deref()) {
            Ok(outcome) => {
                if let Some(new_tab) = outcome.created {
                    hub.emit_tab(client_id, TabEvent::Updated(new_tab));
                }
                let _ = out_tx.send(DaemonMessage::FollowTabOpened {
                    id,
                    tab_id: outcome.tab_id,
                });
            }
            Err(err) => {
                let code = err
                    .downcast_ref::<FollowRefusal>()
                    .map_or(protocol::error_codes::OPEN_FAILED, |refusal| refusal.code);
                let _ = out_tx.send(DaemonMessage::Error {
                    message: format!("open follow tab failed: {err:#}"),
                    request_id: Some(id),
                    code: Some(code.to_owned()),
                });
            }
        },
        ClientMessage::OpenDashboardTab { id } => match open_dashboard_tab(hub, client_id) {
            Ok(outcome) => {
                if let Some(new_tab) = outcome.created {
                    hub.emit_tab(client_id, TabEvent::Updated(new_tab));
                }
                let _ = out_tx.send(DaemonMessage::DashboardTabOpened {
                    id,
                    tab_id: outcome.tab_id,
                });
            }
            Err(err) => {
                let _ = out_tx.send(DaemonMessage::Error {
                    message: format!("open dashboard tab failed: {err:#}"),
                    request_id: Some(id),
                    code: Some(protocol::error_codes::OPEN_FAILED.to_owned()),
                });
            }
        },
        ClientMessage::OpenCostsTab { id } => match open_costs_tab(hub, client_id) {
            Ok(outcome) => {
                if let Some(new_tab) = outcome.created {
                    hub.emit_tab(client_id, TabEvent::Updated(new_tab));
                }
                let _ = out_tx.send(DaemonMessage::CostsTabOpened {
                    id,
                    tab_id: outcome.tab_id,
                });
            }
            Err(err) => {
                let _ = out_tx.send(DaemonMessage::Error {
                    message: format!("open costs tab failed: {err:#}"),
                    request_id: Some(id),
                    code: Some(protocol::error_codes::OPEN_FAILED.to_owned()),
                });
            }
        },
        ClientMessage::OpenPlanTab { id } => match open_plan_tab(hub, client_id) {
            Ok(outcome) => {
                if let Some(new_tab) = outcome.created {
                    hub.emit_tab(client_id, TabEvent::Updated(new_tab));
                }
                let _ = out_tx.send(DaemonMessage::PlanTabOpened {
                    id,
                    tab_id: outcome.tab_id,
                });
            }
            Err(err) => {
                let _ = out_tx.send(DaemonMessage::Error {
                    message: format!("open plan tab failed: {err:#}"),
                    request_id: Some(id),
                    code: Some(protocol::error_codes::OPEN_FAILED.to_owned()),
                });
            }
        },
        ClientMessage::ListTabs => {
            let tabs = hub.state.client_layout(client_id);
            let _ = out_tx.send(DaemonMessage::Tabs { tabs });
        }
        ClientMessage::CreateTab {
            name,
            initial_session_id,
            host,
            follow,
            request_id,
        } => {
            let Some(initial) =
                one_binding(out_tx, initial_session_id, host, follow, request_id.clone())
            else {
                return Ok(());
            };
            // Resolve the default name against the current tab list so
            // sequential opens produce `Tab`, `Tab 2`, `Tab 3`, ...
            let created = hub.state.mutate_client_layout(client_id, |tabs| {
                let tab = crate::tabs::make_tab(name, initial, tabs);
                tabs.push(tab.clone());
                tab
            });
            match created {
                Ok(new_tab) => hub.emit_tab(client_id, TabEvent::Updated(new_tab)),
                Err(err) => send_tab_failure(out_tx, &err, request_id),
            }
        }
        ClientMessage::CloseTab { tab_id } => {
            let removed = hub.state.mutate_client_layout(client_id, |tabs| {
                let prev = tabs.len();
                tabs.retain(|t| t.id != tab_id);
                prev != tabs.len()
            })?;
            if removed {
                hub.emit_tab(client_id, TabEvent::Removed(tab_id));
            }
        }
        ClientMessage::RestoreTab { tab, .. } | ClientMessage::RestoreTabSnapshot { tab }
            if is_unknown_kind(&tab.content) =>
        {
            warn!(tab_id = %tab.id, "refusing to restore a tab of a kind this build does not know");
            let _ = out_tx.send(DaemonMessage::Error {
                message: "can't restore a tab this app does not understand".to_owned(),
                request_id: None,
                code: Some(protocol::error_codes::INVALID_REQUEST.to_owned()),
            });
        }
        ClientMessage::RestoreTab { tab, index } => {
            let restored = hub.state.try_mutate_client_layout(client_id, |tabs| {
                if holds_another_singleton(tabs, &tab) {
                    return Ok(None);
                }
                let restored = crate::tabs::restore_tab(tabs, tab, index)?;
                let ordered_ids = tabs.iter().map(|t| t.id.clone()).collect();
                Ok::<_, anyhow::Error>(Some((restored, ordered_ids)))
            })?;
            if let Some((restored, ordered_ids)) = restored {
                hub.emit_tab(client_id, TabEvent::Updated(restored));
                hub.emit_tab(client_id, TabEvent::Reordered(ordered_ids));
            }
        }
        ClientMessage::RestoreTabSnapshot { tab } => {
            let restored = hub.state.try_mutate_client_layout(client_id, |tabs| {
                if holds_another_singleton(tabs, &tab) {
                    return Ok(None);
                }
                crate::tabs::restore_tab_snapshot(tabs, tab).map(Some)
            })?;
            if let Some(restored) = restored {
                hub.emit_tab(client_id, TabEvent::Updated(restored));
            }
        }
        ClientMessage::RenameTab { tab_id, name } => {
            let updated = hub.state.mutate_client_layout(client_id, |tabs| {
                crate::tabs::find_tab_mut(tabs, &tab_id).map(|t| {
                    t.name = name;
                    t.clone()
                })
            })??;
            hub.emit_tab(client_id, TabEvent::Updated(updated));
        }
        ClientMessage::ReorderTabs {
            ordered_ids,
            request_id,
        } => {
            let reordered = hub.state.try_mutate_client_layout(client_id, |tabs| {
                crate::tabs::reorder_tabs(tabs, &ordered_ids)
            });
            match reordered {
                Ok(()) => hub.emit_tab(client_id, TabEvent::Reordered(ordered_ids)),
                Err(err) => send_tab_failure(out_tx, &err, request_id),
            }
        }
        ClientMessage::InitLayout { kind } => {
            // First-connect chooser reply: seed this client's brand-new layout
            // and send it the resulting tabs. CloneClient deep-copies another
            // client's layout with fresh pane ids (same sessions); AllSessions
            // builds one tab of panes over every running session.
            let clear_legacy = matches!(kind, InitLayoutKind::CloneLegacy);
            let tabs = match kind {
                InitLayoutKind::Empty | InitLayoutKind::Unknown => Vec::new(),
                InitLayoutKind::CloneLegacy => hub.state.legacy_tabs(),
                InitLayoutKind::CloneClient { client_id: source } => {
                    crate::tabs::clone_tabs_fresh_ids(&hub.state.client_layout(&source))
                }
                InitLayoutKind::AllSessions => build_all_sessions_layout(hub),
            };
            hub.state.set_client_layout(
                client_id,
                client_name.map(std::string::ToString::to_string),
                tabs,
            )?;
            if clear_legacy {
                hub.state.clear_legacy_tabs()?;
            }
            let _ = out_tx.send(DaemonMessage::Tabs {
                tabs: hub.state.client_layout(client_id),
            });
        }
        ClientMessage::ReorderContainers { ordered } => {
            let applied = reorder_containers(&hub.state, ordered)?;
            let _ = hub
                .state_events
                .send(StateEvent::ContainersReordered(applied));
        }
        ClientMessage::ReorderSessions {
            container_id,
            ordered_ids,
        } => {
            set_session_order(&hub.state, &container_id, ordered_ids.clone())?;
            let _ = hub.state_events.send(StateEvent::SessionsReordered {
                container_id,
                ordered_ids,
            });
        }
        ClientMessage::SplitPane {
            tab_id,
            pane_id,
            direction,
            place,
            touch,
            new_session_id,
            host,
            follow,
            request_id,
        } => {
            let Some(binding) =
                one_binding(out_tx, new_session_id, host, follow, request_id.clone())
            else {
                return Ok(());
            };
            let updated = hub.state.try_mutate_client_layout(client_id, |tabs| {
                let tab = crate::tabs::find_tab_mut(tabs, &tab_id)?;
                let new_pane = crate::tabs::new_pane(binding);
                if touch {
                    crate::tabs::split_tab_pane_by_hand(tab, &pane_id, direction, place, new_pane)?;
                } else {
                    crate::tabs::split_tab_pane(tab, &pane_id, direction, place, new_pane)?;
                }
                Ok::<_, anyhow::Error>(tab.clone())
            });
            match updated {
                Ok(updated) => hub.emit_tab(client_id, TabEvent::Updated(updated)),
                Err(err) => send_tab_failure(out_tx, &err, request_id),
            }
        }
        ClientMessage::ClosePane {
            tab_id,
            pane_id,
            request_id,
        } => {
            let outcome = hub.state.try_mutate_client_layout(client_id, |tabs| {
                crate::tabs::close_pane_in_tabs(tabs, &tab_id, &pane_id)
            });
            match outcome {
                Ok(crate::tabs::ClosedTab::Removed(id)) => {
                    hub.emit_tab(client_id, TabEvent::Removed(id));
                }
                Ok(crate::tabs::ClosedTab::Updated(tab)) => {
                    hub.emit_tab(client_id, TabEvent::Updated(tab));
                }
                Err(err) => send_tab_failure(out_tx, &err, request_id),
            }
        }
        ClientMessage::SetPaneRatio {
            tab_id,
            split_path,
            ratio,
        } => {
            let updated = hub.state.mutate_client_layout(client_id, |tabs| {
                let tab = crate::tabs::find_tab_mut(tabs, &tab_id)?;
                crate::tabs::set_tab_pane_ratio(tab, &split_path, ratio)?;
                Ok::<_, anyhow::Error>(tab.clone())
            })??;
            hub.emit_tab(client_id, TabEvent::Updated(updated));
        }
        ClientMessage::ReplacePaneSession {
            tab_id,
            pane_id,
            session_id,
            host,
            follow,
        } => {
            let Some(binding) = one_binding(out_tx, session_id, host, follow, None) else {
                return Ok(());
            };
            let updated = hub.state.mutate_client_layout(client_id, |tabs| {
                let tab = crate::tabs::find_tab_mut(tabs, &tab_id)?;
                let grid = crate::tabs::grid_or_err_mut(tab)?;
                crate::tabs::replace_pane_session(grid, &pane_id, binding)?;
                Ok::<_, anyhow::Error>(tab.clone())
            })??;
            hub.emit_tab(client_id, TabEvent::Updated(updated));
        }
        ClientMessage::MovePane {
            src_tab_id,
            src_pane_id,
            dst_tab_id,
            dst_pane_id,
            edge,
            touch,
            request_id,
        } => {
            if src_pane_id == dst_pane_id {
                // Self-move is a no-op; don't mutate or broadcast.
            } else {
                let mv = crate::tabs::PaneMove {
                    src_tab_id: &src_tab_id,
                    src_pane_id: &src_pane_id,
                    dst_tab_id: &dst_tab_id,
                    dst_pane_id: &dst_pane_id,
                    edge,
                    touch,
                };
                match move_pane(hub, client_id, &mv) {
                    Ok(events) => {
                        for event in events {
                            hub.emit_tab(client_id, event);
                        }
                    }
                    Err(err) => send_tab_failure(out_tx, &err, request_id),
                }
            }
        }
        ClientMessage::SwapPanes {
            src_tab_id,
            src_pane_id,
            dst_tab_id,
            dst_pane_id,
            request_id,
        } => {
            if src_tab_id == dst_tab_id && src_pane_id == dst_pane_id {
                // A swap of a pane with itself is a no-op; don't mutate or
                // broadcast.
            } else {
                let swap = crate::tabs::PaneSwap {
                    src_tab_id: &src_tab_id,
                    src_pane_id: &src_pane_id,
                    dst_tab_id: &dst_tab_id,
                    dst_pane_id: &dst_pane_id,
                };
                let swapped = hub.state.try_mutate_client_layout(client_id, |tabs| {
                    crate::tabs::swap_panes(tabs, &swap)
                });
                match swapped {
                    Ok(changed) => {
                        for tab in changed {
                            hub.emit_tab(client_id, moved_event(tab));
                        }
                    }
                    Err(err) => send_tab_failure(out_tx, &err, request_id),
                }
            }
        }
        ClientMessage::RearrangeTab { tab_id, layout } => {
            let updated = hub.state.try_mutate_client_layout(client_id, |tabs| {
                let tab = crate::tabs::find_tab_mut(tabs, &tab_id)?;
                crate::tabs::pick_layout(tab, layout)?;
                Ok::<_, anyhow::Error>(tab.clone())
            })?;
            hub.emit_tab(client_id, TabEvent::Updated(updated));
        }
        ClientMessage::MergeTabs {
            tab_ids,
            name,
            layout,
            request_id,
        } => {
            let merged = hub.state.try_mutate_client_layout(client_id, |tabs| {
                crate::tabs::merge_tabs(tabs, &tab_ids, name, layout)
            });
            let new_tab = match merged {
                Ok(new_tab) => new_tab,
                Err(err) => {
                    send_tab_failure(out_tx, &err, request_id);
                    return Ok(());
                }
            };
            // The new tab first, so its panes are in a tab after each event.
            hub.emit_tab(client_id, TabEvent::Updated(new_tab));
            for id in tab_ids {
                hub.emit_tab(client_id, TabEvent::Removed(id));
            }
        }
        ClientMessage::ExtractToNewTab {
            source_tab_id,
            pane_ids,
            name,
            layout,
            request_id,
        } => {
            let extracted = hub.state.try_mutate_client_layout(client_id, |tabs| {
                crate::tabs::extract_to_new_tab(tabs, &source_tab_id, &pane_ids, name, layout)
            });
            let crate::tabs::ExtractOutcome { new_tab, source } = match extracted {
                Ok(extracted) => extracted,
                Err(err) => {
                    send_tab_failure(out_tx, &err, request_id);
                    return Ok(());
                }
            };
            // The new tab first, so its panes are in a tab after each event.
            hub.emit_tab(client_id, TabEvent::Updated(new_tab));
            if let Some(survivor) = source {
                hub.emit_tab(client_id, TabEvent::Updated(survivor));
            } else {
                hub.emit_tab(client_id, TabEvent::Removed(source_tab_id));
            }
        }
        ClientMessage::ForgetHostSessions {
            host,
            session_ids,
            all,
            request_id,
        } => {
            if let Err(err) = forget_host_panes(hub, client_id, &host, &session_ids, all) {
                send_tab_failure(out_tx, &err, request_id);
            }
        }
        ClientMessage::RebindHostSessions {
            host,
            rebinds,
            request_id,
        } => {
            if let Err(err) =
                rebind_panes(hub, RebindScope::Client(client_id), Some(&host), &rebinds)
            {
                send_tab_failure(out_tx, &err, request_id);
            }
        }
        ClientMessage::RehostPanes {
            from,
            to,
            session_ids,
            request_id,
        } => {
            if let Err(err) = rehost_panes(hub, client_id, &from, to.as_deref(), &session_ids) {
                send_tab_failure(out_tx, &err, request_id);
            }
        }
        ClientMessage::UnbindHostPanes { host, request_id } => {
            if let Err(err) = unbind_host_panes(hub, client_id, host.as_deref()) {
                send_tab_failure(out_tx, &err, request_id);
            }
        }
        ClientMessage::BindHostSessions {
            host,
            session_ids,
            arrangement,
            request_id,
        } => {
            if matches!(arrangement, HostArrangement::Unknown) {
                let _ = out_tx.send(DaemonMessage::Error {
                    message: "This daemon cannot build that arrangement.".to_owned(),
                    request_id,
                    code: Some(protocol::error_codes::UNSUPPORTED_MESSAGE.to_owned()),
                });
                return Ok(());
            }
            let bind = HostBind {
                host: host.as_deref(),
                session_ids: &session_ids,
                arrangement: &arrangement,
            };
            if let Err(err) = bind_host_sessions(hub, client_id, &bind) {
                send_tab_failure(out_tx, &err, request_id);
            }
        }
        ClientMessage::ListHostLayouts { request_id } => {
            let _ = out_tx.send(DaemonMessage::HostLayouts {
                host_name: sysinfo::System::host_name(),
                layouts: host_layouts(hub, client_id),
                request_id,
            });
        }
        _ => warn!("tabs::handle: dispatch routed a message this module does not handle"),
    }
    Ok(())
}

/// Ensure a layout exists for a non-chooser connection: an existing client
/// (refresh its name) or the shared legacy key (no `client_id`). Legacy
/// connections mirror the pre-per-client global layout without consuming it,
/// so a real client can still adopt it through the first-connect chooser
/// (`CloneLegacy`). Real clients with no layout never reach here — they go
/// through the chooser.
pub(super) fn ensure_client_layout(hub: &Hub, client_id: &str, client_name: Option<&str>) {
    if hub.state.has_client_layout(client_id) {
        if let Err(err) = hub
            .state
            .set_client_name(client_id, client_name.map(std::string::ToString::to_string))
        {
            warn!(?err, "failed to refresh client layout name");
        }
        return;
    }
    if let Err(err) = hub.state.set_client_layout(
        client_id,
        client_name.map(std::string::ToString::to_string),
        hub.state.legacy_tabs(),
    ) {
        warn!(?err, %client_id, "failed to initialize legacy client layout");
    }
}

/// Move a pane between (possibly same) tabs and produce the broadcast events
/// to fire afterwards. Performs extract + insert under a single fallible
/// mutation so an extract that is never followed by its insert — a missing
/// destination tab, an insert edge the grid can't take — rolls the layout back
/// instead of persisting a pane that vanished from both tabs.
fn move_pane(
    hub: &Hub,
    client_id: &str,
    mv: &crate::tabs::PaneMove<'_>,
) -> anyhow::Result<Vec<TabEvent>> {
    let moved = hub
        .state
        .try_mutate_client_layout(client_id, |tabs| crate::tabs::move_pane(tabs, mv))?;
    Ok(moved.into_iter().map(moved_event).collect())
}

/// The broadcast event for one tab a move or a swap changed.
fn moved_event(tab: crate::tabs::MovedTab) -> TabEvent {
    match tab {
        crate::tabs::MovedTab::Updated(tab) => TabEvent::Updated(tab),
        crate::tabs::MovedTab::Removed(id) => TabEvent::Removed(id),
    }
}

struct OpenTabOutcome {
    tab_id: String,
    /// `Some` when a new tab was created (caller should broadcast
    /// `TabUpdated`); `None` when an existing tab matched and we just
    /// focused it.
    created: Option<TabEntry>,
}

/// What identifies a diff tab: the same key opens the same tab.
struct DiffTabKey<'a> {
    repo_id: &'a str,
    path: &'a str,
    against: Option<&'a str>,
    worktree_path: Option<&'a str>,
    /// The host of the repo's daemon; `None` is this daemon.
    host: Option<&'a str>,
}

/// Find or create a diff tab keyed on [`DiffTabKey`]. Returns the tab id
/// either way so the client can activate it. A local diff tab needs its repo
/// registered here; a foreign one (`host` set) names a repo of another
/// daemon, which this one cannot check.
fn open_diff_tab(
    hub: &Hub,
    client_id: &str,
    key: &DiffTabKey<'_>,
) -> anyhow::Result<OpenTabOutcome> {
    let &DiffTabKey {
        repo_id,
        path,
        against,
        worktree_path,
        host,
    } = key;
    if host.is_none() {
        repo_path_or_err(hub, repo_id)?;
    }
    let against_owned = against.map(str::to_string);
    let worktree_path_owned = worktree_path.map(str::to_string);
    let outcome: anyhow::Result<OpenTabOutcome> =
        hub.state.mutate_client_layout(client_id, |tabs| {
            if let Some(existing) = tabs.iter().find(|t| {
                matches!(
                    &t.content,
                    TabContent::Diff {
                        repo_id: tab_repo,
                        path: tab_path,
                        against: tab_against,
                        worktree_path: tab_worktree,
                        host: tab_host,
                    } if tab_repo == repo_id
                        && tab_path == path
                        && tab_against.as_deref() == against
                        && tab_worktree.as_deref() == worktree_path
                        && tab_host.as_deref() == host
                )
            }) {
                return Ok(OpenTabOutcome {
                    tab_id: existing.id.clone(),
                    created: None,
                });
            }
            let new_tab = TabEntry {
                id: uuid::Uuid::new_v4().to_string(),
                name: diff_tab_name(path, against_owned.as_deref()),
                content: TabContent::Diff {
                    repo_id: repo_id.to_string(),
                    path: path.to_string(),
                    against: against_owned.clone(),
                    worktree_path: worktree_path_owned.clone(),
                    host: host.map(str::to_string),
                },
                created_at: chrono::Utc::now(),
                picked_layout: None,
            };
            let id = new_tab.id.clone();
            tabs.push(new_tab.clone());
            Ok(OpenTabOutcome {
                tab_id: id,
                created: Some(new_tab),
            })
        })?;
    outcome
}

/// Find or create a viewer tab keyed on its path. Returns the tab id either
/// way so the client can activate it.
fn open_viewer_tab(hub: &Hub, client_id: &str, path: &str) -> anyhow::Result<OpenTabOutcome> {
    anyhow::ensure!(!path.trim().is_empty(), "the path is empty");
    let outcome: anyhow::Result<OpenTabOutcome> =
        hub.state.mutate_client_layout(client_id, |tabs| {
            if let Some(existing) = tabs
                .iter()
                .find(|t| matches!(&t.content, TabContent::Viewer { path: p } if p == path))
            {
                return Ok(OpenTabOutcome {
                    tab_id: existing.id.clone(),
                    created: None,
                });
            }
            let new_tab = TabEntry {
                id: uuid::Uuid::new_v4().to_string(),
                name: viewer_tab_name(path),
                content: TabContent::Viewer {
                    path: path.to_string(),
                },
                created_at: Utc::now(),
                picked_layout: None,
            };
            let id = new_tab.id.clone();
            tabs.push(new_tab.clone());
            Ok(OpenTabOutcome {
                tab_id: id,
                created: Some(new_tab),
            })
        })?;
    outcome
}

/// An `OpenFollowTab` refused with an error code of its own; any other
/// failure to open a follow tab answers `open_failed`.
#[derive(Debug)]
struct FollowRefusal {
    code: &'static str,
    message: String,
}

impl std::fmt::Display for FollowRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FollowRefusal {}

/// The longest name a gate log tab takes, its ellipsis included.
const GATE_TAB_NAME_MAX: usize = 60;

/// A gate log tab's name from its run's `command`: the command as the
/// Gates rows show it ([`protocol::short_command`]), trimmed; past [`GATE_TAB_NAME_MAX`] characters it is cut and ends in an
/// ellipsis.
fn gate_tab_name(command: &str) -> String {
    let name = protocol::short_command(command.trim());
    if name.chars().count() <= GATE_TAB_NAME_MAX {
        return name;
    }
    let mut cut: String = name.chars().take(GATE_TAB_NAME_MAX - 1).collect();
    cut.push('\u{2026}');
    cut
}

/// Every slot of `state` that can hold a claim: each local pool's, the
/// remote pool's, each builder's and the critical holder.
fn every_slot(state: &protocol::GateState) -> impl Iterator<Item = &protocol::GateSlot> {
    let pools = state.pools.iter().flat_map(|pool| &pool.slots);
    let remote = state.remote.iter().flat_map(|remote| &remote.slots);
    let builders = state.builders.iter().flat_map(|builder| &builder.slots);
    let critical = state
        .critical
        .iter()
        .filter_map(|critical| critical.holder.as_ref());
    pools.chain(remote).chain(builders).chain(critical)
}

/// The command of the claim with gate `pid` and slot start `started` in
/// `state`, while it still holds that claim and names a command.
fn live_claim_command(
    state: Option<&protocol::GateState>,
    pid: u32,
    started: chrono::DateTime<Utc>,
) -> Option<String> {
    every_slot(state?)
        .filter_map(|slot| slot.claim.as_ref())
        .find(|claim| claim.pid == Some(pid) && claim.started == Some(started))
        .and_then(|claim| claim.command.clone())
        .filter(|command| !command.trim().is_empty())
}

/// The refusal of a tab for a run whose log the hub cannot give.
fn gate_log_refusal(why: NoGateLog, pid: u32, started: chrono::DateTime<Utc>) -> FollowRefusal {
    match why {
        NoGateLog::Unknown => FollowRefusal {
            code: protocol::error_codes::NOT_FOUND,
            message: format!(
                "unknown gate run: pid {pid} started {}",
                started.to_rfc3339()
            ),
        },
        NoGateLog::Overwritten => FollowRefusal {
            code: protocol::error_codes::LOG_OVERWRITTEN,
            message: "a later run has overwritten this log".to_owned(),
        },
    }
}

/// The name of a tab following the log of gate run (`pid`, `started`): its
/// command as a short name from its claim while the live gate state holds it,
/// else from the gate's history; its log file's name when neither names one.
/// A run this daemon neither published nor served in a history is refused as
/// not found.
fn gate_log_tab_name(
    hub: &Hub,
    pid: u32,
    started: chrono::DateTime<Utc>,
) -> anyhow::Result<String> {
    let gate = hub.gate_state.as_ref();
    let found = gate.map_or(Err(NoGateLog::Unknown), |gate| gate.gate_log(pid, started));
    let log = found.map_err(|why| gate_log_refusal(why, pid, started))?;
    let command = gate.and_then(|gate| {
        live_claim_command(gate.current().as_ref(), pid, started)
            .or_else(|| gate.history_command(pid, started))
    });
    Ok(command.map_or_else(
        || {
            log.file_name().map_or_else(
                || log.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
        },
        |command| gate_tab_name(&command),
    ))
}

/// The name of a tab following the log of gate `pid` on another daemon,
/// which this one cannot look up: the run's `command` as the client gave it,
/// named as [`gate_tab_name`] names a local run's, else the pid.
fn foreign_gate_tab_name(command: Option<&str>, pid: u32) -> String {
    command
        .filter(|command| !command.trim().is_empty())
        .map_or_else(|| format!("Gate log {pid}"), gate_tab_name)
}

/// Find or create a follow tab keyed on (`source`, `host`). Returns the tab
/// id either way so the client can activate it. A source this build does not
/// know, or a file source with a blank session id or path, is refused; a
/// foreign follow (`host` set) names a session or a gate run of another
/// daemon, which this one cannot check, and a local session is not checked
/// either: whether it and its file are there is the follow's business. A
/// local gate log follow is checked: its run must be one this daemon
/// published or served in a history. `run_command` names a foreign gate run's tab and nothing else.
fn open_follow_tab(
    hub: &Hub,
    client_id: &str,
    source: FollowSource,
    host: Option<String>,
    run_command: Option<&str>,
) -> anyhow::Result<OpenTabOutcome> {
    let name = match &source {
        FollowSource::File { session_id, path } => {
            anyhow::ensure!(!session_id.trim().is_empty(), "the session id is empty");
            anyhow::ensure!(!path.trim().is_empty(), "the path is empty");
            viewer_tab_name(path)
        }
        FollowSource::GateLog { pid, .. } if host.is_some() => {
            foreign_gate_tab_name(run_command, *pid)
        }
        FollowSource::GateLog { pid, started } => gate_log_tab_name(hub, *pid, *started)?,
        FollowSource::Unknown => anyhow::bail!("the follow source is unknown"),
    };
    let content = TabContent::Follow { source, host };
    let outcome: anyhow::Result<OpenTabOutcome> =
        hub.state.mutate_client_layout(client_id, |tabs| {
            if let Some(existing) = tabs.iter().find(|t| t.content == content) {
                return Ok(OpenTabOutcome {
                    tab_id: existing.id.clone(),
                    created: None,
                });
            }
            let new_tab = TabEntry {
                id: uuid::Uuid::new_v4().to_string(),
                name,
                content,
                created_at: Utc::now(),
                picked_layout: None,
            };
            let id = new_tab.id.clone();
            tabs.push(new_tab.clone());
            Ok(OpenTabOutcome {
                tab_id: id,
                created: Some(new_tab),
            })
        })?;
    outcome
}

/// Whether `content` is of a kind this build does not know, or a follow of
/// a source it does not know: such a tab is never restored, since undo would
/// otherwise store the fields it dropped as gone.
fn is_unknown_kind(content: &TabContent) -> bool {
    matches!(
        content,
        TabContent::Unknown
            | TabContent::Follow {
                source: FollowSource::Unknown,
                ..
            }
    )
}

/// Whether restoring `tab` would give the layout `tabs` a second tab of a
/// kind a client has one of: `tab` is a Dashboard, Costs or Plan tab and
/// another of its kind is listed. Such a restore is skipped, leaving the
/// listed tab, which an undo on the client focuses in its place; logged,
/// since a restore has no reply.
fn holds_another_singleton(tabs: &[TabEntry], tab: &TabEntry) -> bool {
    let kind = match tab.content {
        TabContent::Dashboard => "Dashboard",
        TabContent::Costs => "Costs",
        TabContent::Plan => "Plan",
        TabContent::Grid { .. }
        | TabContent::Diff { .. }
        | TabContent::Viewer { .. }
        | TabContent::Follow { .. }
        | TabContent::Unknown => return false,
    };
    let another = tabs
        .iter()
        .any(|t| t.id != tab.id && t.content == tab.content);
    if another {
        info!(tab_id = %tab.id, "not restoring a second {kind} tab; the listed one stays");
    }
    another
}

/// Find or create the client's one Dashboard tab. Returns the tab id either
/// way so the client can activate it.
fn open_dashboard_tab(hub: &Hub, client_id: &str) -> anyhow::Result<OpenTabOutcome> {
    open_singleton_tab(hub, client_id, &TabContent::Dashboard, "Dashboard")
}

/// Find or create the client's one Costs tab, pushed last when created.
/// Returns the tab id either way so the client can activate it.
fn open_costs_tab(hub: &Hub, client_id: &str) -> anyhow::Result<OpenTabOutcome> {
    open_singleton_tab(hub, client_id, &TabContent::Costs, "Costs")
}

/// Find or create the client's one Plan tab, pushed last when created.
/// Returns the tab id either way so the client can activate it.
fn open_plan_tab(hub: &Hub, client_id: &str) -> anyhow::Result<OpenTabOutcome> {
    open_singleton_tab(hub, client_id, &TabContent::Plan, "Plan")
}

/// Find the client's one tab of a field-less kind (`content`), or push a new
/// one named `name` last.
fn open_singleton_tab(
    hub: &Hub,
    client_id: &str,
    content: &TabContent,
    name: &str,
) -> anyhow::Result<OpenTabOutcome> {
    hub.state.mutate_client_layout(client_id, |tabs| {
        if let Some(existing) = tabs.iter().find(|t| &t.content == content) {
            return OpenTabOutcome {
                tab_id: existing.id.clone(),
                created: None,
            };
        }
        let new_tab = TabEntry {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_owned(),
            content: content.clone(),
            created_at: Utc::now(),
            picked_layout: None,
        };
        let id = new_tab.id.clone();
        tabs.push(new_tab.clone());
        OpenTabOutcome {
            tab_id: id,
            created: Some(new_tab),
        }
    })
}

/// A viewer tab is named after the file it shows; a path ending in a
/// separator keeps the whole path as its name.
fn viewer_tab_name(path: &str) -> String {
    let basename = path.rsplit(['/', '\\']).next().unwrap_or(path);
    if basename.is_empty() {
        path.to_string()
    } else {
        basename.to_string()
    }
}

fn diff_tab_name(path: &str, against: Option<&str>) -> String {
    let basename = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match against {
        None => format!("{basename} (changes)"),
        Some("HEAD") => format!("{basename} (staged)"),
        Some(rev) => format!("{basename} @ {}", short_rev(rev)),
    }
}

fn short_rev(rev: &str) -> &str {
    if rev.len() > 7 { &rev[..7] } else { rev }
}

/// Answers a failed tab-layout request (`CreateTab`, `SplitPane`, `ClosePane`,
/// `MergeTabs`, `MovePane`, `SwapPanes`, `ReorderTabs`, `ExtractToNewTab`,
/// `ForgetHostSessions`, `RebindHostSessions`, `RehostPanes`,
/// `UnbindHostPanes`, `BindHostSessions`) with
/// an `Error` to this requester only, carrying the `request_id` it asked with
/// so the client can drop what it armed for it.
fn send_tab_failure(
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
    err: &anyhow::Error,
    request_id: Option<String>,
) {
    warn!(?err, "tab layout request failed");
    let _ = out_tx.send(DaemonMessage::Error {
        message: err.to_string(),
        request_id,
        code: Some(protocol::error_codes::TAB_REFUSED.to_owned()),
    });
}

/// The binding a tab request asks a pane to show, or `None` after refusing
/// the request with `TAB_REFUSED` (echoing `request_id`) when it names both a
/// session and a follow: a pane holds one or the other.
fn one_binding(
    out_tx: &mpsc::UnboundedSender<DaemonMessage>,
    session_id: Option<String>,
    host: Option<String>,
    follow: Option<protocol::PaneFollow>,
    request_id: Option<String>,
) -> Option<crate::tabs::PaneBinding> {
    if session_id.is_some() && follow.is_some() {
        let err = anyhow::anyhow!("a pane holds a session or a follow, not both");
        send_tab_failure(out_tx, &err, request_id);
        return None;
    }
    Some(crate::tabs::PaneBinding {
        session_id,
        host,
        follow,
    })
}

/// Build a one-tab layout with a pane per currently-running session — the
/// "open all active sessions" first-connect choice. Empty when no sessions
/// exist (the client starts with no tabs).
fn build_all_sessions_layout(hub: &Hub) -> Vec<TabEntry> {
    let panes: Vec<crate::tabs::PaneRef> = hub
        .sessions
        .listed_snapshots()
        .into_iter()
        .map(|s| crate::tabs::PaneRef {
            pane_id: uuid::Uuid::new_v4().to_string(),
            session_id: Some(s.id),
            host: None,
            follow: None,
        })
        .collect();
    let Some(grid) = crate::tabs::build_grid(&panes, 0, None) else {
        return Vec::new();
    };
    vec![TabEntry {
        id: uuid::Uuid::new_v4().to_string(),
        name: "All sessions".to_string(),
        content: TabContent::Grid { grid },
        created_at: Utc::now(),
        picked_layout: None,
    }]
}

/// Auto-close every local pane bound to `session_id` across all client layouts
/// when the session is removed: a pane's sibling fills its space, and a tab
/// whose last pane closed is removed entirely. A surviving tab untouched since
/// its layout was picked is rebuilt in that layout, by each client's own flag.
/// Emits scoped `TabUpdated` (survivors) / `TabRemoved` (emptied tabs) per
/// affected client.
pub(super) fn close_session_panes(hub: &Hub, session_id: &str) {
    if let Err(err) = close_panes_in_all_layouts(hub, |tabs| {
        crate::tabs::close_session_panes(tabs, session_id)
    }) {
        warn!(?err, "close_session_panes: state.mutate failed");
    }
}

/// Move this client's panes of `from` whose sessions are in `session_ids` to
/// `to`, then emit one scoped `TabUpdated` for each tab that changed. The
/// requester's layout only: another client's layout holds its own host keys.
/// No matching pane writes nothing and emits nothing.
fn rehost_panes(
    hub: &Hub,
    client_id: &str,
    from: &str,
    to: Option<&str>,
    session_ids: &[String],
) -> anyhow::Result<()> {
    let mut changed: Vec<TabEntry> = Vec::new();
    let written = hub.state.mutate_client_layout(client_id, |tabs| {
        changed = crate::tabs::rehost_panes(tabs, from, to, session_ids);
    });
    // [`crate::state::AppState::mutate`] changes the live state before it
    // writes the file, so a failed write is returned only after the emit:
    // clients must see the layout the daemon now holds.
    for tab in changed {
        hub.emit_tab(client_id, TabEvent::Updated(tab));
    }
    written
}

/// Whether `tabs` holds a pane [`crate::tabs::forget_host_panes`] would close:
/// read-only, so a sweep that matches nothing writes nothing and, from a
/// client with no layout yet, stores none.
fn closes_any_pane(tabs: &[TabEntry], host: &str, session_ids: &[String], all: bool) -> bool {
    if all {
        tabs.iter().filter_map(TabEntry::grid).any(|grid| {
            crate::tabs::collect_panes(grid)
                .iter()
                .any(|pane| pane.host.as_deref() == Some(host))
        })
    } else {
        session_ids
            .iter()
            .any(|session_id| crate::tabs::shows_session(tabs, Some(host), session_id))
    }
}

/// [`close_session_panes`] for another daemon's sessions, on the requester's
/// layout only: close every pane of `host` whose session is in `session_ids`,
/// or every pane of `host` when `all` is set, then emit that client's scoped
/// `TabUpdated` / `TabRemoved` events for what it closed. The requester's
/// layout only: each client's saved hosts and host keys are its own, so
/// another client's layout keeps its panes of the same key. No matching pane
/// writes nothing and emits nothing.
fn forget_host_panes(
    hub: &Hub,
    client_id: &str,
    host: &str,
    session_ids: &[String],
    all: bool,
) -> anyhow::Result<()> {
    let any_pane = hub.state.with_persisted(|state| {
        state
            .layouts
            .get(client_id)
            .is_some_and(|layout| closes_any_pane(&layout.tabs, host, session_ids, all))
    });
    if !any_pane {
        return Ok(());
    }
    let mut changed: Vec<TabEntry> = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    let written = hub.state.mutate_client_layout(client_id, |tabs| {
        let closed = crate::tabs::forget_host_panes(tabs, host, session_ids, all);
        changed = closed.updated;
        removed = closed.removed_tab_ids;
    });
    // [`crate::state::AppState::mutate`] changes the live state before it
    // writes the file, so a failed write is returned only after the emit:
    // clients must see the layout the daemon now holds.
    for tab in changed {
        hub.emit_tab(client_id, TabEvent::Updated(tab));
    }
    for tab_id in removed {
        hub.emit_tab(client_id, TabEvent::Removed(tab_id));
    }
    written
}

/// Whether `tabs` holds a pane of `host` showing a session, the panes
/// [`crate::tabs::unbind_host_panes`] closes: read-only, so an unbind that
/// matches nothing writes nothing.
fn unbinds_any_pane(tabs: &[TabEntry], host: Option<&str>) -> bool {
    tabs.iter().filter_map(TabEntry::grid).any(|grid| {
        crate::tabs::collect_panes(grid)
            .iter()
            .any(|pane| pane.host.as_deref() == host && pane.session_id.is_some())
    })
}

/// Close every pane of `host` showing a session in the requester's layout,
/// then emit that client's scoped `TabUpdated` / `TabRemoved` events. Another
/// client's layout keeps its panes of the same host key. No matching pane
/// writes nothing and emits nothing.
fn unbind_host_panes(hub: &Hub, client_id: &str, host: Option<&str>) -> anyhow::Result<()> {
    let any_pane = hub.state.with_persisted(|state| {
        state
            .layouts
            .get(client_id)
            .is_some_and(|layout| unbinds_any_pane(&layout.tabs, host))
    });
    if !any_pane {
        return Ok(());
    }
    let mut changed: Vec<TabEntry> = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    let written = hub.state.mutate_client_layout(client_id, |tabs| {
        let closed = crate::tabs::unbind_host_panes(tabs, host);
        changed = closed.updated;
        removed = closed.removed_tab_ids;
    });
    // [`crate::state::AppState::mutate`] changes the live state before it
    // writes the file, so a failed write is returned only after the emit:
    // clients must see the layout the daemon now holds.
    for tab in changed {
        hub.emit_tab(client_id, TabEvent::Updated(tab));
    }
    for tab_id in removed {
        hub.emit_tab(client_id, TabEvent::Removed(tab_id));
    }
    written
}

/// A bind request's sessions of `host` and how to lay them out.
struct HostBind<'a> {
    host: Option<&'a str>,
    session_ids: &'a [String],
    arrangement: &'a HostArrangement,
}

impl HostBind<'_> {
    /// The new tabs this bind adds after `existing`; an arrangement this
    /// build does not know adds none.
    fn tabs(&self, existing: &[TabEntry]) -> Vec<TabEntry> {
        match self.arrangement {
            HostArrangement::Auto {
                layout,
                max_per_tab,
            } => crate::tabs::auto_host_tabs(
                existing,
                self.host,
                self.session_ids,
                *layout,
                *max_per_tab,
            ),
            HostArrangement::Follow { tabs } => {
                crate::tabs::follow_host_tabs(existing, self.host, tabs, self.session_ids)
            }
            HostArrangement::Unknown => Vec::new(),
        }
    }
}

/// Append the tabs `bind` builds to the requester's layout, then emit a scoped
/// `TabUpdated` for each. A bind that adds no tab writes nothing and emits
/// nothing.
fn bind_host_sessions(hub: &Hub, client_id: &str, bind: &HostBind<'_>) -> anyhow::Result<()> {
    let adds_any = hub.state.with_persisted(|state| {
        let existing = state
            .layouts
            .get(client_id)
            .map_or(&[][..], |layout| layout.tabs.as_slice());
        !bind.tabs(existing).is_empty()
    });
    if !adds_any {
        return Ok(());
    }
    let mut added: Vec<TabEntry> = Vec::new();
    let written = hub.state.mutate_client_layout(client_id, |tabs| {
        added = bind.tabs(tabs);
        tabs.extend(added.iter().cloned());
    });
    // A failed write is returned only after the emit, as in
    // [`unbind_host_panes`]: clients must see the layout the daemon now holds.
    for tab in added {
        hub.emit_tab(client_id, TabEvent::Updated(tab));
    }
    written
}

/// Every other client's non-empty layout in the persisted state, sorted by
/// client id: not the requester's own and not the legacy layout.
fn host_layouts(hub: &Hub, client_id: &str) -> Vec<HostLayout> {
    hub.state.with_persisted(|state| {
        let mut out: Vec<HostLayout> = state
            .layouts
            .iter()
            .filter(|(id, layout)| {
                id.as_str() != client_id
                    && id.as_str() != crate::state::LEGACY_CLIENT_ID
                    && !layout.tabs.is_empty()
            })
            .map(|(id, layout)| HostLayout {
                client_id: id.clone(),
                name: layout.name.clone(),
                tabs: layout.tabs.clone(),
            })
            .collect();
        out.sort_by(|a, b| a.client_id.cmp(&b.client_id));
        out
    })
}

/// Run `close` on every client's layout, then emit each client's scoped
/// `TabUpdated` / `TabRemoved` events for what it closed.
fn close_panes_in_all_layouts(
    hub: &Hub,
    close: impl Fn(&mut Vec<TabEntry>) -> crate::tabs::SessionCloseResult,
) -> anyhow::Result<()> {
    // Per-client outcomes: a surviving tab to re-broadcast, or a tab id whose
    // last pane closed (already removed from that client's layout).
    enum Outcome {
        Updated(String, TabEntry),
        Removed(String, String),
    }
    let outcomes = hub.state.mutate_all_layouts(|layouts| {
        let mut out: Vec<Outcome> = Vec::new();
        for (cid, layout) in layouts.iter_mut() {
            let result = close(&mut layout.tabs);
            for tab in result.updated {
                out.push(Outcome::Updated(cid.clone(), tab));
            }
            for tab_id in result.removed_tab_ids {
                out.push(Outcome::Removed(cid.clone(), tab_id));
            }
        }
        out
    })?;
    for outcome in outcomes {
        match outcome {
            Outcome::Updated(cid, tab) => hub.emit_tab(&cid, TabEvent::Updated(tab)),
            Outcome::Removed(cid, tab_id) => hub.emit_tab(&cid, TabEvent::Removed(tab_id)),
        }
    }
    Ok(())
}

/// Rebind every local pane bound to `old_id` to `new_id` across every
/// client's layout, broadcasting a scoped `TabUpdated` per affected tab. A
/// resume, an auto-resume or a recovery uses it so the new session reattaches
/// to the pane its abandoned predecessor occupied instead of orphaning into
/// the sidebar.
pub(super) fn rebind_session_panes(hub: &Hub, old_id: &str, new_id: &str) {
    let rebind = HostRebind {
        old_id: old_id.to_owned(),
        new_id: new_id.to_owned(),
    };
    if let Err(err) = rebind_panes(
        hub,
        RebindScope::AllClients,
        None,
        std::slice::from_ref(&rebind),
    ) {
        warn!(?err, "rebind_session_panes: state.mutate failed");
    }
}

/// Which clients' layouts a [`rebind_panes`] call applies to.
#[derive(Clone, Copy)]
enum RebindScope<'a> {
    /// Every client's: this daemon's own sessions outlive any one client's
    /// layout, so a resume, an auto-resume or a recovery rebinds every pane
    /// that showed the old one.
    AllClients,
    /// The requester's only: another client's layout holds its own host keys,
    /// so a host's rebinds must not rewrite them.
    Client(&'a str),
}

/// Apply `rebinds` to the panes of `host` across the layouts `scope` names,
/// then emit one scoped `TabUpdated` for each tab that changed, to the client
/// whose layout it is. No matching pane writes nothing and emits nothing.
///
/// [`crate::state::AppState::mutate`] changes the live state before it writes
/// the file, so a failed write is returned only after the emit: clients must
/// see the layout the daemon now holds.
fn rebind_panes(
    hub: &Hub,
    scope: RebindScope<'_>,
    host: Option<&str>,
    rebinds: &[HostRebind],
) -> anyhow::Result<()> {
    let shows_old = |tabs: &[TabEntry]| {
        rebinds
            .iter()
            .any(|rebind| crate::tabs::shows_session(tabs, host, &rebind.old_id))
    };
    let any_pane = match scope {
        RebindScope::AllClients => hub
            .state
            .with_persisted(|state| state.layouts.values().any(|layout| shows_old(&layout.tabs))),
        RebindScope::Client(client_id) => hub.state.with_persisted(|state| {
            state
                .layouts
                .get(client_id)
                .is_some_and(|layout| shows_old(&layout.tabs))
        }),
    };
    if !any_pane {
        return Ok(());
    }
    let mut outcomes: Vec<(String, TabEntry)> = Vec::new();
    let written = match scope {
        RebindScope::AllClients => hub.state.mutate_all_layouts(|layouts| {
            for (cid, layout) in layouts.iter_mut() {
                for tab in rebind_in_layout(&mut layout.tabs, host, rebinds) {
                    outcomes.push((cid.clone(), tab));
                }
            }
        }),
        RebindScope::Client(client_id) => hub.state.mutate_client_layout(client_id, |tabs| {
            for tab in rebind_in_layout(tabs, host, rebinds) {
                outcomes.push((client_id.to_owned(), tab));
            }
        }),
    };
    for (cid, tab) in outcomes {
        hub.emit_tab(&cid, TabEvent::Updated(tab));
    }
    written
}

/// Apply `rebinds` in order to `tabs`, returning a clone of each tab whose
/// grid changed, once per tab however many rebinds touched it.
fn rebind_in_layout(
    tabs: &mut [TabEntry],
    host: Option<&str>,
    rebinds: &[HostRebind],
) -> Vec<TabEntry> {
    let mut changed: Vec<TabEntry> = Vec::new();
    for rebind in rebinds {
        for tab in crate::tabs::rebind_session(tabs, host, &rebind.old_id, &rebind.new_id) {
            changed.retain(|earlier| earlier.id != tab.id);
            changed.push(tab);
        }
    }
    changed
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::server::connection::{AuthKind, FetchRegistry, PtyLane};
    use crate::server::dispatch;
    use crate::server::test_support::{dispatch_one, drain, seed_two_pane_layout, test_hub};
    use crate::state::AppState;
    use protocol::{GridNode, PaneDropEdge};
    use std::collections::HashMap;
    use std::sync::Arc;
    use tokio::sync::{Mutex as AsyncMutex, broadcast};
    fn merge_of_one(request_id: Option<&str>) -> ClientMessage {
        ClientMessage::MergeTabs {
            tab_ids: vec!["t1".to_string()],
            name: None,
            layout: protocol::MergeLayout::TileVertical,
            request_id: request_id.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn a_rejected_merge_echoes_its_request_id() {
        let (hub, _scratch) = test_hub("merge-rid");
        seed_two_pane_layout(&hub, "c1");
        let msg = dispatch_one(&hub, merge_of_one(Some("m1"))).await;
        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, request_id: Some(id), code: Some(code) }
                    if id == "m1" && message.contains("at least two tabs")
                        && code == protocol::error_codes::TAB_REFUSED
            ),
            "{msg:?}"
        );
    }

    #[tokio::test]
    async fn an_id_less_merge_failure_still_answers_without_one() {
        let (hub, _scratch) = test_hub("merge-no-rid");
        seed_two_pane_layout(&hub, "c1");
        let msg = dispatch_one(&hub, merge_of_one(None)).await;
        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, request_id: None, .. }
                    if message.contains("at least two tabs")
            ),
            "{msg:?}"
        );
    }

    #[tokio::test]
    async fn a_rolled_back_move_pane_echoes_its_request_id() {
        let (hub, _scratch) = test_hub("move-rid");
        seed_two_pane_layout(&hub, "c1");
        let before = hub.state.client_layout("c1");
        let msg = dispatch_one(
            &hub,
            ClientMessage::MovePane {
                src_tab_id: "t1".to_string(),
                src_pane_id: "p1".to_string(),
                dst_tab_id: "ghost-tab".to_string(),
                dst_pane_id: "p2".to_string(),
                edge: PaneDropEdge::Right,
                touch: false,
                request_id: Some("v1".to_string()),
            },
        )
        .await;
        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, request_id: Some(id), .. }
                    if id == "v1" && message.contains("ghost-tab")
            ),
            "{msg:?}"
        );
        assert_eq!(
            hub.state.client_layout("c1"),
            before,
            "the move rolled back"
        );
    }

    #[tokio::test]
    async fn a_rejected_split_echoes_its_request_id() {
        let (hub, _scratch) = test_hub("split-rid");
        seed_two_pane_layout(&hub, "c1");
        let msg = dispatch_one(
            &hub,
            ClientMessage::SplitPane {
                tab_id: "ghost-tab".to_string(),
                pane_id: "p1".to_string(),
                direction: protocol::SplitDirection::Horizontal,
                place: protocol::SplitPlace::Second,
                touch: false,
                new_session_id: None,
                host: None,
                request_id: Some("s1".to_string()),
                follow: None,
            },
        )
        .await;
        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, request_id: Some(id), .. }
                    if id == "s1" && message.contains("ghost-tab")
            ),
            "{msg:?}"
        );
    }

    fn run_follow() -> protocol::PaneFollow {
        protocol::PaneFollow::DispatchRun {
            run_id: "run-1".to_string(),
        }
    }

    /// Whether `msg` is the `TAB_REFUSED` answer to a pane given both a
    /// session and a follow, echoing `expected_id`.
    fn is_both_refusal(msg: &DaemonMessage, expected_id: Option<&str>) -> bool {
        matches!(
            msg,
            DaemonMessage::Error { message, request_id, code: Some(code) }
                if request_id.as_deref() == expected_id
                    && code == protocol::error_codes::TAB_REFUSED
                    && message == "a pane holds a session or a follow, not both"
        )
    }

    #[tokio::test]
    async fn a_pane_with_both_a_session_and_a_follow_is_refused_with_its_request_id() {
        let (hub, _scratch) = test_hub("both-refused");
        seed_two_pane_layout(&hub, "c1");
        let before = hub.state.client_layout("c1");
        let refused = [
            (
                ClientMessage::CreateTab {
                    name: None,
                    initial_session_id: Some("s1".to_string()),
                    host: None,
                    follow: Some(run_follow()),
                    request_id: Some("r-create".to_string()),
                },
                Some("r-create"),
            ),
            (
                ClientMessage::SplitPane {
                    tab_id: "t1".to_string(),
                    pane_id: "p1".to_string(),
                    direction: protocol::SplitDirection::Horizontal,
                    place: protocol::SplitPlace::Second,
                    touch: false,
                    new_session_id: Some("s1".to_string()),
                    host: None,
                    follow: Some(run_follow()),
                    request_id: Some("r-split".to_string()),
                },
                Some("r-split"),
            ),
            (
                ClientMessage::ReplacePaneSession {
                    tab_id: "t1".to_string(),
                    pane_id: "p1".to_string(),
                    session_id: Some("s1".to_string()),
                    host: None,
                    follow: Some(run_follow()),
                },
                None,
            ),
        ];
        for (msg, expected_id) in refused {
            let reply = dispatch_one(&hub, msg).await;
            assert!(is_both_refusal(&reply, expected_id), "{reply:?}");
        }
        assert_eq!(
            hub.state.client_layout("c1"),
            before,
            "nothing in the layout changed"
        );
    }

    #[tokio::test]
    async fn create_tab_with_a_follow_opens_a_follow_pane() {
        let (hub, _scratch) = test_hub("create-follow");
        let replies = dispatch_all(
            &hub,
            ClientMessage::CreateTab {
                name: Some("Run".to_string()),
                initial_session_id: None,
                host: None,
                follow: Some(run_follow()),
                request_id: Some("r1".to_string()),
            },
        )
        .await;
        assert!(
            !replies
                .iter()
                .any(|m| matches!(m, DaemonMessage::Error { .. })),
            "{replies:?}"
        );
        let tabs = hub.state.client_layout("c1");
        assert_eq!(tabs.len(), 1, "{tabs:?}");
        assert!(
            matches!(
                tabs[0].grid(),
                Some(GridNode::Pane { session_id: None, follow, .. }) if *follow == Some(run_follow())
            ),
            "{tabs:?}"
        );
    }

    #[tokio::test]
    async fn a_rejected_extract_echoes_its_request_id() {
        let (hub, _scratch) = test_hub("extract-rid");
        seed_two_pane_layout(&hub, "c1");
        let msg = dispatch_one(
            &hub,
            ClientMessage::ExtractToNewTab {
                source_tab_id: "ghost-tab".to_string(),
                pane_ids: vec!["p1".to_string()],
                name: None,
                layout: None,
                request_id: Some("x1".to_string()),
            },
        )
        .await;
        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, request_id: Some(id), .. }
                    if id == "x1" && message.contains("ghost-tab")
            ),
            "{msg:?}"
        );
    }

    #[tokio::test]
    async fn a_refused_close_pane_echoes_its_request_id() {
        let (hub, _scratch) = test_hub("close-pane-rid");
        seed_two_pane_layout(&hub, "c1");
        let msg = dispatch_one(
            &hub,
            ClientMessage::ClosePane {
                tab_id: "t1".to_string(),
                pane_id: "ghost-pane".to_string(),
                request_id: Some("r1".to_string()),
            },
        )
        .await;
        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, request_id: Some(id), .. }
                    if id == "r1" && message.contains("ghost-pane")
            ),
            "{msg:?}"
        );
    }

    #[tokio::test]
    async fn opening_a_diff_tab_of_an_unknown_repo_answers_with_its_request_id() {
        let (hub, _scratch) = test_hub("open-diff-unknown");
        let msg = dispatch_one(
            &hub,
            ClientMessage::OpenDiffTab {
                id: "diff-open-1".to_string(),
                repo_id: "no-such-repo".to_string(),
                path: "src/a.rs".to_string(),
                against: None,
                worktree_path: None,
                host: None,
            },
        )
        .await;
        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, request_id: Some(id), .. }
                    if id == "diff-open-1" && message.contains("unknown repo")
            ),
            "{msg:?}"
        );
    }

    #[tokio::test]
    async fn a_foreign_diff_tab_skips_the_repo_check() {
        let (hub, _scratch) = test_hub("open-diff-foreign");
        let open = || ClientMessage::OpenDiffTab {
            id: "diff-open-2".to_string(),
            repo_id: "a-repo-of-devbox".to_string(),
            path: "src/a.rs".to_string(),
            against: None,
            worktree_path: None,
            host: Some("ssh:devbox".to_string()),
        };
        let msg = dispatch_one(&hub, open()).await;
        let DaemonMessage::DiffTabOpened { id, tab_id } = &msg else {
            unreachable!("a foreign diff tab opens without a local repo: {msg:?}");
        };
        assert_eq!(id, "diff-open-2");
        let tabs = hub.state.client_layout("c1");
        assert_eq!(tabs.len(), 1, "{tabs:?}");
        assert_eq!(&tabs[0].id, tab_id);
        assert!(
            matches!(
                &tabs[0].content,
                TabContent::Diff { repo_id, host: Some(host), .. }
                    if repo_id == "a-repo-of-devbox" && host == "ssh:devbox"
            ),
            "{:?}",
            tabs[0].content
        );

        let again = dispatch_one(&hub, open()).await;
        assert!(
            matches!(&again, DaemonMessage::DiffTabOpened { tab_id: same, .. } if same == tab_id),
            "the same foreign diff focuses the open tab: {again:?}"
        );
        assert_eq!(hub.state.client_layout("c1").len(), 1);
    }

    fn open_viewer(id: &str, path: &str) -> ClientMessage {
        ClientMessage::OpenViewerTab {
            id: id.to_string(),
            path: path.to_string(),
        }
    }

    #[tokio::test]
    async fn opening_the_same_viewer_path_twice_focuses_one_tab() {
        let (hub, _scratch) = test_hub("open-viewer-twice");
        let mut events = hub.tab_events.subscribe();

        let first = dispatch_one(&hub, open_viewer("v1", "C:\\notes\\a.md")).await;
        let (id, tab_id) = match first {
            DaemonMessage::ViewerTabOpened { id, tab_id } => (id, tab_id),
            other => unreachable!("the first open answers with its tab id: {other:?}"),
        };
        assert_eq!(id, "v1");
        assert_eq!(
            take_tab_events(&mut events).len(),
            1,
            "the created tab is broadcast once"
        );

        let second = dispatch_one(&hub, open_viewer("v2", "C:\\notes\\a.md")).await;
        let (id, focused) = match second {
            DaemonMessage::ViewerTabOpened { id, tab_id } => (id, tab_id),
            other => unreachable!("the second open answers with its tab id: {other:?}"),
        };
        assert_eq!(id, "v2");
        assert_eq!(focused, tab_id, "the same path focuses the existing tab");
        assert!(
            take_tab_events(&mut events).is_empty(),
            "focusing broadcasts nothing"
        );

        let layout = hub.state.client_layout("c1");
        assert_eq!(layout.len(), 1, "one tab for one path: {layout:?}");
        assert!(
            matches!(&layout[0].content, TabContent::Viewer { path } if path == "C:\\notes\\a.md"),
            "{layout:?}"
        );
    }

    fn open_dashboard(id: &str) -> ClientMessage {
        ClientMessage::OpenDashboardTab { id: id.to_string() }
    }

    #[tokio::test]
    async fn opening_the_dashboard_twice_focuses_one_tab() {
        let (hub, _scratch) = test_hub("open-dashboard-twice");
        let mut events = hub.tab_events.subscribe();

        let first = dispatch_one(&hub, open_dashboard("d1")).await;
        let (id, tab_id) = match first {
            DaemonMessage::DashboardTabOpened { id, tab_id } => (id, tab_id),
            other => unreachable!("the first open answers with its tab id: {other:?}"),
        };
        assert_eq!(id, "d1");
        assert_eq!(
            take_tab_events(&mut events).len(),
            1,
            "the created tab is broadcast once"
        );

        let second = dispatch_one(&hub, open_dashboard("d2")).await;
        let (id, focused) = match second {
            DaemonMessage::DashboardTabOpened { id, tab_id } => (id, tab_id),
            other => unreachable!("the second open answers with its tab id: {other:?}"),
        };
        assert_eq!(id, "d2");
        assert_eq!(focused, tab_id, "a second open focuses the existing tab");
        assert!(
            take_tab_events(&mut events).is_empty(),
            "focusing broadcasts nothing"
        );

        let layout = hub.state.client_layout("c1");
        assert_eq!(layout.len(), 1, "one Dashboard per client: {layout:?}");
        assert!(
            matches!(&layout[0].content, TabContent::Dashboard),
            "{layout:?}"
        );
        assert_eq!(layout[0].name, "Dashboard");
    }

    /// Undo of a closed Dashboard can reach the daemon after an open made a
    /// new one; the client still has one Dashboard.
    #[tokio::test]
    async fn restoring_a_dashboard_when_one_is_open_keeps_one() {
        let (hub, _scratch) = test_hub("restore-dashboard");
        let open_tab_id = match dispatch_one(&hub, open_dashboard("d1")).await {
            DaemonMessage::DashboardTabOpened { tab_id, .. } => tab_id,
            other => unreachable!("the open answers with its tab id: {other:?}"),
        };
        let closed = TabEntry {
            id: "closed-dashboard".to_owned(),
            name: "Dashboard".to_owned(),
            content: TabContent::Dashboard,
            created_at: Utc::now(),
            picked_layout: None,
        };
        let mut events = hub.tab_events.subscribe();

        for msg in [
            ClientMessage::RestoreTab {
                tab: closed.clone(),
                index: 0,
            },
            ClientMessage::RestoreTabSnapshot { tab: closed },
        ] {
            let replies = dispatch_all(&hub, msg).await;
            assert!(replies.is_empty(), "nothing to answer: {replies:?}");
            assert!(
                take_tab_events(&mut events).is_empty(),
                "no second Dashboard is broadcast"
            );
            let layout = hub.state.client_layout("c1");
            assert_eq!(layout.len(), 1, "one Dashboard per client: {layout:?}");
            assert_eq!(layout[0].id, open_tab_id, "the open one stays");
        }
    }

    fn open_costs(id: &str) -> ClientMessage {
        ClientMessage::OpenCostsTab { id: id.to_string() }
    }

    #[tokio::test]
    async fn open_costs_tab_creates_one_and_then_focuses_it() {
        let (hub, _scratch) = test_hub("open-costs-twice");
        dispatch_one(&hub, open_dashboard("d1")).await;
        let mut events = hub.tab_events.subscribe();

        let (id, tab_id) = match dispatch_one(&hub, open_costs("c1")).await {
            DaemonMessage::CostsTabOpened { id, tab_id } => (id, tab_id),
            other => unreachable!("the first open answers with its tab id: {other:?}"),
        };
        assert_eq!(id, "c1");
        assert_eq!(
            take_tab_events(&mut events).len(),
            1,
            "the created tab is broadcast once"
        );

        let (id, focused) = match dispatch_one(&hub, open_costs("c2")).await {
            DaemonMessage::CostsTabOpened { id, tab_id } => (id, tab_id),
            other => unreachable!("the second open answers with its tab id: {other:?}"),
        };
        assert_eq!(id, "c2");
        assert_eq!(focused, tab_id, "a second open focuses the existing tab");
        assert!(
            take_tab_events(&mut events).is_empty(),
            "focusing broadcasts nothing"
        );

        let layout = hub.state.client_layout("c1");
        assert_eq!(
            layout.len(),
            2,
            "the Dashboard and one Costs tab: {layout:?}"
        );
        assert_eq!(layout[1].id, tab_id, "the Costs tab is pushed last");
        assert_eq!(layout[1].content, TabContent::Costs);
        assert_eq!(layout[1].name, "Costs");
    }

    #[tokio::test]
    async fn restoring_a_second_costs_tab_is_refused() {
        let (hub, _scratch) = test_hub("restore-costs");
        let open_tab_id = match dispatch_one(&hub, open_costs("c1")).await {
            DaemonMessage::CostsTabOpened { tab_id, .. } => tab_id,
            other => unreachable!("the open answers with its tab id: {other:?}"),
        };
        let closed = TabEntry {
            id: "closed-costs".to_owned(),
            name: "Costs".to_owned(),
            content: TabContent::Costs,
            created_at: Utc::now(),
            picked_layout: None,
        };
        let mut events = hub.tab_events.subscribe();

        for msg in [
            ClientMessage::RestoreTab {
                tab: closed.clone(),
                index: 0,
            },
            ClientMessage::RestoreTabSnapshot { tab: closed },
        ] {
            let replies = dispatch_all(&hub, msg).await;
            assert!(replies.is_empty(), "nothing to answer: {replies:?}");
            assert!(
                take_tab_events(&mut events).is_empty(),
                "no second Costs tab is broadcast"
            );
            let layout = hub.state.client_layout("c1");
            assert_eq!(layout.len(), 1, "one Costs tab per client: {layout:?}");
            assert_eq!(layout[0].id, open_tab_id, "the open one stays");
        }
    }

    fn open_plan(id: &str) -> ClientMessage {
        ClientMessage::OpenPlanTab { id: id.to_string() }
    }

    #[tokio::test]
    async fn open_plan_tab_creates_one_and_then_focuses_it() {
        let (hub, _scratch) = test_hub("open-plan-twice");
        dispatch_one(&hub, open_dashboard("d1")).await;
        let mut events = hub.tab_events.subscribe();

        let (id, tab_id) = match dispatch_one(&hub, open_plan("c1")).await {
            DaemonMessage::PlanTabOpened { id, tab_id } => (id, tab_id),
            other => unreachable!("the first open answers with its tab id: {other:?}"),
        };
        assert_eq!(id, "c1");
        assert_eq!(
            take_tab_events(&mut events).len(),
            1,
            "the created tab is broadcast once"
        );

        let (id, focused) = match dispatch_one(&hub, open_plan("c2")).await {
            DaemonMessage::PlanTabOpened { id, tab_id } => (id, tab_id),
            other => unreachable!("the second open answers with its tab id: {other:?}"),
        };
        assert_eq!(id, "c2");
        assert_eq!(focused, tab_id, "a second open focuses the existing tab");
        assert!(
            take_tab_events(&mut events).is_empty(),
            "focusing broadcasts nothing"
        );

        let layout = hub.state.client_layout("c1");
        assert_eq!(
            layout.len(),
            2,
            "the Dashboard and one Plan tab: {layout:?}"
        );
        assert_eq!(layout[1].id, tab_id, "the Plan tab is pushed last");
        assert_eq!(layout[1].content, TabContent::Plan);
        assert_eq!(layout[1].name, "Plan");
    }

    #[tokio::test]
    async fn restoring_a_second_plan_tab_is_refused() {
        let (hub, _scratch) = test_hub("restore-plan");
        let open_tab_id = match dispatch_one(&hub, open_plan("c1")).await {
            DaemonMessage::PlanTabOpened { tab_id, .. } => tab_id,
            other => unreachable!("the open answers with its tab id: {other:?}"),
        };
        let closed = TabEntry {
            id: "closed-plan".to_owned(),
            name: "Plan".to_owned(),
            content: TabContent::Plan,
            created_at: Utc::now(),
            picked_layout: None,
        };
        let mut events = hub.tab_events.subscribe();

        for msg in [
            ClientMessage::RestoreTab {
                tab: closed.clone(),
                index: 0,
            },
            ClientMessage::RestoreTabSnapshot { tab: closed },
        ] {
            let replies = dispatch_all(&hub, msg).await;
            assert!(replies.is_empty(), "nothing to answer: {replies:?}");
            assert!(
                take_tab_events(&mut events).is_empty(),
                "no second Plan tab is broadcast"
            );
            let layout = hub.state.client_layout("c1");
            assert_eq!(layout.len(), 1, "one Plan tab per client: {layout:?}");
            assert_eq!(layout[0].id, open_tab_id, "the open one stays");
        }
    }

    #[tokio::test]
    async fn an_empty_viewer_path_is_refused() {
        let (hub, _scratch) = test_hub("open-viewer-empty");
        let msg = dispatch_one(&hub, open_viewer("v1", "  ")).await;
        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, request_id: Some(id), .. }
                    if id == "v1" && message == "open viewer tab failed: the path is empty"
            ),
            "{msg:?}"
        );
        assert!(
            hub.state.client_layout("c1").is_empty(),
            "a refused path stores no tab"
        );
    }

    #[tokio::test]
    async fn a_viewer_tab_is_named_after_the_file() {
        let (hub, _scratch) = test_hub("open-viewer-name");
        for (request, path, name) in [
            ("v1", "C:\\notes\\a.md", "a.md"),
            ("v2", "/home/u/b.txt", "b.txt"),
        ] {
            let msg = dispatch_one(&hub, open_viewer(request, path)).await;
            let tab_id = match msg {
                DaemonMessage::ViewerTabOpened { tab_id, .. } => tab_id,
                other => unreachable!("{path} opens a viewer tab: {other:?}"),
            };
            let layout = hub.state.client_layout("c1");
            let tab = layout
                .iter()
                .find(|t| t.id == tab_id)
                .expect("the answered tab is in the layout");
            assert_eq!(tab.name, name, "{path}");
        }
    }

    fn follow_source(path: &str) -> FollowSource {
        FollowSource::File {
            session_id: "s1".to_string(),
            path: path.to_string(),
        }
    }

    fn open_follow(id: &str, source: FollowSource, host: Option<&str>) -> ClientMessage {
        ClientMessage::OpenFollowTab {
            id: id.to_string(),
            source,
            host: host.map(str::to_string),
            name: None,
        }
    }

    /// An open of [`GATE_PID`]'s log on `host`, naming its run `name`.
    fn open_gate(id: &str, host: Option<&str>, name: Option<&str>) -> ClientMessage {
        ClientMessage::OpenFollowTab {
            id: id.to_string(),
            source: gate_source(GATE_PID),
            host: host.map(str::to_string),
            name: name.map(str::to_string),
        }
    }

    #[tokio::test]
    async fn opening_a_follow_tab_adds_it_and_the_same_follow_focuses_it() {
        let (hub, _scratch) = test_hub("open-follow-twice");
        let mut events = hub.tab_events.subscribe();
        let source = follow_source("logs/build.log");

        let first = dispatch_one(&hub, open_follow("f1", source.clone(), Some("ssh:devbox"))).await;
        let (id, tab_id) = match first {
            DaemonMessage::FollowTabOpened { id, tab_id } => (id, tab_id),
            other => unreachable!("the first open answers with its tab id: {other:?}"),
        };
        assert_eq!(id, "f1");
        assert_eq!(
            take_tab_events(&mut events).len(),
            1,
            "the created tab is broadcast once"
        );
        let layout = hub.state.client_layout("c1");
        assert_eq!(layout.len(), 1, "{layout:?}");
        assert_eq!(layout[0].id, tab_id);
        assert_eq!(layout[0].name, "build.log", "named after the file");
        assert_eq!(
            layout[0].content,
            TabContent::Follow {
                source: source.clone(),
                host: Some("ssh:devbox".to_string()),
            }
        );

        let second =
            dispatch_one(&hub, open_follow("f2", source.clone(), Some("ssh:devbox"))).await;
        assert!(
            matches!(&second, DaemonMessage::FollowTabOpened { id, tab_id: same } if id == "f2" && *same == tab_id),
            "the same follow focuses the existing tab: {second:?}"
        );
        assert!(
            take_tab_events(&mut events).is_empty(),
            "focusing broadcasts nothing"
        );
        assert_eq!(hub.state.client_layout("c1").len(), 1);

        let here = dispatch_one(&hub, open_follow("f3", source, None)).await;
        assert!(
            matches!(&here, DaemonMessage::FollowTabOpened { tab_id: other, .. } if *other != tab_id),
            "the same file on another host is another tab: {here:?}"
        );
        assert_eq!(hub.state.client_layout("c1").len(), 2);
    }

    /// The gate whose run the gate log tab tests open.
    const GATE_PID: u32 = 4242;

    /// When [`GATE_PID`]'s run took its slot.
    fn gate_started() -> chrono::DateTime<Utc> {
        "2026-10-01T11:00:00.5Z".parse().expect("a moment")
    }

    /// A hub whose published gate state holds [`GATE_PID`]'s busy claim,
    /// running `command` and logging to `<scratch>/gate/run-4242.log`.
    fn gate_hub(
        tag: &str,
        command: Option<&str>,
    ) -> (Hub, crate::server::test_support::ScratchDir) {
        let (mut hub, scratch) = test_hub(tag);
        let claim = protocol::GateClaim {
            pid: Some(GATE_PID),
            started: Some(gate_started()),
            command: command.map(str::to_owned),
            log: Some(
                scratch
                    .path()
                    .join("gate")
                    .join("run-4242.log")
                    .display()
                    .to_string(),
            ),
            ..protocol::GateClaim::default()
        };
        crate::server::test_support::enable_gate_state(
            &mut hub,
            Some(crate::gate_state::busy_wire_state(vec![claim])),
            None,
        );
        (hub, scratch)
    }

    fn gate_source(pid: u32) -> FollowSource {
        FollowSource::GateLog {
            pid,
            started: gate_started(),
        }
    }

    #[tokio::test]
    async fn opening_a_gate_log_tab_names_it_after_the_command() {
        let (hub, _scratch) = gate_hub(
            "open-gate-name",
            Some(r"C:\tools\cargo.exe nextest run -p daemon"),
        );
        let msg = dispatch_one(&hub, open_follow("g1", gate_source(GATE_PID), None)).await;
        let tab_id = match msg {
            DaemonMessage::FollowTabOpened { tab_id, .. } => tab_id,
            other => unreachable!("a known gate run opens a tab: {other:?}"),
        };
        let layout = hub.state.client_layout("c1");
        assert_eq!(layout.len(), 1, "{layout:?}");
        assert_eq!(layout[0].id, tab_id);
        assert_eq!(layout[0].name, "cargo nextest run -p daemon");
        assert_eq!(
            layout[0].content,
            TabContent::Follow {
                source: gate_source(GATE_PID),
                host: None,
            }
        );
    }

    #[tokio::test]
    async fn a_finished_gate_runs_tab_is_named_after_its_command() {
        let (mut hub, scratch) = test_hub("open-gate-finished");
        let mut run = crate::dashboard::tracks::test_run(
            protocol::GateRunState::Ok,
            None,
            Some(gate_started()),
        );
        run.pid = GATE_PID;
        run.command = r"C:\tools\cargo.exe nextest run -p daemon".to_owned();
        run.log = Some(scratch.path().join("run-4242.log").display().to_string());
        let lists = crate::gate_state::HistoryLists {
            runs: vec![run],
            ..crate::gate_state::HistoryLists::default()
        };
        crate::server::test_support::enable_gate_state_with_history(
            &mut hub,
            None,
            None,
            Arc::new(move |_| Some(lists.clone())),
        );
        let gate = hub.gate_state.clone().expect("the hub serves gates");
        gate.read_history(crate::gate_state::RepoFolders::default())
            .await;

        let msg = dispatch_one(&hub, open_follow("g1", gate_source(GATE_PID), None)).await;

        assert!(
            matches!(msg, DaemonMessage::FollowTabOpened { .. }),
            "a run the history named opens a tab: {msg:?}"
        );
        let layout = hub.state.client_layout("c1");
        assert_eq!(layout.len(), 1, "{layout:?}");
        assert_eq!(layout[0].name, "cargo nextest run -p daemon");
    }

    #[tokio::test]
    async fn reopening_a_gate_log_tab_focuses_it() {
        let (hub, _scratch) = gate_hub("reopen-gate", Some("cargo build"));
        let mut events = hub.tab_events.subscribe();
        let first = dispatch_one(&hub, open_follow("g1", gate_source(GATE_PID), None)).await;
        let DaemonMessage::FollowTabOpened { tab_id, .. } = first else {
            unreachable!("the first open answers with its tab id: {first:?}");
        };
        assert_eq!(take_tab_events(&mut events).len(), 1);
        let second = dispatch_one(&hub, open_follow("g2", gate_source(GATE_PID), None)).await;
        assert!(
            matches!(&second, DaemonMessage::FollowTabOpened { id, tab_id: same } if id == "g2" && *same == tab_id),
            "the same run focuses the existing tab: {second:?}"
        );
        assert!(
            take_tab_events(&mut events).is_empty(),
            "focusing broadcasts nothing"
        );
        assert_eq!(hub.state.client_layout("c1").len(), 1);
    }

    #[tokio::test]
    async fn an_unknown_gate_run_tab_is_refused() {
        let (hub, _scratch) = gate_hub("open-gate-unknown", Some("cargo build"));
        let (bare, _bare_scratch) = test_hub("open-gate-no-state");
        let unknown = format!(
            "open follow tab failed: unknown gate run: pid {} started {}",
            GATE_PID + 1,
            gate_started().to_rfc3339()
        );
        let unknown_here = format!(
            "open follow tab failed: unknown gate run: pid {GATE_PID} started {}",
            gate_started().to_rfc3339()
        );
        for (hub, pid, why) in [
            (&hub, GATE_PID + 1, unknown),
            (&bare, GATE_PID, unknown_here),
        ] {
            let open = ClientMessage::OpenFollowTab {
                id: "g1".to_string(),
                source: gate_source(pid),
                host: None,
                name: Some("cargo build".to_string()),
            };
            let msg = dispatch_one(hub, open).await;
            assert!(
                matches!(
                    &msg,
                    DaemonMessage::Error { message, request_id: Some(id), code: Some(got) }
                        if id == "g1" && *message == why && got == "not_found"
                ),
                "{msg:?}"
            );
            assert!(
                hub.state.client_layout("c1").is_empty(),
                "a refused gate log stores no tab"
            );
        }
    }

    #[tokio::test]
    async fn an_overwritten_gate_log_tab_is_refused() {
        let (mut hub, scratch) = test_hub("open-gate-overwritten");
        let log = scratch.path().join("gate").join("run.log");
        let claim = |pid, started| protocol::GateClaim {
            pid: Some(pid),
            started: Some(started),
            log: Some(log.display().to_string()),
            ..protocol::GateClaim::default()
        };
        let later = gate_started() + chrono::Duration::minutes(1);
        let claims = vec![claim(GATE_PID, gate_started()), claim(GATE_PID + 1, later)];
        crate::server::test_support::enable_gate_state(
            &mut hub,
            Some(crate::gate_state::busy_wire_state(claims)),
            None,
        );

        let msg = dispatch_one(&hub, open_follow("g1", gate_source(GATE_PID), None)).await;

        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, code: Some(code), .. }
                    if code == "log_overwritten"
                        && message == "open follow tab failed: a later run has overwritten this log"
            ),
            "{msg:?}"
        );
        assert_eq!(hub.state.client_layout("c1").len(), 0);
    }

    #[tokio::test]
    async fn a_foreign_gate_log_tab_takes_the_given_name_and_is_focused_again() {
        let (hub, _scratch) = test_hub("open-gate-foreign");
        let mut events = hub.tab_events.subscribe();
        let command = Some(r"C:\tools\cargo.exe nextest run -p daemon");
        let first = dispatch_one(&hub, open_gate("g1", Some("ssh:devbox"), command)).await;
        let DaemonMessage::FollowTabOpened { tab_id, .. } = first else {
            unreachable!("a foreign gate run opens a tab unchecked: {first:?}");
        };
        let layout = hub.state.client_layout("c1");
        assert_eq!(layout.len(), 1, "{layout:?}");
        assert_eq!(layout[0].name, "cargo nextest run -p daemon");
        assert_eq!(
            layout[0].content,
            TabContent::Follow {
                source: gate_source(GATE_PID),
                host: Some("ssh:devbox".to_string()),
            }
        );
        assert_eq!(take_tab_events(&mut events).len(), 1);

        let second = dispatch_one(&hub, open_gate("g2", Some("ssh:devbox"), None)).await;
        assert!(
            matches!(&second, DaemonMessage::FollowTabOpened { id, tab_id: same } if id == "g2" && *same == tab_id),
            "the same run on the same host focuses its tab: {second:?}"
        );
        assert!(take_tab_events(&mut events).is_empty());
        let other = dispatch_one(&hub, open_gate("g3", Some("box.ts.net"), command)).await;
        assert!(
            matches!(&other, DaemonMessage::FollowTabOpened { tab_id: new, .. } if *new != tab_id),
            "the same pid and start on another host is another tab: {other:?}"
        );
        assert_eq!(hub.state.client_layout("c1").len(), 2);
    }

    #[tokio::test]
    async fn a_foreign_gate_log_tab_with_no_name_is_named_by_its_pid() {
        for (tag, name) in [("gate-no-name", None), ("gate-blank-name", Some("  "))] {
            let (hub, _scratch) = test_hub(tag);
            dispatch_one(&hub, open_gate("g1", Some("ssh:devbox"), name)).await;
            let layout = hub.state.client_layout("c1");
            let names: Vec<&str> = layout.iter().map(|tab| tab.name.as_str()).collect();
            assert_eq!(names, ["Gate log 4242"], "{name:?}");
        }
    }

    #[tokio::test]
    async fn a_local_gate_log_tab_ignores_the_given_name() {
        let (hub, _scratch) = gate_hub("open-gate-own-name", Some("cargo build"));
        dispatch_one(&hub, open_gate("g1", None, Some("something else"))).await;
        let layout = hub.state.client_layout("c1");
        let names: Vec<&str> = layout.iter().map(|tab| tab.name.as_str()).collect();
        assert_eq!(names, ["cargo build"]);
    }

    #[test]
    fn gate_tab_name_reads_a_quoted_program() {
        assert_eq!(
            gate_tab_name(r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoProfile -File x.ps1"#),
            "pwsh -NoProfile -File x.ps1"
        );
    }

    #[test]
    fn a_gate_tab_name_is_the_programs_stem_then_the_rest_cut_to_60() {
        let long = format!("cargo {}", "x".repeat(80));
        let cut = format!("cargo {}\u{2026}", "x".repeat(53));
        for (command, name) in [
            (r"C:\tools\cargo.exe nextest run", "cargo nextest run"),
            (
                "pwsh -NoProfile -File tools/gate.ps1",
                "pwsh -NoProfile -File tools/gate.ps1",
            ),
            ("/usr/bin/cargo   build  ", "cargo build"),
            ("tools/rt.ps1", "rt.ps1"),
            ("  cargo  ", "cargo"),
            (long.as_str(), cut.as_str()),
        ] {
            assert_eq!(gate_tab_name(command), name, "{command}");
        }
        assert_eq!(gate_tab_name(&long).chars().count(), 60);
    }

    #[tokio::test]
    async fn a_follow_tab_of_a_blank_path_or_an_unknown_source_is_refused() {
        let (hub, _scratch) = test_hub("open-follow-refused");
        for (source, why) in [
            (follow_source("  "), "the path is empty"),
            (FollowSource::Unknown, "the follow source is unknown"),
        ] {
            let msg = dispatch_one(&hub, open_follow("f1", source, None)).await;
            assert!(
                matches!(
                    &msg,
                    DaemonMessage::Error { message, request_id: Some(id), .. }
                        if id == "f1" && *message == format!("open follow tab failed: {why}")
                ),
                "{msg:?}"
            );
        }
        assert!(
            hub.state.client_layout("c1").is_empty(),
            "a refused follow stores no tab"
        );
    }

    /// A follow of a source this build does not know is never restored, as
    /// a tab of a kind it does not know is not.
    #[tokio::test]
    async fn restoring_a_follow_tab_of_an_unknown_source_is_refused() {
        let (hub, _scratch) = test_hub("restore-follow-unknown");
        seed_two_pane_layout(&hub, "c1");
        let before = hub.state.client_layout("c1");
        let unknown = TabEntry {
            id: "closed-follow".to_owned(),
            name: "gate".to_owned(),
            content: TabContent::Follow {
                source: FollowSource::Unknown,
                host: None,
            },
            created_at: Utc::now(),
            picked_layout: None,
        };
        for msg in [
            ClientMessage::RestoreTab {
                tab: unknown.clone(),
                index: 0,
            },
            ClientMessage::RestoreTabSnapshot { tab: unknown },
        ] {
            let reply = dispatch_one(&hub, msg).await;
            assert!(
                matches!(
                    &reply,
                    DaemonMessage::Error { message, request_id: None, .. }
                        if message == "can't restore a tab this app does not understand"
                ),
                "{reply:?}"
            );
            assert_eq!(hub.state.client_layout("c1"), before);
        }
    }

    #[tokio::test]
    async fn restoring_a_follow_tab_puts_it_back() {
        let (hub, _scratch) = test_hub("restore-follow");
        let closed = TabEntry {
            id: "closed-follow".to_owned(),
            name: "build.log".to_owned(),
            content: TabContent::Follow {
                source: follow_source("logs/build.log"),
                host: Some("ssh:devbox".to_owned()),
            },
            created_at: Utc::now(),
            picked_layout: None,
        };
        let replies = dispatch_all(
            &hub,
            ClientMessage::RestoreTab {
                tab: closed.clone(),
                index: 0,
            },
        )
        .await;
        assert!(replies.is_empty(), "nothing to answer: {replies:?}");
        assert_eq!(hub.state.client_layout("c1"), vec![closed]);
    }

    /// A cross-tab move extracts from the source before it discovers the
    /// destination is unknown — and, within one tab, before it discovers the
    /// insert target is gone; both roll the layout back.
    #[test]
    fn failed_cross_tab_move_leaves_layout_unchanged() {
        let (hub, _scratch) = test_hub("rollback-move");
        seed_two_pane_layout(&hub, "c1");
        let before = hub.state.client_layout("c1");

        let err = move_pane(
            &hub,
            "c1",
            &move_of(("t1", "p1"), ("ghost-tab", "p2"), PaneDropEdge::Right),
        )
        .expect_err("the destination tab is unknown");
        assert!(
            err.to_string().contains("ghost-tab"),
            "unexpected error: {err}"
        );
        assert_eq!(
            hub.state.client_layout("c1"),
            before,
            "the extracted pane is back in its source tab"
        );

        move_pane(
            &hub,
            "c1",
            &move_of(("t1", "p1"), ("t1", "p1"), PaneDropEdge::Right),
        )
        .expect_err("the pane cannot be inserted next to itself");
        assert_eq!(
            hub.state.client_layout("c1"),
            before,
            "a failed same-tab move is rolled back too"
        );
    }

    /// One pane move, as a pill drop or a menu sends it.
    fn move_of<'a>(
        src: (&'a str, &'a str),
        dst: (&'a str, &'a str),
        edge: PaneDropEdge,
    ) -> crate::tabs::PaneMove<'a> {
        crate::tabs::PaneMove {
            src_tab_id: src.0,
            src_pane_id: src.1,
            dst_tab_id: dst.0,
            dst_pane_id: dst.1,
            edge,
            touch: false,
        }
    }

    /// Dispatch `msg` as client `c1`, returning every message it sent to that
    /// connection. A request that answers nothing on success leaves it empty.
    async fn dispatch_all(hub: &Hub, msg: ClientMessage) -> Vec<DaemonMessage> {
        dispatch_as(hub, "c1", msg).await
    }

    /// Dispatch `msg` as `client_id`, returning every message it sent to that
    /// connection. A request that answers nothing on success leaves it empty.
    async fn dispatch_as(hub: &Hub, client_id: &str, msg: ClientMessage) -> Vec<DaemonMessage> {
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let (file_tx, _file_rx) = mpsc::channel(1);
        let pty_lane: Arc<PtyLane> = Arc::default();
        let fetches: FetchRegistry = Arc::new(AsyncMutex::new(HashMap::new()));
        let local = AuthKind::Local;
        let ctx = ConnCtx {
            out_tx: &out_tx,
            file_tx: &file_tx,
            pty_lane: &pty_lane,
            fetches: &fetches,
            tails: &Arc::default(),
            client_id,
            client_name: None,
            connection: 1,
            auth: &local,
        };
        dispatch(hub, msg, &ctx).await.expect("dispatch succeeds");
        drain(&mut out_rx)
    }

    /// Every tab event the hub emitted since `rx` was made.
    fn take_tab_events(
        rx: &mut broadcast::Receiver<crate::server::ScopedTabEvent>,
    ) -> Vec<TabEvent> {
        let mut out = Vec::new();
        while let Ok(scoped) = rx.try_recv() {
            out.push(scoped.event);
        }
        out
    }

    /// Every scoped tab event the hub emitted since `rx` was made, keeping the
    /// client each one was addressed to.
    fn scoped_tab_events(
        rx: &mut broadcast::Receiver<crate::server::ScopedTabEvent>,
    ) -> Vec<crate::server::ScopedTabEvent> {
        let mut out = Vec::new();
        while let Ok(scoped) = rx.try_recv() {
            out.push(scoped);
        }
        out
    }

    /// A tab whose panes, in order, are `panes`, each bound to `s-<pane id>`.
    fn seeded_tab(id: &str, panes: &[&str]) -> TabEntry {
        let bound: Vec<crate::tabs::PaneRef> = panes
            .iter()
            .map(|pane| crate::server::test_support::local_pane(pane, Some(&format!("s-{pane}"))))
            .collect();
        let grid = crate::tabs::build_balanced(&bound, protocol::SplitDirection::Horizontal)
            .expect("panes build a grid");
        TabEntry {
            id: id.to_string(),
            name: id.to_string(),
            content: TabContent::Grid { grid },
            created_at: Utc::now(),
            picked_layout: None,
        }
    }

    /// Tabs `t1` (panes `p1`, `p2`) and `t2` (panes `p3`, `p4`), all bound.
    fn seed_bound_layout(hub: &Hub, client_id: &str) {
        hub.state
            .mutate_client_layout(client_id, |tabs| {
                tabs.push(seeded_tab("t1", &["p1", "p2"]));
                tabs.push(seeded_tab("t2", &["p3", "p4"]));
            })
            .expect("seed the client layout");
    }

    fn swap_of(src: (&str, &str), dst: (&str, &str), request_id: Option<&str>) -> ClientMessage {
        ClientMessage::SwapPanes {
            src_tab_id: src.0.to_string(),
            src_pane_id: src.1.to_string(),
            dst_tab_id: dst.0.to_string(),
            dst_pane_id: dst.1.to_string(),
            request_id: request_id.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn a_refused_swap_panes_echoes_its_request_id_and_rolls_back() {
        let (hub, _scratch) = test_hub("swap-rid");
        seed_bound_layout(&hub, "c1");
        let before = hub.state.client_layout("c1");
        let msg = dispatch_one(&hub, swap_of(("t1", "p1"), ("ghost-tab", "p2"), Some("w1"))).await;
        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, request_id: Some(id), .. }
                    if id == "w1" && message.contains("ghost-tab")
            ),
            "{msg:?}"
        );
        assert_eq!(
            hub.state.client_layout("c1"),
            before,
            "the refused swap changed nothing"
        );
    }

    #[tokio::test]
    async fn swap_panes_emits_a_tab_update_for_each_tab() {
        let (hub, _scratch) = test_hub("swap-events");
        seed_bound_layout(&hub, "c1");
        let mut events = hub.tab_events.subscribe();

        let replies = dispatch_all(&hub, swap_of(("t1", "p1"), ("t2", "p3"), None)).await;
        assert!(
            replies.is_empty(),
            "a swap answers nothing on success: {replies:?}"
        );

        let events = take_tab_events(&mut events);
        let sessions = |tab: &TabEntry| crate::tabs::collect_panes(tab.grid().expect("a grid tab"));
        let [TabEvent::Updated(src), TabEvent::Updated(dst)] = events.as_slice() else {
            unreachable!("expected one update per tab, got {events:?}");
        };
        assert_eq!(src.id, "t1");
        assert_eq!(
            sessions(src),
            vec![
                crate::server::test_support::local_pane("p1", Some("s-p3")),
                crate::server::test_support::local_pane("p2", Some("s-p2")),
            ]
        );
        assert_eq!(dst.id, "t2");
        assert_eq!(
            sessions(dst),
            vec![
                crate::server::test_support::local_pane("p3", Some("s-p1")),
                crate::server::test_support::local_pane("p4", Some("s-p4")),
            ]
        );
    }

    /// The pane ids of `tab`'s grid, in walk order.
    fn pane_ids(tab: &TabEntry) -> Vec<String> {
        crate::tabs::collect_panes(tab.grid().expect("a grid tab"))
            .into_iter()
            .map(|pane| pane.pane_id)
            .collect()
    }

    #[tokio::test]
    async fn merge_tabs_emits_the_new_tab_before_removing_the_merged_ones() {
        let (hub, _scratch) = test_hub("merge-order");
        seed_bound_layout(&hub, "c1");
        let mut events = hub.tab_events.subscribe();

        let merge = ClientMessage::MergeTabs {
            tab_ids: vec!["t1".to_string(), "t2".to_string()],
            name: None,
            layout: protocol::MergeLayout::TileVertical,
            request_id: None,
        };
        let replies = dispatch_all(&hub, merge).await;
        assert!(replies.is_empty(), "a merge answers nothing: {replies:?}");

        let events = take_tab_events(&mut events);
        let [
            TabEvent::Updated(merged),
            TabEvent::Removed(first),
            TabEvent::Removed(second),
        ] = events.as_slice()
        else {
            unreachable!("expected the new tab, then each merged tab's removal: {events:?}");
        };
        assert_eq!(pane_ids(merged), ["p1", "p2", "p3", "p4"]);
        assert_eq!((first.as_str(), second.as_str()), ("t1", "t2"));
    }

    fn extract_of(source_tab_id: &str, pane_ids: &[&str]) -> ClientMessage {
        ClientMessage::ExtractToNewTab {
            source_tab_id: source_tab_id.to_string(),
            pane_ids: pane_ids.iter().map(|id| (*id).to_string()).collect(),
            name: None,
            layout: None,
            request_id: None,
        }
    }

    #[tokio::test]
    async fn extract_to_new_tab_emits_the_new_tab_before_its_source() {
        let (hub, _scratch) = test_hub("extract-order");
        seed_bound_layout(&hub, "c1");
        let mut events = hub.tab_events.subscribe();

        dispatch_all(&hub, extract_of("t1", &["p1"])).await;
        let survived = take_tab_events(&mut events);
        let [TabEvent::Updated(new_tab), TabEvent::Updated(source)] = survived.as_slice() else {
            unreachable!("expected the new tab, then its source: {survived:?}");
        };
        assert_eq!(pane_ids(new_tab), ["p1"]);
        assert_eq!(source.id, "t1");
        assert_eq!(pane_ids(source), ["p2"]);

        dispatch_all(&hub, extract_of("t2", &["p3", "p4"])).await;
        let emptied = take_tab_events(&mut events);
        let [TabEvent::Updated(new_tab), TabEvent::Removed(gone)] = emptied.as_slice() else {
            unreachable!("expected the new tab, then its emptied source's removal: {emptied:?}");
        };
        assert_eq!(pane_ids(new_tab), ["p3", "p4"]);
        assert_eq!(gone, "t2");
    }

    #[tokio::test]
    async fn a_swap_of_a_pane_with_itself_is_a_silent_no_op() {
        let (hub, _scratch) = test_hub("swap-self");
        seed_bound_layout(&hub, "c1");
        let before = hub.state.client_layout("c1");
        let mut events = hub.tab_events.subscribe();

        let replies = dispatch_all(&hub, swap_of(("t1", "p1"), ("t1", "p1"), None)).await;
        assert!(replies.is_empty(), "{replies:?}");
        assert!(
            take_tab_events(&mut events).is_empty(),
            "a swap with itself broadcasts nothing"
        );
        assert_eq!(hub.state.client_layout("c1"), before);
    }

    #[tokio::test]
    async fn a_refused_reorder_tabs_echoes_its_request_id() {
        let (hub, _scratch) = test_hub("reorder-rid");
        seed_bound_layout(&hub, "c1");
        let before = hub.state.client_layout("c1");
        let msg = dispatch_one(
            &hub,
            ClientMessage::ReorderTabs {
                ordered_ids: vec!["t2".to_string()],
                request_id: Some("o1".to_string()),
            },
        )
        .await;
        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, request_id: Some(id), .. }
                    if id == "o1" && message.contains("reorder set mismatch")
            ),
            "{msg:?}"
        );
        assert_eq!(hub.state.client_layout("c1"), before);
    }

    #[tokio::test]
    async fn an_id_less_reorder_failure_still_answers_without_one() {
        let (hub, _scratch) = test_hub("reorder-no-rid");
        seed_bound_layout(&hub, "c1");
        let msg = dispatch_one(
            &hub,
            ClientMessage::ReorderTabs {
                ordered_ids: vec!["t2".to_string()],
                request_id: None,
            },
        )
        .await;
        assert!(
            matches!(
                &msg,
                DaemonMessage::Error { message, request_id: None, .. }
                    if message.contains("reorder set mismatch")
            ),
            "{msg:?}"
        );
    }

    #[tokio::test]
    async fn reorder_tabs_success_still_broadcasts_tabs_reordered() {
        let (hub, _scratch) = test_hub("reorder-ok");
        seed_bound_layout(&hub, "c1");
        let mut events = hub.tab_events.subscribe();
        let reversed = vec!["t2".to_string(), "t1".to_string()];

        let replies = dispatch_all(
            &hub,
            ClientMessage::ReorderTabs {
                ordered_ids: reversed.clone(),
                request_id: Some("o2".to_string()),
            },
        )
        .await;
        assert!(
            replies.is_empty(),
            "a reorder answers nothing on success: {replies:?}"
        );

        let events = take_tab_events(&mut events);
        assert!(
            matches!(events.as_slice(), [TabEvent::Reordered(ids)] if ids == &reversed),
            "{events:?}"
        );
        let ids: Vec<String> = hub
            .state
            .client_layout("c1")
            .into_iter()
            .map(|tab| tab.id)
            .collect();
        assert_eq!(ids, reversed);
    }

    mod untouched_layout {
        use super::*;
        use protocol::{GridNode, RearrangeLayout, SplitDirection};

        /// Dispatch `msg` as client `c1`, failing when the dispatch errors.
        async fn dispatch_ok(hub: &Hub, msg: ClientMessage) {
            let (out_tx, _out_rx) = mpsc::unbounded_channel();
            let (file_tx, _file_rx) = mpsc::channel(1);
            let pty_lane: Arc<PtyLane> = Arc::default();
            let fetches: FetchRegistry = Arc::new(AsyncMutex::new(HashMap::new()));
            let local = AuthKind::Local;
            let ctx = ConnCtx {
                out_tx: &out_tx,
                file_tx: &file_tx,
                pty_lane: &pty_lane,
                fetches: &fetches,
                tails: &Arc::default(),
                client_id: "c1",
                client_name: None,
                connection: 1,
                auth: &local,
            };
            dispatch(hub, msg, &ctx).await.expect("dispatch succeeds");
        }

        fn rearrange(layout: RearrangeLayout) -> ClientMessage {
            ClientMessage::RearrangeTab {
                tab_id: "t1".to_string(),
                layout,
            }
        }

        fn only_tab(hub: &Hub, client_id: &str) -> TabEntry {
            let tabs = hub.state.client_layout(client_id);
            assert_eq!(tabs.len(), 1, "{tabs:?}");
            tabs.into_iter().next().expect("one tab")
        }

        /// Panes `p1`..`p4`, `p1` bound to `doomed` and the rest to their own
        /// sessions.
        fn four_panes() -> Vec<crate::tabs::PaneRef> {
            vec![
                crate::server::test_support::local_pane("p1", Some("doomed")),
                crate::server::test_support::local_pane("p2", Some("s2")),
                crate::server::test_support::local_pane("p3", Some("s3")),
                crate::server::test_support::local_pane("p4", Some("s4")),
            ]
        }

        fn seed_four_panes(hub: &Hub, client_id: &str, picked: Option<RearrangeLayout>) {
            let grid =
                crate::tabs::build_balanced(&four_panes(), protocol::SplitDirection::Horizontal)
                    .expect("four panes build a grid");
            hub.state
                .mutate_client_layout(client_id, |tabs| {
                    tabs.push(TabEntry {
                        id: "t1".to_string(),
                        name: "Tab".to_string(),
                        content: TabContent::Grid { grid },
                        created_at: Utc::now(),
                        picked_layout: picked,
                    });
                })
                .expect("seed the client layout");
        }

        #[tokio::test]
        async fn rearrange_tab_sets_the_untouched_flag() {
            let (hub, _scratch) = test_hub("pick-rearrange");
            seed_two_pane_layout(&hub, "c1");
            dispatch_ok(&hub, rearrange(RearrangeLayout::Vertical)).await;
            assert_eq!(
                only_tab(&hub, "c1").picked_layout,
                Some(RearrangeLayout::Vertical)
            );
        }

        #[tokio::test]
        async fn set_pane_ratio_message_clears_the_flag() {
            let (hub, _scratch) = test_hub("pick-ratio");
            seed_two_pane_layout(&hub, "c1");
            dispatch_ok(&hub, rearrange(RearrangeLayout::Horizontal)).await;
            dispatch_ok(
                &hub,
                ClientMessage::SetPaneRatio {
                    tab_id: "t1".to_string(),
                    split_path: Vec::new(),
                    ratio: 0.7,
                },
            )
            .await;
            assert_eq!(only_tab(&hub, "c1").picked_layout, None);
        }

        #[tokio::test]
        async fn a_split_that_sets_touch_splits_its_own_pane_and_ends_the_pick() {
            let (hub, _scratch) = test_hub("pick-split-touch");
            seed_two_pane_layout(&hub, "c1");
            dispatch_ok(&hub, rearrange(RearrangeLayout::Horizontal)).await;
            let split = serde_json::from_value(serde_json::json!({
                "type": "split_pane", "tab_id": "t1", "pane_id": "p1",
                "direction": "vertical", "place": "second", "new_session_id": null,
                "touch": true,
            }))
            .expect("a split request");
            dispatch_ok(&hub, split).await;
            let tab = only_tab(&hub, "c1");
            assert_eq!(tab.picked_layout, None, "the tab stops following its pick");
            assert!(
                matches!(tab.grid().expect("a grid tab"),
                    GridNode::Split { direction: SplitDirection::Horizontal, first, second, .. }
                        if matches!(**first, GridNode::Split { direction: SplitDirection::Vertical, .. })
                            && matches!(&**second, GridNode::Pane { pane_id, .. } if pane_id == "p2")),
                "p1's column splits and p2 keeps its own: {:?}",
                tab.grid()
            );
        }

        #[test]
        fn session_removal_rebuilds_each_clients_untouched_tab_independently() {
            let (hub, _scratch) = test_hub("pick-session-removal");
            seed_four_panes(&hub, "c1", Some(RearrangeLayout::Horizontal));
            seed_four_panes(&hub, "c2", None);

            close_session_panes(&hub, "doomed");

            let survivors = &four_panes()[1..];
            let picked = only_tab(&hub, "c1");
            assert_eq!(
                picked.grid(),
                crate::tabs::build_balanced(survivors, protocol::SplitDirection::Horizontal)
                    .as_ref(),
                "the untouched tab is rebuilt evenly"
            );
            assert_eq!(picked.picked_layout, Some(RearrangeLayout::Horizontal));
            let touched = only_tab(&hub, "c2");
            let collapsed = GridNode::Split {
                direction: SplitDirection::Horizontal,
                ratio: 0.5,
                first: Box::new(GridNode::Pane {
                    pane_id: "p2".to_string(),
                    session_id: Some("s2".to_string()),
                    host: None,
                    follow: None,
                }),
                second: Box::new(GridNode::Split {
                    direction: SplitDirection::Horizontal,
                    ratio: 0.5,
                    first: Box::new(GridNode::Pane {
                        pane_id: "p3".to_string(),
                        session_id: Some("s3".to_string()),
                        host: None,
                        follow: None,
                    }),
                    second: Box::new(GridNode::Pane {
                        pane_id: "p4".to_string(),
                        session_id: Some("s4".to_string()),
                        host: None,
                        follow: None,
                    }),
                }),
            };
            assert_eq!(
                touched.grid(),
                Some(&collapsed),
                "the touched tab keeps the sizes it had: closing p1 folds its split into p2"
            );
            assert_eq!(touched.picked_layout, None);
            assert_eq!(
                crate::tabs::collect_panes(touched.grid().expect("grid")),
                survivors.to_vec()
            );
        }

        /// [`four_panes`] with `p1` showing session `doomed` of `ssh:devbox`.
        fn four_panes_one_foreign() -> Vec<crate::tabs::PaneRef> {
            let mut panes = four_panes();
            panes[0].host = Some("ssh:devbox".to_string());
            panes
        }

        fn seed_foreign_four_panes(hub: &Hub, client_id: &str, picked: Option<RearrangeLayout>) {
            let grid = crate::tabs::build_balanced(
                &four_panes_one_foreign(),
                protocol::SplitDirection::Horizontal,
            )
            .expect("four panes build a grid");
            hub.state
                .mutate_client_layout(client_id, |tabs| {
                    tabs.push(TabEntry {
                        id: "t1".to_string(),
                        name: "Tab".to_string(),
                        content: TabContent::Grid { grid },
                        created_at: Utc::now(),
                        picked_layout: picked,
                    });
                })
                .expect("seed the client layout");
        }

        fn forget_devbox() -> ClientMessage {
            forget_all_of("ssh:devbox")
        }

        /// Forget every pane of `host`, the unsaved-host sweep's request.
        fn forget_all_of(host: &str) -> ClientMessage {
            ClientMessage::ForgetHostSessions {
                host: host.to_string(),
                session_ids: Vec::new(),
                all: true,
                request_id: None,
            }
        }

        #[tokio::test]
        async fn forget_host_sessions_closes_only_the_requesters_panes() {
            let (hub, _scratch) = test_hub("pick-forget-host");
            seed_foreign_four_panes(&hub, "c1", Some(RearrangeLayout::Horizontal));
            seed_foreign_four_panes(&hub, "c2", None);
            let other_before = hub.state.client_layout("c2");
            let mut events = hub.tab_events.subscribe();

            dispatch_ok(&hub, forget_devbox()).await;

            let survivors = &four_panes()[1..];
            let picked = only_tab(&hub, "c1");
            assert_eq!(
                picked.grid(),
                crate::tabs::build_balanced(survivors, protocol::SplitDirection::Horizontal)
                    .as_ref(),
                "the requester's untouched tab is rebuilt evenly"
            );
            assert_eq!(picked.picked_layout, Some(RearrangeLayout::Horizontal));
            assert_eq!(
                hub.state.client_layout("c2"),
                other_before,
                "another client's layout keeps its pane of the same host key"
            );
            let scoped = super::scoped_tab_events(&mut events);
            assert!(
                matches!(
                    scoped.as_slice(),
                    [crate::server::ScopedTabEvent { client_id, event: TabEvent::Updated(tab) }]
                        if client_id == "c1" && tab.id == "t1"
                ),
                "one update, to the requester only: {scoped:?}"
            );

            dispatch_ok(&hub, forget_devbox()).await;
            let again = super::scoped_tab_events(&mut events);
            assert!(
                again.is_empty(),
                "forgetting again changes nothing: {again:?}"
            );
        }

        fn bind(
            host: &str,
            session_ids: &[&str],
            arrangement: protocol::HostArrangement,
        ) -> ClientMessage {
            ClientMessage::BindHostSessions {
                host: Some(host.to_string()),
                session_ids: session_ids.iter().map(|id| (*id).to_string()).collect(),
                arrangement,
                request_id: Some("b1".to_string()),
            }
        }

        fn sessions_of(tab: &TabEntry) -> Vec<Option<String>> {
            crate::tabs::collect_panes(tab.grid().expect("grid"))
                .into_iter()
                .map(|pane| pane.session_id)
                .collect()
        }

        #[tokio::test]
        async fn unbind_host_panes_emits_updates_and_removals_to_the_requester() {
            let (hub, _scratch) = test_hub("unbind-host-panes");
            seed_foreign_four_panes(&hub, "c1", None);
            hub.state
                .mutate_client_layout("c1", |tabs| {
                    tabs.push(super::seeded_tab("t2", &["q1"]));
                    let grid = tabs[1].grid_mut().expect("grid");
                    if let GridNode::Pane { host, .. } = grid {
                        *host = Some("ssh:devbox".to_string());
                    }
                })
                .expect("seed a devbox-only tab");
            seed_foreign_four_panes(&hub, "c2", None);
            let other_before = hub.state.client_layout("c2");
            let mut events = hub.tab_events.subscribe();

            dispatch_ok(
                &hub,
                ClientMessage::UnbindHostPanes {
                    host: Some("ssh:devbox".to_string()),
                    request_id: Some("u1".to_string()),
                },
            )
            .await;

            let tab = only_tab(&hub, "c1");
            assert_eq!(tab.id, "t1");
            assert_eq!(
                crate::tabs::collect_panes(tab.grid().expect("grid")),
                four_panes()[1..].to_vec(),
                "the devbox pane closed, the local panes stay"
            );
            assert_eq!(hub.state.client_layout("c2"), other_before);
            let scoped = super::scoped_tab_events(&mut events);
            assert!(
                matches!(
                    scoped.as_slice(),
                    [
                        crate::server::ScopedTabEvent { client_id: a, event: TabEvent::Updated(tab) },
                        crate::server::ScopedTabEvent { client_id: b, event: TabEvent::Removed(gone) },
                    ] if a == "c1" && tab.id == "t1" && b == "c1" && gone == "t2"
                ),
                "{scoped:?}"
            );
        }

        #[tokio::test]
        async fn bind_host_sessions_appends_auto_tabs() {
            let (hub, _scratch) = test_hub("bind-host-auto");
            seed_four_panes(&hub, "c1", None);
            let mut events = hub.tab_events.subscribe();
            let arrangement = protocol::HostArrangement::Auto {
                layout: RearrangeLayout::Grid {
                    cols: 0,
                    aspect: None,
                },
                max_per_tab: Some(2),
            };

            let sent =
                super::dispatch_all(&hub, bind("ssh:devbox", &["a", "b", "c"], arrangement)).await;

            assert!(sent.is_empty(), "{sent:?}");
            let tabs = hub.state.client_layout("c1");
            assert_eq!(tabs.len(), 3, "{tabs:?}");
            assert_eq!(tabs[0].id, "t1", "the new tabs go after the existing ones");
            assert_eq!(
                sessions_of(&tabs[1]),
                [Some("a".to_string()), Some("b".to_string())]
            );
            assert_eq!(sessions_of(&tabs[2]), [Some("c".to_string())]);
            let scoped = super::scoped_tab_events(&mut events);
            let updated: Vec<&str> = scoped
                .iter()
                .filter_map(|scoped| match &scoped.event {
                    TabEvent::Updated(tab) if scoped.client_id == "c1" => Some(tab.id.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(updated, [tabs[1].id.as_str(), tabs[2].id.as_str()]);
            assert_eq!(scoped.len(), 2, "{scoped:?}");
        }

        #[tokio::test]
        async fn bind_host_sessions_follows_the_hosts_tabs() {
            let (hub, _scratch) = test_hub("bind-host-follow");
            seed_four_panes(&hub, "c1", None);
            let mut events = hub.tab_events.subscribe();
            let mut host_tab = super::seeded_tab("Work", &["x", "y"]);
            host_tab.picked_layout = Some(RearrangeLayout::Horizontal);
            let arrangement = protocol::HostArrangement::Follow {
                tabs: vec![host_tab],
            };

            let sent =
                super::dispatch_all(&hub, bind("tailnet:box", &["s-x", "s-y"], arrangement)).await;

            assert!(sent.is_empty(), "{sent:?}");
            let tabs = hub.state.client_layout("c1");
            assert_eq!(tabs.len(), 2, "{tabs:?}");
            let copied = &tabs[1];
            assert_eq!(copied.name, "Work");
            assert_ne!(copied.id, "Work");
            assert_eq!(copied.picked_layout, Some(RearrangeLayout::Horizontal));
            let panes = crate::tabs::collect_panes(copied.grid().expect("grid"));
            assert!(
                panes
                    .iter()
                    .all(|pane| pane.host.as_deref() == Some("tailnet:box")),
                "{panes:?}"
            );
            assert_eq!(
                sessions_of(copied),
                [Some("s-x".to_string()), Some("s-y".to_string())]
            );
            let scoped = super::scoped_tab_events(&mut events);
            assert!(
                matches!(
                    scoped.as_slice(),
                    [crate::server::ScopedTabEvent { client_id, event: TabEvent::Updated(tab) }]
                        if client_id == "c1" && tab.id == copied.id
                ),
                "{scoped:?}"
            );
        }

        #[tokio::test]
        async fn an_unknown_arrangement_is_refused_with_its_request_id() {
            let (hub, _scratch) = test_hub("bind-host-unknown");
            seed_four_panes(&hub, "c1", None);
            let before = hub.state.client_layout("c1");
            let mut events = hub.tab_events.subscribe();

            let sent = super::dispatch_all(
                &hub,
                bind("ssh:devbox", &["a"], protocol::HostArrangement::Unknown),
            )
            .await;

            assert!(
                matches!(
                    sent.as_slice(),
                    [DaemonMessage::Error { message, request_id: Some(id), code: Some(code) }]
                        if message == "This daemon cannot build that arrangement."
                            && id == "b1"
                            && code == protocol::error_codes::UNSUPPORTED_MESSAGE
                ),
                "{sent:?}"
            );
            assert_eq!(hub.state.client_layout("c1"), before);
            assert!(super::scoped_tab_events(&mut events).is_empty());
        }

        #[tokio::test]
        #[expect(clippy::panic, reason = "a wrong reply fails the test loudly")]
        async fn list_host_layouts_lists_other_clients_non_empty_layouts() {
            let (hub, _scratch) = test_hub("list-host-layouts");
            let tab = || vec![super::seeded_tab("t", &["p"])];
            let set = |id: &str, name: Option<&str>, tabs: Vec<TabEntry>| {
                hub.state
                    .set_client_layout(id, name.map(str::to_owned), tabs)
                    .expect("seed a layout");
            };
            set("c3", None, tab());
            set("c2", Some("laptop"), tab());
            set("c4", Some("empty"), Vec::new());
            set(crate::state::LEGACY_CLIENT_ID, None, tab());
            set("c1", Some("me"), tab());
            let mut events = hub.tab_events.subscribe();

            let sent = super::dispatch_all(
                &hub,
                ClientMessage::ListHostLayouts {
                    request_id: Some("l1".to_string()),
                },
            )
            .await;

            let [
                DaemonMessage::HostLayouts {
                    host_name,
                    layouts,
                    request_id,
                },
            ] = sent.as_slice()
            else {
                panic!("one host layout list: {sent:?}");
            };
            assert_eq!(host_name, &sysinfo::System::host_name());
            assert_eq!(request_id.as_deref(), Some("l1"));
            let listed: Vec<(&str, Option<&str>, usize)> = layouts
                .iter()
                .map(|l| (l.client_id.as_str(), l.name.as_deref(), l.tabs.len()))
                .collect();
            assert_eq!(listed, [("c2", Some("laptop"), 1), ("c3", None, 1)]);
            assert!(
                super::scoped_tab_events(&mut events).is_empty(),
                "the list goes to this connection only"
            );
        }

        /// A client still at its first-connect layout chooser has no layout
        /// entry, and a sweep from it must not create one: that would skip the
        /// chooser on its next connect.
        #[tokio::test]
        async fn forget_from_a_client_without_a_layout_creates_none() {
            let (hub, _scratch) = test_hub("forget-no-layout");
            let mut events = hub.tab_events.subscribe();

            let sent = super::dispatch_as(&hub, "ghost", forget_devbox()).await;

            assert!(sent.is_empty(), "nothing to refuse: {sent:?}");
            assert!(
                !hub.state.has_client_layout("ghost"),
                "a sweep stores no layout for a client that has none"
            );
            let scoped = super::scoped_tab_events(&mut events);
            assert!(
                scoped.is_empty(),
                "nothing changed, nothing sent: {scoped:?}"
            );
        }

        /// No pane of the host: no write and no event, even with `state.json`
        /// unwritable — a refused write would answer `tab_refused`.
        #[tokio::test]
        async fn a_forget_that_matches_nothing_changes_nothing() {
            let (hub, _scratch) = test_hub("forget-no-match");
            seed_foreign_four_panes(&hub, "c1", None);
            let before = hub.state.client_layout("c1");
            block_state_writes(&hub);
            let mut events = hub.tab_events.subscribe();

            let sent = dispatch_all(&hub, forget_all_of("tailnet:elsewhere")).await;

            assert!(
                sent.is_empty(),
                "a miss writes nothing, so it cannot be refused: {sent:?}"
            );
            assert_eq!(
                hub.state.client_layout("c1"),
                before,
                "a miss changes no layout"
            );
            let scoped = super::scoped_tab_events(&mut events);
            assert!(scoped.is_empty(), "a miss sends nothing: {scoped:?}");
        }

        /// The panes of a tab where `old` means three different sessions:
        /// [`REBIND_HOST`]'s, this daemon's own and another host's.
        fn rebind_panes_fixture() -> Vec<crate::tabs::PaneRef> {
            let pane = |id: &str, session: &str, host: Option<&str>| crate::tabs::PaneRef {
                pane_id: id.to_string(),
                session_id: Some(session.to_string()),
                host: host.map(str::to_string),
                follow: None,
            };
            vec![
                pane("p1", "old", Some(REBIND_HOST)),
                pane("p2", "old", None),
                pane("p3", "old", Some("tailnet:other")),
                pane("p4", "kept", Some(REBIND_HOST)),
            ]
        }

        const REBIND_HOST: &str = "ssh:devbox";

        fn seed_rebind_panes(hub: &Hub, client_id: &str) {
            let grid = crate::tabs::build_balanced(
                &rebind_panes_fixture(),
                protocol::SplitDirection::Horizontal,
            )
            .expect("four panes build a grid");
            hub.state
                .mutate_client_layout(client_id, |tabs| {
                    tabs.push(TabEntry {
                        id: "t1".to_string(),
                        name: "Tab".to_string(),
                        content: TabContent::Grid { grid },
                        created_at: Utc::now(),
                        picked_layout: None,
                    });
                })
                .expect("seed the client layout");
        }

        fn rebind_old_to_new() -> ClientMessage {
            ClientMessage::RebindHostSessions {
                host: REBIND_HOST.to_string(),
                rebinds: vec![protocol::HostRebind {
                    old_id: "old".to_string(),
                    new_id: "new".to_string(),
                }],
                request_id: None,
            }
        }

        /// [`rebind_panes_fixture`] after the rebind of `old`: the host's own
        /// pane took the new session.
        fn rebound_panes() -> Vec<crate::tabs::PaneRef> {
            let mut panes = rebind_panes_fixture();
            panes[0].session_id = Some("new".to_string());
            panes
        }

        #[tokio::test]
        async fn rebind_host_sessions_changes_only_the_requesters_layout() {
            let (hub, _scratch) = test_hub("rebind-requester-only");
            seed_rebind_panes(&hub, "c1");
            seed_rebind_panes(&hub, "c2");
            seed_two_pane_layout(&hub, "c3");
            let other_before = hub.state.client_layout("c2");
            let local_before = hub.state.client_layout("c3");
            let mut events = hub.tab_events.subscribe();

            dispatch_ok(&hub, rebind_old_to_new()).await;

            assert_eq!(
                crate::tabs::collect_panes(only_tab(&hub, "c1").grid().expect("grid")),
                rebound_panes(),
                "the requester's panes took the rebind"
            );
            assert_eq!(
                hub.state.client_layout("c2"),
                other_before,
                "another client's layout keeps its panes of the same host key"
            );
            assert_eq!(
                hub.state.client_layout("c3"),
                local_before,
                "a client with no matching pane is untouched"
            );
            let scoped = super::scoped_tab_events(&mut events);
            assert!(
                matches!(
                    scoped.as_slice(),
                    [crate::server::ScopedTabEvent { client_id, event: TabEvent::Updated(tab) }]
                        if client_id == "c1" && tab.id == "t1"
                ),
                "one update, to the requester only: {scoped:?}"
            );
        }

        #[tokio::test]
        async fn rebind_host_sessions_matches_host_and_id() {
            let (hub, _scratch) = test_hub("rebind-host-and-id");
            seed_rebind_panes(&hub, "c1");

            dispatch_ok(&hub, rebind_old_to_new()).await;

            let panes = crate::tabs::collect_panes(only_tab(&hub, "c1").grid().expect("grid"));
            assert_eq!(
                panes[0].session_id.as_deref(),
                Some("new"),
                "the host's pane"
            );
            assert_eq!(panes[1], rebind_panes_fixture()[1], "the local pane stays");
            assert_eq!(panes[2], rebind_panes_fixture()[2], "another host's stays");
            assert_eq!(panes[3], rebind_panes_fixture()[3], "another session stays");
        }

        /// A resume's rebind is this daemon's own, so it spans every client's
        /// layout: each one that showed the old session now shows the new one.
        #[tokio::test]
        async fn a_resume_rebind_still_changes_every_layout() {
            let (hub, _scratch) = test_hub("resume-rebind-all");
            seed_rebind_panes(&hub, "c1");
            seed_rebind_panes(&hub, "c2");
            let mut events = hub.tab_events.subscribe();

            rebind_session_panes(&hub, "old", "resumed");

            let mut expected = rebind_panes_fixture();
            expected[1].session_id = Some("resumed".to_string());
            for cid in ["c1", "c2"] {
                assert_eq!(
                    crate::tabs::collect_panes(only_tab(&hub, cid).grid().expect("grid")),
                    expected,
                    "{cid}: a resume rebinds this PC's own pane everywhere"
                );
            }
            let scoped = super::scoped_tab_events(&mut events);
            assert_eq!(scoped.len(), 2, "one update per client: {scoped:?}");
            assert!(
                scoped.iter().all(
                    |scoped| matches!(&scoped.event, TabEvent::Updated(tab) if tab.id == "t1")
                ),
                "{scoped:?}"
            );
        }

        const REHOST_FROM: &str = "a";

        /// The only pane of tab `t1`, a pane of [`REHOST_FROM`] on `s1`.
        fn seed_rehost_pane(hub: &Hub, client_id: &str) {
            let grid = crate::tabs::build_balanced(
                &[crate::tabs::PaneRef {
                    pane_id: "p1".to_string(),
                    session_id: Some("s1".to_string()),
                    host: Some(REHOST_FROM.to_string()),
                    follow: None,
                }],
                protocol::SplitDirection::Horizontal,
            )
            .expect("one pane builds a grid");
            hub.state
                .mutate_client_layout(client_id, |tabs| {
                    tabs.push(TabEntry {
                        id: "t1".to_string(),
                        name: "Tab".to_string(),
                        content: TabContent::Grid { grid },
                        created_at: Utc::now(),
                        picked_layout: None,
                    });
                })
                .expect("seed the client layout");
        }

        fn rehost_message(from: &str, to: Option<&str>, request_id: Option<&str>) -> ClientMessage {
            ClientMessage::RehostPanes {
                from: from.to_string(),
                to: to.map(str::to_owned),
                session_ids: vec!["s1".to_string()],
                request_id: request_id.map(str::to_owned),
            }
        }

        #[tokio::test]
        async fn rehost_panes_moves_only_the_requesters_panes() {
            let (hub, _scratch) = test_hub("rehost-requester-only");
            seed_rehost_pane(&hub, "c1");
            seed_rehost_pane(&hub, "c2");
            let other_before = hub.state.client_layout("c2");
            let mut events = hub.tab_events.subscribe();

            dispatch_ok(&hub, rehost_message(REHOST_FROM, Some("c"), None)).await;

            let moved = crate::tabs::collect_panes(only_tab(&hub, "c1").grid().expect("grid"));
            assert_eq!(
                moved[0].host.as_deref(),
                Some("c"),
                "the requester's pane moved"
            );
            assert_eq!(
                hub.state.client_layout("c2"),
                other_before,
                "another client's layout is untouched"
            );
            let mut scoped = Vec::new();
            while let Ok(event) = events.try_recv() {
                scoped.push(event);
            }
            assert!(
                matches!(
                    scoped.as_slice(),
                    [crate::server::ScopedTabEvent { client_id, event: TabEvent::Updated(tab) }]
                        if client_id == "c1" && tab.id == "t1"
                ),
                "one update, to the requester only: {scoped:?}"
            );
        }

        #[tokio::test]
        async fn rehost_panes_with_no_match_sends_nothing() {
            let (hub, _scratch) = test_hub("rehost-no-match");
            seed_rehost_pane(&hub, "c1");
            let before = hub.state.client_layout("c1");
            let mut events = hub.tab_events.subscribe();

            let sent = dispatch_all(&hub, rehost_message("ghost", Some("c"), Some("r1"))).await;

            assert!(sent.is_empty(), "no match answers nothing: {sent:?}");
            assert_eq!(
                hub.state.client_layout("c1"),
                before,
                "no match changes nothing"
            );
            let updated = super::take_tab_events(&mut events);
            assert!(updated.is_empty(), "no match sends nothing: {updated:?}");
        }

        /// Make every later write of `state.json` fail.
        fn block_state_writes(hub: &Hub) {
            let file = &hub.dirs.state_file;
            if file.exists() {
                std::fs::remove_file(file).expect("remove state.json");
            }
            std::fs::create_dir(file).expect("put a folder at state.json");
        }

        #[tokio::test]
        #[expect(clippy::panic, reason = "a wrong reply fails the test loudly")]
        async fn a_failed_persist_still_emits_the_rebound_layouts() {
            let (hub, _scratch) = test_hub("rebind-failed-persist");
            seed_rebind_panes(&hub, "c1");
            block_state_writes(&hub);
            let mut events = hub.tab_events.subscribe();
            let request = ClientMessage::RebindHostSessions {
                host: REBIND_HOST.to_string(),
                rebinds: vec![protocol::HostRebind {
                    old_id: "old".to_string(),
                    new_id: "new".to_string(),
                }],
                request_id: Some("r1".to_string()),
            };

            let sent = dispatch_all(&hub, request).await;

            let updated = super::take_tab_events(&mut events);
            assert!(
                matches!(updated.as_slice(), [TabEvent::Updated(tab)] if tab.id == "t1"),
                "memory changed, so clients hear of it: {updated:?}"
            );
            let [
                DaemonMessage::Error {
                    request_id, code, ..
                },
            ] = sent.as_slice()
            else {
                panic!("expected one refusal, got {sent:?}");
            };
            assert_eq!(request_id.as_deref(), Some("r1"));
            assert_eq!(code.as_deref(), Some(protocol::error_codes::TAB_REFUSED));
            assert_eq!(
                crate::tabs::collect_panes(only_tab(&hub, "c1").grid().expect("grid")),
                rebound_panes()
            );
        }

        #[tokio::test]
        async fn a_second_rebind_finds_nothing_and_emits_nothing() {
            let (hub, _scratch) = test_hub("rebind-second");
            seed_rebind_panes(&hub, "c1");
            let mut events = hub.tab_events.subscribe();
            dispatch_ok(&hub, rebind_old_to_new()).await;
            assert_eq!(super::take_tab_events(&mut events).len(), 1);
            block_state_writes(&hub);

            let sent = dispatch_all(&hub, rebind_old_to_new()).await;

            assert!(
                sent.is_empty(),
                "a miss is a silent success and writes nothing: {sent:?}"
            );
            let again = super::take_tab_events(&mut events);
            assert!(again.is_empty(), "{again:?}");
            assert_eq!(
                crate::tabs::collect_panes(only_tab(&hub, "c1").grid().expect("grid")),
                rebound_panes()
            );
        }

        #[tokio::test]
        async fn flag_persists_across_state_reload() {
            let (hub, _scratch) = test_hub("pick-reload");
            seed_two_pane_layout(&hub, "c1");
            let fixed = RearrangeLayout::Grid {
                cols: 3,
                aspect: None,
            };
            dispatch_ok(&hub, rearrange(fixed)).await;
            let reloaded = AppState::load_or_default(&hub.dirs).expect("reload state");
            let tabs = reloaded.client_layout("c1");
            assert_eq!(tabs.first().and_then(|t| t.picked_layout), Some(fixed));

            // An automatic pick's aspect is part of the stored layout, so it
            // survives a reload too.
            let automatic = RearrangeLayout::Grid {
                cols: 0,
                aspect: Some(1.6),
            };
            dispatch_ok(&hub, rearrange(automatic)).await;
            let reloaded = AppState::load_or_default(&hub.dirs).expect("reload state");
            let tabs = reloaded.client_layout("c1");
            assert_eq!(tabs.first().and_then(|t| t.picked_layout), Some(automatic));
        }
    }
}
