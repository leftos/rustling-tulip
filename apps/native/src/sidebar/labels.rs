//! The text of the rows: labels, tooltips, sublines, runtime names and launch
//! summaries, with whether a session's agent is up or its terminal can attach
//! and which row is focused or hovered.

use protocol::{
    AgentDescriptor, CharRange, SessionChip, SessionMode, SessionSnapshot, SpawnConfig, SpawnTarget,
};

use super::order::{normalize_fs_path, path_leaf_name};
use crate::agent_options::{AgentOptions, descriptor_for};

/// One line naming a container's last launch: the agent and run mode, the
/// target, each field the launch set away from its default in the agent's
/// order (a choice's label, a typed value, a toggle's label), and the env
/// rows it carried. Parts that are absent are left out; no config,
/// no line.
#[must_use]
pub fn launch_summary(config: Option<&SpawnConfig>, agents: &[AgentDescriptor]) -> Option<String> {
    let config = config?;
    let mut parts: Vec<String> = agent_summary_label(config, agents).into_iter().collect();
    match config.mode {
        SessionMode::Interactive => parts.push("Interactive".to_owned()),
        SessionMode::Headless => parts.push("Headless".to_owned()),
        SessionMode::PlainShell => {}
    }
    parts.push(match &config.target {
        SpawnTarget::Single {
            branch_name,
            base_branch,
            use_worktree,
            ..
        }
        | SpawnTarget::Workspace {
            branch_name,
            base_branch,
            use_worktree,
            ..
        } => {
            if *use_worktree {
                format!(
                    "new worktree from {}",
                    base_branch.as_deref().unwrap_or(branch_name)
                )
            } else {
                branch_name.clone()
            }
        }
        SpawnTarget::Standalone { .. } => "standalone".to_owned(),
    });
    if config.mode != SessionMode::PlainShell
        && let Some(selection) = &config.agent
        && let Some(descriptor) = descriptor_for(agents, &selection.agent)
    {
        let options = AgentOptions::new(descriptor.clone(), Some(&selection.options));
        parts.extend(options.summary_fields());
    }
    if !config.extra_env.is_empty() {
        parts.push(format!("{} env", config.extra_env.len()));
    }
    parts.extend(args_summary(config.extra_args.len()));
    Some(parts.join(" · "))
}

/// A launch summary's count of the spawn's own extra arguments: `1 arg`,
/// `{n} args`; `None` without any.
fn args_summary(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 arg".to_owned()),
        n => Some(format!("{n} args")),
    }
}

/// The agent's name in a launch summary: a plain-shell config names the
/// shell, an agent session its descriptor's label, and a launch that names
/// no agent the default descriptor's. `None` only when nothing names it.
fn agent_summary_label(config: &SpawnConfig, agents: &[AgentDescriptor]) -> Option<String> {
    if config.mode == SessionMode::PlainShell {
        return Some("Shell".to_owned());
    }
    match &config.agent {
        Some(selection) => Some(descriptor_for(agents, &selection.agent).map_or_else(
            || selection.agent.0.clone(),
            |descriptor| descriptor.label.clone(),
        )),
        None => agents.first().map(|descriptor| descriptor.label.clone()),
    }
}

/// The ⋯ menu's bulk-resume row while two or more sessions are abandoned.
#[must_use]
pub fn resume_all_label(count: usize) -> Option<String> {
    (count >= 2).then(|| format!("Resume all abandoned ({count})"))
}

/// The container row drawn as hovered: the one under the pointer, while the
/// pointer is still in the window.
#[must_use]
pub fn shown_hovered_row(hovered: Option<&str>, window_hovered: bool) -> Option<&str> {
    hovered.filter(|_| window_hovered)
}

/// The key focused row navigation moves to: `delta` rows from `current`
/// among `keys`, clamped to the ends; with no current row, the first for a
/// forward move and the last for a backward one.
#[must_use]
pub fn move_row_focus(keys: &[String], current: Option<&str>, delta: isize) -> Option<String> {
    let last = keys.len().checked_sub(1)?.cast_signed();
    let index = match current.and_then(|key| keys.iter().position(|k| k == key)) {
        Some(index) => (index.cast_signed() + delta).clamp(0, last),
        None if delta < 0 => last,
        None => 0,
    };
    keys.get(index.cast_unsigned()).cloned()
}

/// The name a session shows: its user label, a plain shell's directory, a
/// meaningful terminal title, its label, its runtime (an agent's tag from
/// its descriptor in `agents`), then its id. A session whose agent has
/// ended back into its shell skips the title, which is then the shell's own.
pub fn display_label(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> String {
    let cwd_leaf = || {
        (s.mode == SessionMode::PlainShell)
            .then(|| non_empty(s.current_cwd.as_deref()))
            .flatten()
            .map(path_leaf_name)
    };
    let title = || {
        if agent_exited(s, agents) {
            return None;
        }
        session_title(s, agents).filter(|t| !is_noisy_shell_title(t))
    };
    non_empty(s.user_label.as_deref())
        .map(str::to_owned)
        .or_else(cwd_leaf)
        .or_else(|| title().map(str::to_owned))
        .or_else(|| non_empty(Some(&s.label)).map(str::to_owned))
        .or_else(|| runtime_label(s, agents))
        .unwrap_or_else(|| s.id.clone())
}

/// A session name's hover text: the name, then the daemon's label and the
/// terminal title where they say something else, then the working directory.
/// It is the pane header's title tip as well as part of a leaf's hover.
/// `agents` names an agent session's runtime, as [`display_label`] says.
pub fn label_tooltip(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> String {
    let display = display_label(s, agents);
    let mut lines = vec![display.clone()];
    if let Some(label) = non_empty(Some(&s.label)).filter(|l| *l != display) {
        lines.push(format!("Session: {label}"));
    }
    if let Some(title) = session_title(s, agents).filter(|t| *t != display) {
        lines.push(format!("Terminal title: {title}"));
    }
    if let Some(cwd) = non_empty(s.current_cwd.as_deref()) {
        lines.push(format!("Cwd: {cwd}"));
    }
    lines.join("\n")
}

/// The session's terminal title as its agent means it, trimmed: without a
/// leading title glyph from the agent's descriptor in `agents` and the
/// whitespace after it, and `None` when what is left is blank or only the
/// agent's placeholder. A session with no agent, or whose descriptor is not
/// at hand, keeps its title as it stands.
pub(crate) fn session_title<'a>(
    s: &'a SessionSnapshot,
    agents: &[AgentDescriptor],
) -> Option<&'a str> {
    let title = non_empty(s.terminal_title.as_deref())?;
    let Some(rules) = s
        .agent
        .as_ref()
        .and_then(|agent| descriptor_for(agents, agent))
        .map(|descriptor| &descriptor.title)
    else {
        return Some(title);
    };
    let name = strip_title_glyph(title, &rules.glyphs);
    (!name.is_empty() && rules.placeholder.as_deref() != Some(name)).then_some(name)
}

/// `title` without a leading glyph from `glyphs` and the whitespace after
/// it; a glyph with no whitespace after it, and not the whole title, stays.
fn strip_title_glyph<'a>(title: &'a str, glyphs: &[CharRange]) -> &'a str {
    let mut chars = title.chars();
    let Some(first) = chars.next() else {
        return title;
    };
    let rest = chars.as_str();
    let leads = glyphs.iter().any(|range| range.contains(first));
    if leads && (rest.is_empty() || rest.starts_with(char::is_whitespace)) {
        rest.trim_start()
    } else {
        title
    }
}

/// A leaf's hover text: [`label_tooltip`], then a line per agent chip, its
/// tip (else its text). Only the leaf carries them, since its pane header
/// already shows the chips saying the same.
pub fn leaf_tooltip(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> String {
    let mut text = label_tooltip(s, agents);
    for chip in &s.agent_chips {
        text.push('\n');
        text.push_str(chip_tip(chip));
    }
    text
}

/// What an agent chip says on hover: its tip, else its text.
pub fn chip_tip(chip: &SessionChip) -> &str {
    chip.tip.as_deref().unwrap_or(&chip.text)
}

/// The line under a leaf's label: a plain shell's folder with `home` shown
/// as `~`; a single repo's branch, as `repo:branch` when `with_repo`; every
/// member as `repo:branch`, joined by ` · `, for a workspace. A blank repo
/// name or branch is left out, and a member with both blank is skipped.
/// `None` when there is nothing to show.
pub fn subline(s: &SessionSnapshot, home: Option<&str>, with_repo: bool) -> Option<String> {
    if s.mode == SessionMode::PlainShell {
        return non_empty(s.current_cwd.as_deref()).map(|cwd| home_as_tilde(cwd, home));
    }
    let parts: Vec<String> = match s.members.as_slice() {
        [only] if !with_repo && s.workspace_id.is_none() => non_empty(Some(&only.branch))
            .map(str::to_owned)
            .into_iter()
            .collect(),
        members => members
            .iter()
            .filter_map(|m| repo_and_branch(&m.repo_name, &m.branch))
            .collect(),
    };
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// `repo:branch`, or whichever of the two is not blank; `None` when both are.
fn repo_and_branch(repo: &str, branch: &str) -> Option<String> {
    match (non_empty(Some(repo)), non_empty(Some(branch))) {
        (Some(repo), Some(branch)) => Some(format!("{repo}:{branch}")),
        (Some(part), None) | (None, Some(part)) => Some(part.to_owned()),
        (None, None) => None,
    }
}

/// `path` normalised, with a leading `home` folder written as `~`.
fn home_as_tilde(path: &str, home: Option<&str>) -> String {
    let path = normalize_fs_path(path);
    let Some(home) = home.map(normalize_fs_path).filter(|home| !home.is_empty()) else {
        return path;
    };
    let under_home = path.get(..home.len()).is_some_and(|head| {
        let rest = &path[home.len()..];
        head.eq_ignore_ascii_case(&home) && (rest.is_empty() || rest.starts_with(['\\', '/']))
    });
    if under_home {
        format!("~{}", &path[home.len()..])
    } else {
        path
    }
}

/// The runtime tag: the program the pane runs — the session's
/// `program_name` when the daemon knows one, else the agent's tag for an
/// agent session (its id when no descriptor is at hand) — and nothing for a
/// plain shell with no known program.
pub fn runtime_label(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> Option<String> {
    s.program_name
        .clone()
        .filter(|p| !p.is_empty())
        .or_else(|| {
            s.agent
                .as_ref()
                .filter(|_| s.mode != SessionMode::PlainShell)
                .map(|agent| {
                    descriptor_for(agents, agent)
                        .map_or_else(|| agent.0.clone(), |descriptor| descriptor.tag.clone())
                })
        })
}

/// The agent driving `s`, when it is the program up in the pane: the session
/// names one, its descriptor is at hand, and the runtime tag showing
/// (`runtime`) is the descriptor's own tag — not the shell's label that sits
/// on screen after a hosted agent ends. A spawn names the agent's tag from
/// the start, so an agent still being typed in counts as up.
#[must_use]
pub(crate) fn agent_up<'a>(
    s: &SessionSnapshot,
    runtime: Option<&str>,
    agents: &'a [AgentDescriptor],
) -> Option<&'a AgentDescriptor> {
    let descriptor = descriptor_for(agents, s.agent.as_ref()?)?;
    (runtime == Some(descriptor.tag.as_str())).then_some(descriptor)
}

/// Whether the agent that drove `s` has ended and left its shell in the
/// pane: the session is interactive and names an agent, the daemon reports a
/// program of its own there, and that program is not the agent's tag. A
/// session whose program the daemon does not know, or whose agent the
/// descriptor list does not hold, is not one.
pub(crate) fn agent_exited(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> bool {
    s.mode == SessionMode::Interactive
        && s.agent.is_some()
        && non_empty(s.program_name.as_deref()).is_some()
        && !agent_is_up(s, agents)
}

/// Whether `s`'s agent is the program up in its pane: the session names an
/// agent and, when the descriptor list `agents` holds it, the runtime tag
/// showing is the agent's own ([`agent_up`]). Ending needs evidence: an
/// agent the list does not hold, or an empty list, counts as up unless the
/// session is a plain shell. A session naming no agent is never up.
#[must_use]
pub fn agent_is_up(s: &SessionSnapshot, agents: &[AgentDescriptor]) -> bool {
    agent_up_given(s, runtime_label(s, agents).as_deref(), agents)
}

/// [`agent_is_up`] with the runtime tag (`runtime`) already worked out.
pub(super) fn agent_up_given(
    s: &SessionSnapshot,
    runtime: Option<&str>,
    agents: &[AgentDescriptor],
) -> bool {
    let Some(agent) = s.agent.as_ref() else {
        return false;
    };
    match descriptor_for(agents, agent) {
        Some(_) => agent_up(s, runtime, agents).is_some(),
        None => s.mode != SessionMode::PlainShell,
    }
}

/// Whether a leaf click may attach the terminal to the session: only
/// sessions with a PTY, stopped or errored ones included so their
/// scrollback can be read.
pub fn can_attach(s: &SessionSnapshot) -> bool {
    matches!(s.mode, SessionMode::Interactive | SessionMode::PlainShell)
}

pub(super) fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// A title that only names the shell executable says nothing about the
/// session.
fn is_noisy_shell_title(title: &str) -> bool {
    let normalized = title.trim().to_lowercase().replace('\\', "/");
    let basename = normalized.rsplit('/').next().unwrap_or(&normalized);
    matches!(
        basename,
        "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "bash.exe"
            | "sh.exe"
            | "bash"
            | "zsh"
            | "sh"
            | "pwsh"
    ) || matches!(
        normalized.as_str(),
        "windows powershell" | "administrator: windows powershell"
    )
}
