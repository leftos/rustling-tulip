//! Tests of the work count and the session-name title on captured screens.

use agent_api::{CompactionRow, ScreenWork, ViewReading};

use super::support::view_of;
use crate::screen::dialogs::{read_compaction, read_view, read_work};
use crate::screen::fixture_screen::screen_from;

/// A shell whose agent has ended: its last answer, then the shell's own
/// prompt and no prompt box. No capture ends this way.
const SHELL_PROMPT: &str = "● All tests pass.\n\nPS C:\\work> exit\n\nPS C:\\work> \n";

/// The work count of a capture by Claude's plugin.
fn work_of(text: &str) -> Option<ScreenWork> {
    read_work(&agent_registry::default_agent(), &screen_from(text))
}

/// The captures named, each with its text.
macro_rules! captures {
    ($($name:literal),* $(,)?) => {
        [$(($name, include_str!(concat!("../../fixtures/", $name, ".txt")))),*]
    };
}

/// The compaction row of a capture by Claude's plugin.
fn compaction_of(text: &str) -> Option<CompactionRow> {
    read_compaction(&agent_registry::default_agent(), &screen_from(text))
}

/// Every capture whose main view shows a spinner that is no compaction's,
/// notices and wrapped rows between it and the box among them.
#[test]
fn every_spinner_fixture_reads_as_no_compaction() {
    let spinning = captures![
        "c2358-queued-bang-w120",
        "c2358-queued-cut-w60",
        "c2358-queued-plain-w120",
        "c2358-queued-quote-w60",
        "c2358-queued-slash-args-w120",
        "c2358-queued-slash-w120",
        "c2358-queued-slash-w60",
        "c2358-queued-three-w120",
        "c2358-queued-three-w60",
        "c2358-queued-up-w120",
        "c2358-queued-up-w120-before",
        "c32-ask-chat",
        "c80-bang-out",
        "claude--synthesized-file-panel-working",
        "claude--v2.1.329-model-during-turn-1s",
        "claude--v2.1.329-model-during-turn-3s",
        "claude--v2.1.330-slow-first-token-5s",
        "claude--v2301-spinner-no-timer--w100",
        "claude--v2301-working-quiet--w100",
        "claude--v2302-turn-ending-stop-hooks--w119",
        "claude--v2302-working-agents-panel--w119",
        "claude--v2316-task-subject-spinner",
        "claude--v2330-heads-up-offer-60x40-fullscreen",
        "claude--v2358-compacting-auto-verb-w119",
        "claude--v2358-heads-up-offer-effort-row-59",
        "claude--v2358-queued-bang-w120",
        "claude--v2358-queued-bang-w60",
        "claude--v2358-queued-cut-w60",
        "claude--v2358-queued-just-sent-w120",
        "claude--v2358-queued-just-sent-w60",
        "claude--v2358-queued-plain-w120",
        "claude--v2358-queued-plain-w60",
        "claude--v2358-queued-quote-w120",
        "claude--v2358-queued-quote-w60",
        "claude--v2358-queued-slash-args-w120",
        "claude--v2358-queued-slash-args-w60",
        "claude--v2358-queued-slash-w120",
        "claude--v2358-queued-slash-w60",
        "claude--v2358-queued-three-w120",
        "claude--v2358-queued-three-w60",
        "claude--v2358-queued-up-w120",
        "claude--v2358-queued-up-w60",
        "claude--v2358-queued-up-w60-before",
        "claude--working",
        "claude--working-esc-to-interrupt",
        "v2358-agents-panel-w59-synthesized",
        "v54-plan-feedback-sent",
        "v71-agents-running",
        "v81-bang-out",
    ];
    let wrong: Vec<_> = spinning
        .into_iter()
        .map(|(name, text)| (name, compaction_of(text)))
        .filter(|(_, read)| *read != Some(CompactionRow::OtherSpinner))
        .collect();
    assert_eq!(wrong, []);
}

/// A spinner under a dialog, the agents panel or in a subagent's view says
/// nothing of the main conversation.
#[test]
fn every_covered_spinner_fixture_reads_no_compaction_row() {
    let covered = captures![
        "claude--v2.1.329-model-typed-during-turn-0.7s",
        "v161-agent-view-panel-focus",
        "v162-agent-view-idle",
        "v164-agent-view-draft",
        "v169-agent-view-heads-up-replica",
        "v170-agent-view-chat-in-main-draft",
        "v173-agent-view-main-reading",
        "v174-agent-view-heads-up-builtin",
        "v178-agent-view-heads-up-expanded",
        "v179-agent-view-chat-in-main-draft-builtin",
        "v190-agent-view-tasks-pill-focused",
        "v191-agent-view-box-keys-shell-pill",
        "v193-agent-view-after-chat-about-this",
        "v194-agent-view-chat-about-this-typed",
        "v195-agent-view-chat-about-this-text-queued-to-agent",
        "v196-agent-view-down-on-tasks-pill",
        "v199-agent-view-stash-from-main-shown",
        "v200-agent-view-main-stash-restored-here",
        "v2318-agent-view-subagent-running",
    ];
    let wrong: Vec<_> = covered
        .into_iter()
        .map(|(name, text)| (name, compaction_of(text)))
        .filter(|(_, read)| read.is_some())
        .collect();
    assert_eq!(wrong, []);
}

#[test]
fn a_compaction_over_a_tall_task_list_reads() {
    const SUBJECT: &str = "Settings form: validate the fields, then run the tests…";
    let capture = include_str!("../../fixtures/claude--v2316-task-subject-spinner.txt");
    let mut rows: Vec<&str> = capture.lines().collect();
    let spinner = rows
        .iter()
        .position(|row| row.contains(SUBJECT))
        .expect("the capture shows the spinner");
    let boxed = rows
        .iter()
        .rposition(|row| row.starts_with('❯'))
        .expect("the capture shows the box");
    rows.insert(spinner + 2, "     and one more wrapped line");
    assert_eq!(boxed - spinner, 9, "with the row added, nine rows up");
    let tall = rows.join("\n");
    assert_eq!(compaction_of(&tall), Some(CompactionRow::OtherSpinner));
    assert_eq!(
        compaction_of(&tall.replace(SUBJECT, "Compacting conversation…")),
        Some(CompactionRow::Running { seconds: Some(303) })
    );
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
