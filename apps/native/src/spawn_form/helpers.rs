//! The dialog's free functions: the target it first opens on, the controls of
//! an agent option, branch labels, and sizes and ages as text.

use protocol::{SessionMode, SessionSnapshot, SpawnConfig};

use super::{Control, HostInputs, TabChoices, Target, host_in, online_host_in};
use crate::agent_options::{FieldEditor, FieldView};
use crate::spawns::OpenIn;
use crate::target::HostKey;

/// The dialog's first target: the `preselected` target while its host is
/// online and still registers it, else the focused session's repo or
/// workspace on the focused pane's own host, else This PC's first
/// workspace, else its first repo, else the first target of the other hosts
/// in order.
pub(crate) fn initial_target(
    preselected: Option<&Target>,
    focused: Option<(&HostKey, &SessionSnapshot)>,
    hosts: &[HostInputs],
) -> Option<Target> {
    let registered = preselected.filter(|target| {
        online_host_in(hosts, target.host()).is_some_and(|inputs| match target {
            Target::Repo { id, .. } => inputs.repos.iter().any(|r| &r.id == id),
            Target::Workspace { id, .. } => inputs.workspaces.iter().any(|w| &w.id == id),
        })
    });
    if let Some(target) = registered {
        return Some(target.clone());
    }
    let from_session = focused.and_then(|(host, session)| {
        let inputs = online_host_in(hosts, host)?;
        if let Some(id) = session
            .workspace_id
            .as_deref()
            .filter(|id| inputs.workspaces.iter().any(|w| w.id == *id))
        {
            return Some(Target::workspace(host, id));
        }
        let repo_id = &session.members.first()?.repo_id;
        let registered = inputs.repos.iter().any(|r| &r.id == repo_id);
        registered.then(|| Target::repo(host, repo_id))
    });
    from_session
        .or_else(|| host_in(hosts, &HostKey::Local).and_then(HostInputs::first_target))
        .or_else(|| hosts.iter().find_map(HostInputs::first_target))
}

/// `field`'s controls in Tab order: each choice, the toggle, or the text
/// field and its suggestions; none for a kind this client does not know.
pub(super) fn controls_of(field: &FieldView) -> Vec<Control> {
    match &field.editor {
        FieldEditor::Toggle => vec![Control::FieldToggle(field.id.clone())],
        FieldEditor::Choice { choices, .. } => choices
            .iter()
            .map(|choice| Control::FieldChoice {
                field: field.id.clone(),
                choice: choice.selector.clone(),
            })
            .collect(),
        FieldEditor::Text { .. } => vec![Control::FieldText(field.id.clone())],
        FieldEditor::Model { suggestions, .. } => [Control::FieldText(field.id.clone())]
            .into_iter()
            .chain(suggestions.iter().map(|value| Control::FieldSuggestion {
                field: field.id.clone(),
                value: value.clone(),
            }))
            .collect(),
        FieldEditor::Unknown => Vec::new(),
    }
}

pub(super) fn is_plain_shell(config: Option<&SpawnConfig>) -> bool {
    config.is_some_and(|c| c.mode == SessionMode::PlainShell)
}

/// Where a spawn asked for the current tab opens: the tab on screen when it
/// can hold panes, else a tab of its own.
pub(crate) fn current_tab_open_in(tabs: &TabChoices) -> OpenIn {
    match &tabs.current {
        Some(current) => OpenIn::CurrentTab(current.id.clone()),
        None => OpenIn::NewTab,
    }
}

/// `origin/<default>` when the remote carries the local default (another
/// remote's copy when only that one does), else the local default.
pub(crate) fn prefer_remote_base(local_default: &str, remote_branches: &[String]) -> String {
    let candidates: Vec<&String> = remote_branches
        .iter()
        .filter(|r| r.split_once('/').map_or(r.as_str(), |(_, rest)| rest) == local_default)
        .collect();
    candidates
        .iter()
        .find(|r| r.starts_with("origin/"))
        .or_else(|| candidates.first())
        .map_or_else(|| local_default.to_owned(), |r| (*r).clone())
}

/// A label for a worktree whose branch is unknown: the group directory
/// without its `wt.` prefix, else the directory's name.
pub(super) fn branch_from_worktree_path(path: &str) -> String {
    let leaf = path
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .unwrap_or_default();
    match leaf.strip_prefix("wt.") {
        Some(rest) => rest.to_owned(),
        None if leaf.is_empty() => "worktree".to_owned(),
        None => leaf.to_owned(),
    }
}

/// Branch label for an unnamed worktree in one of the daemon's groups: the
/// nearest `wt.<branch>` folder at or above `group_path` (a group folder is
/// `wt.<branch>/<name>`, or `wt.<branch>` itself in older layouts), else
/// the same label as [`branch_from_worktree_path`].
pub(super) fn branch_from_group_path(group_path: &str) -> String {
    group_path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .rev()
        .find_map(|part| part.strip_prefix("wt."))
        .map_or_else(|| branch_from_worktree_path(group_path), str::to_owned)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a size shown to one decimal place"
)]
pub(crate) fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 {
        return format!("{kb:.1} KB");
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format!("{mb:.1} MB");
    }
    format!("{:.2} GB", mb / 1024.0)
}

pub(crate) fn human_relative_time(now_unix: i64, then_unix: i64) -> String {
    let delta = now_unix - then_unix;
    if delta < 60 {
        "just now".to_owned()
    } else if delta < 3600 {
        format!("{}m ago", delta / 60)
    } else if delta < 86400 {
        format!("{}h ago", delta / 3600)
    } else {
        format!("{}d ago", delta / 86400)
    }
}
