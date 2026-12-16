//! View-reading helpers and the fixture-driven view test.

use agent_api::{KeyHolder, ViewReading};

use super::support::view_of;
use super::work_and_title::{V2319, V2319_TITLE, titled_view_of};

/// The main conversation in view, the box holding the keys, nothing
/// stashed or typed, and `panel` under the box with `main` in view.
fn main_view(panel: &[&str]) -> ViewReading {
    ViewReading {
        agent_in_view: None,
        key_holder: KeyHolder::Box,
        stashed: false,
        box_first_line: None,
        dialog: false,
        panel: panel.iter().map(|&row| row.to_owned()).collect(),
        panel_cursor: None,
        panel_in_view: (!panel.is_empty()).then_some(0),
    }
}

/// The agent described as `agent` in view, on panel row `in_view`.
fn agent_view(agent: &str, panel: &[&str], in_view: usize) -> ViewReading {
    ViewReading {
        agent_in_view: Some(agent.to_owned()),
        panel_in_view: Some(in_view),
        ..main_view(panel)
    }
}

/// A dialog up in the view of the agent described as `agent`, no panel
/// showing.
fn agent_dialog(agent: &str) -> ViewReading {
    ViewReading {
        agent_in_view: Some(agent.to_owned()),
        dialog: true,
        panel_in_view: None,
        ..main_view(&[])
    }
}

fn box_text(line: &str) -> String {
    line.to_owned()
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one row per capture; the table is the test"
)]
fn every_fixture_reads_its_view() {
    use KeyHolder::{Panel, TasksPill};
    const AGENT_A: &str = "Agent A python wait";
    const AGENT_B: &str = "Agent B python wait";
    // v71 and v110 are of a named session: its name on the rule over
    // the box is no agent in view.
    const P71: [&str; 3] = [
        "main",
        "general-purpose  Count lines in .py files",
        "general-purpose  Summarize README.md",
    ];
    const P160: [&str; 2] = ["main", "general-purpose  Running Python sleep command"];
    const P161: [&str; 3] = [
        "main",
        "general-purpose  Agent A python wait",
        "general-purpose  Agent B python wait",
    ];
    const P163: [&str; 3] = [
        "main",
        "general-purpose  Agent A python wait",
        "general-purpose  Running Python sleep command",
    ];
    const P169: [&str; 2] = ["main", "general-purpose  Starting the Python sleep command"];
    const P173: [&str; 2] = ["main", "general-purpose  Sleeper A"];
    const P174: [&str; 2] = ["main", "general-purpose  Running 560-second Python sleep"];
    const P190: [&str; 3] = [
        "main",
        "general-purpose  Running 560-second Python sleep",
        "general-purpose  Preparing to run the sleep command",
    ];
    let carried = "draft for agent B";
    let spike_draft = "Spike notice: tell me more about the planted hazard.";
    let note = "Here is a note offered by a side agent:";
    let draft_b = "draft B for the stash test";
    let image = "[Image #1] what colour is this square? Reply with one word.";
    let cases: Vec<(&str, &str, ViewReading)> = vec![
        (
            "claude--mcp-server-prompt",
            include_str!("../../fixtures/claude--mcp-server-prompt.txt"),
            ViewReading {
                dialog: true,
                ..main_view(&[])
            },
        ),
        (
            "v330-auto-mode",
            include_str!("../../fixtures/v330-auto-mode.txt"),
            ViewReading {
                dialog: true,
                ..main_view(&[])
            },
        ),
        (
            "v330-auto-mode-down",
            include_str!("../../fixtures/v330-auto-mode-down.txt"),
            ViewReading {
                dialog: true,
                ..main_view(&[])
            },
        ),
        (
            "v330-auto-mode-w60",
            include_str!("../../fixtures/v330-auto-mode-w60.txt"),
            ViewReading {
                dialog: true,
                ..main_view(&[])
            },
        ),
        (
            "v330-mcp-servers",
            include_str!("../../fixtures/v330-mcp-servers.txt"),
            ViewReading {
                dialog: true,
                ..main_view(&[])
            },
        ),
        (
            "v330-mcp-servers-down",
            include_str!("../../fixtures/v330-mcp-servers-down.txt"),
            ViewReading {
                dialog: true,
                ..main_view(&[])
            },
        ),
        (
            "v330-mcp-servers-toggled",
            include_str!("../../fixtures/v330-mcp-servers-toggled.txt"),
            ViewReading {
                dialog: true,
                ..main_view(&[])
            },
        ),
        (
            "v330-mcp-servers-on-enable",
            include_str!("../../fixtures/v330-mcp-servers-on-enable.txt"),
            ViewReading {
                dialog: true,
                ..main_view(&[])
            },
        ),
        (
            "v330-mcp-servers-w60",
            include_str!("../../fixtures/v330-mcp-servers-w60.txt"),
            ViewReading {
                dialog: true,
                ..main_view(&[])
            },
        ),
        (
            "v71",
            include_str!("../../fixtures/v71-agents-running.txt"),
            main_view(&P71),
        ),
        (
            "v110",
            include_str!("../../fixtures/v110-paste-3lines.txt"),
            ViewReading {
                box_first_line: Some(box_text("line one of a pasted message")),
                ..main_view(&[])
            },
        ),
        (
            "v160",
            include_str!("../../fixtures/v160-main-agents-panel.txt"),
            main_view(&P160),
        ),
        (
            "v161",
            include_str!("../../fixtures/v161-agent-view-panel-focus.txt"),
            ViewReading {
                key_holder: Panel,
                panel_cursor: Some(1),
                ..agent_view(AGENT_A, &P161, 1)
            },
        ),
        (
            "v162",
            include_str!("../../fixtures/v162-agent-view-idle.txt"),
            agent_view(AGENT_A, &P161, 1),
        ),
        (
            "v163",
            include_str!("../../fixtures/v163-agent-view-esc-interrupted.txt"),
            agent_view(AGENT_A, &P163, 1),
        ),
        (
            "v164",
            include_str!("../../fixtures/v164-agent-view-draft.txt"),
            ViewReading {
                box_first_line: Some(box_text(carried)),
                panel_cursor: Some(2),
                ..agent_view(AGENT_B, &P163, 2)
            },
        ),
        (
            "v165",
            include_str!("../../fixtures/v165-main-draft-carried.txt"),
            ViewReading {
                box_first_line: Some(box_text(carried)),
                panel_cursor: Some(2),
                ..main_view(&P163)
            },
        ),
        (
            "v166",
            include_str!("../../fixtures/v166-agent-view-paste-draft.txt"),
            ViewReading {
                box_first_line: Some(box_text("[Pasted text #1 +34 lines] tail words")),
                ..agent_view(AGENT_B, &P160, 1)
            },
        ),
        (
            "v167",
            include_str!("../../fixtures/v167-agent-view-ask.txt"),
            agent_dialog("Agent C timed Python wait"),
        ),
        (
            "v168",
            include_str!("../../fixtures/v168-agent-view-left-background.txt"),
            ViewReading {
                dialog: true,
                panel_in_view: None,
                ..main_view(&[])
            },
        ),
        (
            "v169",
            include_str!("../../fixtures/v169-agent-view-heads-up-replica.txt"),
            ViewReading {
                panel_cursor: Some(1),
                ..agent_view("Agent D", &P169, 1)
            },
        ),
        (
            "v170",
            include_str!("../../fixtures/v170-agent-view-chat-in-main-draft.txt"),
            ViewReading {
                box_first_line: Some(box_text(spike_draft)),
                panel_cursor: Some(1),
                ..agent_view("Agent D", &P169, 1)
            },
        ),
        (
            "v171",
            include_str!("../../fixtures/v171-main-chat-in-main-draft-carried.txt"),
            ViewReading {
                box_first_line: Some(box_text(spike_draft)),
                panel_cursor: Some(1),
                ..main_view(&P169)
            },
        ),
        (
            "v172",
            include_str!("../../fixtures/v172-agent-view-ask-down.txt"),
            agent_dialog("Agent D"),
        ),
        (
            "v173",
            include_str!("../../fixtures/v173-agent-view-main-reading.txt"),
            agent_view("Sleeper A", &P173, 1),
        ),
        (
            "v174",
            include_str!("../../fixtures/v174-agent-view-heads-up-builtin.txt"),
            agent_view("Sleeper A", &P174, 1),
        ),
        (
            "v175",
            include_str!("../../fixtures/v175-main-heads-up-panel-keys.txt"),
            ViewReading {
                key_holder: Panel,
                panel_cursor: Some(0),
                ..main_view(&P174)
            },
        ),
        (
            "v176",
            include_str!("../../fixtures/v176-main-heads-up-box-keys.txt"),
            main_view(&P174),
        ),
        (
            "v177",
            include_str!("../../fixtures/v177-main-heads-up-expanded.txt"),
            main_view(&P174),
        ),
        (
            "v178",
            include_str!("../../fixtures/v178-agent-view-heads-up-expanded.txt"),
            agent_view("Sleeper A", &P174, 1),
        ),
        (
            "v179",
            include_str!("../../fixtures/v179-agent-view-chat-in-main-draft-builtin.txt"),
            ViewReading {
                box_first_line: Some(box_text(note)),
                ..agent_view("Sleeper A", &P174, 1)
            },
        ),
        (
            "v180",
            include_str!("../../fixtures/v180-main-chat-in-main-draft-carried-builtin.txt"),
            ViewReading {
                key_holder: Panel,
                box_first_line: Some(box_text(note)),
                panel_cursor: Some(0),
                ..main_view(&P174)
            },
        ),
        (
            "v181",
            include_str!("../../fixtures/v181-main-stashed-once.txt"),
            ViewReading {
                stashed: true,
                ..main_view(&P174)
            },
        ),
        (
            "v182",
            include_str!("../../fixtures/v182-main-draft-b-with-stash-held.txt"),
            ViewReading {
                stashed: true,
                box_first_line: Some(box_text(draft_b)),
                ..main_view(&P174)
            },
        ),
        (
            "v183",
            include_str!("../../fixtures/v183-main-stashed-twice.txt"),
            ViewReading {
                stashed: true,
                ..main_view(&P174)
            },
        ),
        (
            "v184",
            include_str!("../../fixtures/v184-main-restored-after-two-stashes.txt"),
            ViewReading {
                box_first_line: Some(box_text(draft_b)),
                ..main_view(&P174)
            },
        ),
        (
            "v185",
            include_str!("../../fixtures/v185-main-empty-after-restore-nothing-left.txt"),
            main_view(&P174),
        ),
        (
            "v186",
            include_str!("../../fixtures/v186-main-image-draft.txt"),
            ViewReading {
                box_first_line: Some(box_text(image)),
                ..main_view(&P174)
            },
        ),
        (
            "v187",
            include_str!("../../fixtures/v187-main-image-draft-stashed.txt"),
            ViewReading {
                stashed: true,
                ..main_view(&P174)
            },
        ),
        (
            "v188",
            include_str!("../../fixtures/v188-main-image-draft-restored.txt"),
            ViewReading {
                box_first_line: Some(box_text(image)),
                ..main_view(&P174)
            },
        ),
        (
            "v189",
            include_str!("../../fixtures/v189-main-image-draft-sent-answer.txt"),
            ViewReading {
                box_first_line: Some(box_text("what colour is a blue square?")),
                ..main_view(&P174)
            },
        ),
        (
            "v190",
            include_str!("../../fixtures/v190-agent-view-tasks-pill-focused.txt"),
            ViewReading {
                key_holder: TasksPill,
                ..agent_view("Sleeper B", &P190, 2)
            },
        ),
        (
            "v191",
            include_str!("../../fixtures/v191-agent-view-box-keys-shell-pill.txt"),
            agent_view("Sleeper B", &P190, 2),
        ),
        (
            "v192",
            include_str!("../../fixtures/v192-agent-view-ask-with-chat-about-this.txt"),
            agent_dialog("Sleeper B"),
        ),
        (
            "v193",
            include_str!("../../fixtures/v193-agent-view-after-chat-about-this.txt"),
            agent_view("Sleeper B", &P190, 2),
        ),
        (
            "v194",
            include_str!("../../fixtures/v194-agent-view-chat-about-this-typed.txt"),
            ViewReading {
                box_first_line: Some(box_text("PROBE-CAT: I would rather have green.")),
                ..agent_view("Sleeper B", &P190, 2)
            },
        ),
        (
            "v195",
            include_str!("../../fixtures/v195-agent-view-chat-about-this-text-queued-to-agent.txt"),
            agent_view("Sleeper B", &P190, 2),
        ),
        (
            "v196",
            include_str!("../../fixtures/v196-agent-view-down-on-tasks-pill.txt"),
            ViewReading {
                key_holder: TasksPill,
                ..agent_view("Sleeper B", &P190, 2)
            },
        ),
        (
            "v197",
            include_str!("../../fixtures/v197-main-after-chat-about-this-from-agent-view.txt"),
            ViewReading {
                key_holder: Panel,
                panel_cursor: Some(0),
                ..main_view(&P190)
            },
        ),
        (
            "v198",
            include_str!("../../fixtures/v198-main-up-lands-on-tasks-pill.txt"),
            ViewReading {
                key_holder: TasksPill,
                ..main_view(&P190)
            },
        ),
        (
            "v199",
            include_str!("../../fixtures/v199-agent-view-stash-from-main-shown.txt"),
            ViewReading {
                stashed: true,
                ..agent_view("Sleeper B", &P190, 2)
            },
        ),
        (
            "v200",
            include_str!("../../fixtures/v200-agent-view-main-stash-restored-here.txt"),
            ViewReading {
                box_first_line: Some(box_text("main-view stash probe")),
                ..agent_view("Sleeper B", &P190, 2)
            },
        ),
    ];
    // Captures read with the terminal title the session had.
    let titled: Vec<(&str, &str, &str, ViewReading)> = vec![(
        "v2319",
        V2319,
        V2319_TITLE,
        ViewReading {
            dialog: true,
            ..main_view(&[])
        },
    )];
    let wrong: Vec<String> = cases
        .iter()
        .map(|(name, text, expected)| (name, view_of(text), expected))
        .chain(
            titled
                .iter()
                .map(|(name, text, title, expected)| (name, titled_view_of(text, title), expected)),
        )
        .filter_map(|(name, got, expected)| {
            (got != *expected).then(|| format!("{name}: wanted {expected:?}, got {got:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "captures read the wrong view:\n{}",
        wrong.join("\n")
    );
}
