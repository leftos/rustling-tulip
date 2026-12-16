//! Leaf labels, tooltips, agent chips, runtime labels and icons.

use super::*;

#[test]
fn label_prefers_user_label() {
    let mut s = shell("id", Some("C:\\work\\proj"), SessionKind::Single);
    s.user_label = Some("  mine  ".to_owned());
    assert_eq!(display_label(&s, &[]), "mine");
}

#[test]
fn label_uses_cwd_leaf_for_plain_shell_only() {
    let mut s = shell("id", Some("C:\\work\\proj\\"), SessionKind::Single);
    s.terminal_title = Some("vim".to_owned());
    assert_eq!(display_label(&s, &[]), "proj");
    let mut agent = session("id");
    agent.current_cwd = Some("C:\\work\\proj".to_owned());
    assert_eq!(display_label(&agent, &[]), "id");
}

#[test]
fn label_uses_terminal_title_when_not_noisy() {
    let mut s = session("id");
    s.terminal_title = Some("Fixing the bug".to_owned());
    assert_eq!(display_label(&s, &[]), "Fixing the bug");
}

#[test]
fn label_skips_noisy_shell_titles() {
    for title in [
        "C:\\WINDOWS\\system32\\cmd.exe",
        "/usr/bin/bash",
        "pwsh",
        "Administrator: Windows PowerShell",
        "windows powershell",
        "zsh",
    ] {
        let mut s = session("id");
        s.label = "fallback".to_owned();
        s.terminal_title = Some(title.to_owned());
        assert_eq!(display_label(&s, &[]), "fallback", "title {title}");
    }
}

#[test]
fn label_falls_back_to_session_label() {
    let mut s = session("id");
    s.label = "repo · main".to_owned();
    assert_eq!(display_label(&s, &[]), "repo · main");
}

#[test]
fn label_falls_back_to_runtime_then_id() {
    let mut s = shell("id", None, SessionKind::Standalone);
    s.label = "   ".to_owned();
    s.program_name = Some("pwsh".to_owned());
    assert_eq!(display_label(&s, &[]), "pwsh");
    s.program_name = None;
    assert_eq!(display_label(&s, &[]), "id");
}

#[test]
fn display_label_falls_back_to_the_descriptor_tag() {
    let mut s = session("id");
    s.agent = Some(AgentId("test-agent".to_owned()));
    s.label = String::new();
    s.user_label = None;
    s.terminal_title = None;
    s.program_name = None;
    assert_eq!(
        display_label(&s, &[test_descriptor()]),
        "test",
        "the descriptor's tag, not the agent's id"
    );
    assert_eq!(label_tooltip(&s, &[test_descriptor()]), "test");
    assert_eq!(
        display_label(&s, &[]),
        "test-agent",
        "no descriptor at hand: the agent id"
    );
}

#[test]
fn tooltip_is_the_label_alone_when_nothing_differs() {
    assert_eq!(label_tooltip(&session("id"), &[]), "id");
}

#[test]
fn tooltip_names_the_session_label_when_it_differs() {
    let mut s = session("id");
    s.user_label = Some("mine".to_owned());
    s.label = "repo · main".to_owned();
    assert_eq!(label_tooltip(&s, &[]), "mine\nSession: repo · main");
}

#[test]
fn tooltip_names_the_terminal_title_when_it_differs() {
    let mut s = session("id");
    s.label = "repo · main".to_owned();
    s.terminal_title = Some("pwsh".to_owned());
    assert_eq!(label_tooltip(&s, &[]), "repo · main\nTerminal title: pwsh");
    s.terminal_title = Some("Building".to_owned());
    assert_eq!(
        label_tooltip(&s, &[]),
        "Building\nSession: repo · main",
        "a title that is the label is not repeated"
    );
}

#[test]
fn tooltip_ends_with_the_cwd() {
    let mut s = shell("id", Some("D:/src/app"), SessionKind::Standalone);
    s.terminal_title = Some("vim".to_owned());
    assert_eq!(
        label_tooltip(&s, &[]),
        "app\nSession: id\nTerminal title: vim\nCwd: D:/src/app"
    );
}

/// A Claude session labelled `repo · main` whose terminal title is `title`.
fn titled(title: &str) -> SessionSnapshot {
    let mut s = session("id");
    s.label = "repo · main".to_owned();
    s.terminal_title = Some(title.to_owned());
    s
}

#[test]
fn label_strips_the_agents_title_glyph() {
    let agents = [claude_descriptor()];
    for (title, name) in [
        ("◑ main.rs greet function", "main.rs greet function"),
        ("⠋ Fixing", "Fixing"),
        ("✳  Two spaces\tand a tab", "Two spaces\tand a tab"),
        ("  ◐\tLeading blanks  ", "Leading blanks"),
    ] {
        assert_eq!(
            display_label(&titled(title), &agents),
            name,
            "title {title:?}"
        );
    }
}

#[test]
fn label_strips_every_glyph_in_the_descriptor_ranges() {
    let descriptor = claude_descriptor();
    let ends = descriptor
        .title
        .glyphs
        .iter()
        .flat_map(|range| [range.first, range.last]);
    let agents = [descriptor.clone()];
    for glyph in ends.chain(['◐', '◒', '⡀']) {
        let title = format!("{glyph} Fixing");
        assert_eq!(
            display_label(&titled(&title), &agents),
            "Fixing",
            "title {title:?}"
        );
        assert_eq!(
            display_label(&titled(&glyph.to_string()), &agents),
            "repo · main",
            "a glyph alone names nothing: {glyph:?}"
        );
    }
}

#[test]
fn label_falls_through_when_the_title_is_only_the_placeholder() {
    let agents = [claude_descriptor()];
    for title in [
        "✳ Claude Code",
        "◐ Claude Code",
        "Claude Code",
        "  ✳   Claude Code  ",
    ] {
        assert_eq!(
            display_label(&titled(title), &agents),
            "repo · main",
            "title {title:?}"
        );
    }
    let mut unlabelled = titled("✳ Claude Code");
    unlabelled.label = String::new();
    assert_eq!(
        display_label(&unlabelled, &agents),
        "claude",
        "then the runtime tag"
    );
    for (title, name) in [
        ("✳ Claude Code rocks", "Claude Code rocks"),
        ("✳ claude code", "claude code"),
    ] {
        assert_eq!(
            display_label(&titled(title), &agents),
            name,
            "title {title:?}"
        );
    }
}

#[test]
fn label_keeps_a_glyph_lead_title_for_an_agent_without_title_rules() {
    let mut s = titled("✳ Claude Code");
    s.agent = Some(AgentId("test-agent".to_owned()));
    assert_eq!(display_label(&s, &[test_descriptor()]), "✳ Claude Code");
    let unknown = titled("◑ Fixing");
    assert_eq!(
        display_label(&unknown, &[]),
        "◑ Fixing",
        "no descriptor at hand"
    );
    let mut no_agent = titled("◑ Fixing");
    no_agent.agent = None;
    assert_eq!(display_label(&no_agent, &[claude_descriptor()]), "◑ Fixing");
}

#[test]
fn label_does_not_strip_a_glyph_without_the_following_space() {
    let agents = [claude_descriptor()];
    for title in ["✳x", "◑main.rs", "⠋-Fixing"] {
        assert_eq!(
            display_label(&titled(title), &agents),
            title,
            "title {title:?}"
        );
    }
}

#[test]
fn label_keeps_the_label_after_the_agent_exits_into_the_shell() {
    let agents = [claude_descriptor()];
    let mut s = session("id");
    s.label = "nu-hosted".to_owned();
    s.terminal_title = Some("C:\\Program Files\\nu\\nu.exe".to_owned());
    s.program_name = Some("nu".to_owned());
    assert_eq!(
        display_label(&s, &agents),
        "nu-hosted",
        "the title is the shell's own once the agent is gone"
    );
    assert_eq!(
        label_tooltip(&s, &agents),
        "nu-hosted\nTerminal title: C:\\Program Files\\nu\\nu.exe",
        "the hover still lists the title"
    );
    s.program_name = Some(agents[0].tag.clone());
    assert_eq!(
        display_label(&s, &agents),
        "C:\\Program Files\\nu\\nu.exe",
        "while the agent is up its title still names the session"
    );
}

#[test]
fn a_leaf_knows_whether_its_agent_is_up() {
    let agents = [claude_descriptor()];
    let mut s = session("id");
    let listed = leaf(&s, &HashSet::new(), &HashSet::new(), false, &agents);
    assert!(listed.agent_up, "no known program: the agent is up");
    s.program_name = Some("nu".to_owned());
    let listed = leaf(&s, &HashSet::new(), &HashSet::new(), false, &agents);
    assert!(!listed.agent_up, "the shell around the agent is up");
}

#[test]
fn a_user_named_shell_reads_its_label_in_the_row_and_the_group() {
    let mut login = shell("run-7", Some("C:\\login\\run-7"), SessionKind::Standalone);
    login.user_label = Some("Log in a new account".to_owned());
    assert_eq!(display_label(&login, &[]), "Log in a new account");
    let tree = Fixture::new(vec![], vec![], vec![login]).build();
    let group = tree.first().expect("the shell's group");
    assert_eq!(group.kind, ContainerKind::Shell);
    assert_eq!(group.name, "Log in a new account", "the group header");
    assert_eq!(group.leaves[0].label, "Log in a new account", "the row");
}

#[test]
fn tooltip_leaves_out_a_placeholder_title() {
    let agents = [claude_descriptor()];
    assert_eq!(
        label_tooltip(&titled("✳ Claude Code"), &agents),
        "repo · main"
    );
    assert_eq!(
        label_tooltip(&titled("◑ Fixing"), &agents),
        "Fixing\nSession: repo · main",
        "the stripped title is the name, so it is not repeated"
    );
    let mut named = titled("◑ Fixing");
    named.user_label = Some("mine".to_owned());
    assert_eq!(
        label_tooltip(&named, &agents),
        "mine\nSession: repo · main\nTerminal title: Fixing"
    );
}

/// The chip the daemon evaluates for a `DeepSeek` Claude session.
fn deepseek_chip() -> SessionChip {
    SessionChip {
        text: "DeepSeek".to_owned(),
        tip: Some("Runs on DeepSeek".to_owned()),
    }
}

#[test]
fn a_leaf_shows_the_snapshots_agent_chips() {
    let mut s = session("id");
    s.agent_chips = vec![deepseek_chip()];
    let listed = leaf(&s, &HashSet::new(), &HashSet::new(), false, &[]);
    assert_eq!(listed.chips, [deepseek_chip()]);
    assert_eq!(listed.tooltip, "id\nRuns on DeepSeek");
    assert_eq!(
        label_tooltip(&s, &[]),
        "id",
        "the pane header says it in its chip, not in the title tip"
    );

    let sh = shell("sh", Some("D:/src/app"), SessionKind::Standalone);
    let listed = leaf(&sh, &HashSet::new(), &HashSet::new(), false, &[]);
    assert_eq!(listed.chips, [], "a shell shows none");
}

#[test]
fn an_anthropic_claude_leaf_has_no_provider() {
    let s = session("id");
    assert_eq!(s.agent_chips, []);
    let listed = leaf(&s, &HashSet::new(), &HashSet::new(), false, &[]);
    assert_eq!(listed.chips, []);
    assert_eq!(listed.tooltip, "id", "no line is added");
    assert_eq!(leaf_tooltip(&s, &[]), label_tooltip(&s, &[]));
}

#[test]
fn a_chip_without_a_tip_hovers_as_its_text() {
    let mut s = session("id");
    s.agent_chips = vec![SessionChip {
        text: "mistral".to_owned(),
        tip: None,
    }];
    let listed = leaf(&s, &HashSet::new(), &HashSet::new(), false, &[]);
    assert_eq!(listed.tooltip, "id\nmistral");
}

#[test]
fn only_pty_sessions_can_attach() {
    assert!(can_attach(&session("interactive")));
    assert!(can_attach(&shell("shell", None, SessionKind::Standalone)));
    let mut headless = session("headless");
    headless.mode = SessionMode::Headless;
    assert!(!can_attach(&headless));
    let mut stopped = session("stopped");
    stopped.status = SessionStatus::Stopped;
    assert!(can_attach(&stopped));
}

#[test]
fn runtime_tag_is_agent_or_program() {
    let mut agent = session("a");
    agent.agent = Some(protocol::AgentId("claude".to_owned()));
    agent.program_name = Some("node".to_owned());
    assert_eq!(runtime_label(&agent, &[]).as_deref(), Some("node"));
    let mut sh = shell("s", None, SessionKind::Standalone);
    assert_eq!(runtime_label(&sh, &[]), None);
    sh.program_name = Some("pwsh".to_owned());
    assert_eq!(runtime_label(&sh, &[]).as_deref(), Some("pwsh"));
}

#[test]
fn runtime_label_follows_program_name_for_an_agent_session() {
    let mut agent = session("a");
    agent.agent = Some(protocol::AgentId("claude".to_owned()));
    agent.program_name = Some("pwsh".to_owned());
    assert_eq!(
        runtime_label(&agent, &[claude_descriptor()]).as_deref(),
        Some("pwsh"),
        "the shell Claude left behind"
    );
    agent.program_name = None;
    assert_eq!(
        runtime_label(&agent, &[claude_descriptor()]).as_deref(),
        Some("claude"),
        "no known program: the agent"
    );
    let mut sh = shell("s", None, SessionKind::Standalone);
    sh.program_name = Some("pwsh".to_owned());
    assert_eq!(runtime_label(&sh, &[]).as_deref(), Some("pwsh"));
    let programless = shell("s2", None, SessionKind::Standalone);
    assert_eq!(
        runtime_label(&programless, &[]),
        None,
        "a shell with no program"
    );
}

#[test]
fn runtime_label_falls_back_to_the_descriptor_tag() {
    let mut agent = session("a");
    agent.agent = Some(AgentId("test-agent".to_owned()));
    assert_eq!(
        runtime_label(&agent, &[test_descriptor()]).as_deref(),
        Some("test"),
        "the descriptor's tag names the runtime"
    );
    assert_eq!(
        runtime_label(&agent, &[]).as_deref(),
        Some("test-agent"),
        "no descriptor at hand: the agent id"
    );
}

#[test]
fn icon_follows_the_agent_only_while_it_is_up() {
    const SVG: &str = "<svg viewBox=\"0 0 16 16\"></svg>";
    let mut agent = session("a");
    agent.agent = Some(AgentId("test-agent".to_owned()));
    let mut iconed = test_descriptor();
    iconed.icon = Some(SVG.to_owned());
    let agents = [iconed];
    let listed = leaf(&agent, &HashSet::new(), &HashSet::new(), false, &agents);
    assert_eq!(listed.runtime.as_deref(), Some("test"), "the tag names it");
    assert_eq!(
        listed.icon,
        Some(RuntimeIcon::Agent(SVG.into())),
        "the agent up wears its descriptor's icon"
    );
    agent.program_name = Some("pwsh".to_owned());
    let listed = leaf(&agent, &HashSet::new(), &HashSet::new(), false, &agents);
    assert_eq!(listed.runtime.as_deref(), Some("pwsh"));
    assert_eq!(
        listed.icon,
        Some(RuntimeIcon::Pwsh),
        "the shell around the agent wears the shell's icon"
    );
}
