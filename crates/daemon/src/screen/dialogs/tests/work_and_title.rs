//! Tests of the work count and the session-name title on captured screens.

use agent_api::{ScreenWork, ViewReading};

use super::support::view_of;
use crate::screen::dialogs::{read_view, read_work};
use crate::screen::fixture_screen::screen_from;

/// A shell whose agent has ended: its last answer, then the shell's own
/// prompt and no prompt box. No capture ends this way.
const SHELL_PROMPT: &str = "● All tests pass.\n\nPS C:\\work> exit\n\nPS C:\\work> \n";

/// The work count of a capture by Claude's plugin.
fn work_of(text: &str) -> Option<ScreenWork> {
    read_work(&agent_registry::default_agent(), &screen_from(text))
}

#[test]
fn every_fixture_reads_its_work() {
    let work = |subagents, shells| Some(ScreenWork { subagents, shells });
    let cases: Vec<(&str, &str, Option<ScreenWork>)> = vec![
        (
            "v71",
            include_str!("../../fixtures/v71-agents-running.txt"),
            work(2, 1),
        ),
        (
            "v2302-working-agents-panel",
            include_str!("../../fixtures/claude--v2302-working-agents-panel--w119.txt"),
            work(2, 0),
        ),
        (
            "v160",
            include_str!("../../fixtures/v160-main-agents-panel.txt"),
            work(1, 1),
        ),
        (
            "idle-background-shell",
            include_str!("../../fixtures/claude--idle-background-shell.txt"),
            work(0, 1),
        ),
        (
            "v2301-done-shell-running",
            include_str!("../../fixtures/claude--v2301-done-shell-running--w100.txt"),
            work(0, 1),
        ),
        (
            "v173",
            include_str!("../../fixtures/v173-agent-view-main-reading.txt"),
            work(1, 0),
        ),
        (
            "v191",
            include_str!("../../fixtures/v191-agent-view-box-keys-shell-pill.txt"),
            work(2, 1),
        ),
        (
            "v161",
            include_str!("../../fixtures/v161-agent-view-panel-focus.txt"),
            None,
        ),
        (
            "v192",
            include_str!("../../fixtures/v192-agent-view-ask-with-chat-about-this.txt"),
            None,
        ),
        (
            "synthesized-file-panel-working",
            include_str!("../../fixtures/claude--synthesized-file-panel-working.txt"),
            work(2, 1),
        ),
        ("shell-prompt", SHELL_PROMPT, work(0, 0)),
        (
            "v2358-agents-panel-w59-synthesized",
            include_str!("../../fixtures/v2358-agents-panel-w59-synthesized.txt"),
            work(5, 0),
        ),
        (
            "v2318-subagent-running-w40",
            include_str!("../../fixtures/v2318-subagent-running-w40.txt"),
            work(1, 0),
        ),
    ];
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(name, text, expected)| {
            let read = work_of(text);
            (read != *expected).then(|| format!("{name}: read {read:?}, expected {expected:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "captures read the wrong work:\n{}",
        wrong.join("\n")
    );
}

/// A named session's permission dialog on Claude Code 2.1.319, which
/// draws the session's name in a rule under it.
pub(super) const V2319: &str = include_str!("../../fixtures/v2319-edit-perm-session-rule.txt");

/// The title the session V2319 is of shows: its name after the idle
/// glyph.
pub(super) const V2319_TITLE: &str = "✳ append-bye-hello-txt";

/// The view reading of a capture whose terminal shows `title`.
pub(super) fn titled_view_of(text: &str, title: &str) -> ViewReading {
    let mut screen = screen_from(text);
    screen.feed(format!("\x1b]0;{title}\x07").as_bytes());
    read_view(&agent_registry::default_agent(), &screen).expect("Claude's plugin reads views")
}

#[test]
fn the_sessions_own_name_is_no_agent_in_view() {
    assert_eq!(
        titled_view_of(V2319, V2319_TITLE).agent_in_view,
        None,
        "the rule under the dialog names the session the title names"
    );
}

#[test]
fn a_seeded_title_names_the_session_on_a_reattached_screen() {
    let screen = screen_from(V2319);
    screen.seed_title(Some(V2319_TITLE));
    assert_eq!(
        read_view(&agent_registry::default_agent(), &screen)
            .expect("Claude's plugin reads views")
            .agent_in_view,
        None,
        "the rule under the dialog names the session the seeded title names"
    );
}

#[test]
fn with_no_title_the_rules_name_stays() {
    assert_eq!(
        view_of(V2319).agent_in_view.as_deref(),
        Some("append-bye-hello-txt"),
        "no title, no filter"
    );
}

#[test]
fn a_title_naming_another_session_keeps_the_agent_in_view() {
    let cases = [
        (
            "v167",
            include_str!("../../fixtures/v167-agent-view-ask.txt"),
            "Agent C timed Python wait",
        ),
        (
            "v192",
            include_str!("../../fixtures/v192-agent-view-ask-with-chat-about-this.txt"),
            "Sleeper B",
        ),
    ];
    for (name, text, agent) in cases {
        assert_eq!(
            titled_view_of(text, "✳ some-other-session")
                .agent_in_view
                .as_deref(),
            Some(agent),
            "{name}"
        );
    }
}

#[test]
fn the_placeholder_title_names_no_session() {
    let labelled = V2319.replace(" append-bye-hello-txt ", " Claude Code ");
    assert_ne!(labelled, V2319, "the capture's rule carries the label");
    for title in ["Claude Code", "✳ Claude Code"] {
        assert_eq!(
            titled_view_of(&labelled, title).agent_in_view.as_deref(),
            Some("Claude Code"),
            "{title:?}: the placeholder is never compared as a name"
        );
    }
}

#[test]
fn an_agent_view_with_its_panel_keeps_an_agent_named_as_the_title() {
    let cases = [
        (
            "v162",
            include_str!("../../fixtures/v162-agent-view-idle.txt"),
            "Agent A python wait",
        ),
        (
            "v191",
            include_str!("../../fixtures/v191-agent-view-box-keys-shell-pill.txt"),
            "Sleeper B",
        ),
    ];
    for (name, text, agent) in cases {
        assert_eq!(
            titled_view_of(text, &format!("✳ {agent}"))
                .agent_in_view
                .as_deref(),
            Some(agent),
            "{name}: only a main-view dialog's rule is the session's name"
        );
    }
}
