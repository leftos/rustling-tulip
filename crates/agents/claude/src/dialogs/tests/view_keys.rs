//! The keys that move between the main view and an agent.

use agent_api::{Key, KeyHolder, ViewGoal, ViewReading, ViewRefusal, ViewStep};

use crate::dialogs::next_view_key;

/// A reading with no dialog and `panel_len` panel rows (`main` first).
fn view(
    key_holder: KeyHolder,
    agent: bool,
    panel_cursor: Option<usize>,
    panel_in_view: Option<usize>,
    panel_len: usize,
) -> ViewReading {
    let panel = (0..panel_len)
        .map(|row| {
            if row == 0 {
                "main".to_owned()
            } else {
                format!("general-purpose  Agent {row}")
            }
        })
        .collect();
    ViewReading {
        agent_in_view: agent.then(|| "Agent 1".to_owned()),
        key_holder,
        stashed: false,
        box_first_line: None,
        dialog: false,
        panel,
        panel_cursor,
        panel_in_view,
    }
}

/// One case of a goal: `(holder, agent, cursor, in view, panel length,
/// step)`.
type StepCase = (
    KeyHolder,
    bool,
    Option<usize>,
    Option<usize>,
    usize,
    ViewStep,
);

/// Checks one goal's cases.
fn check_steps(goal: ViewGoal, cases: &[StepCase]) {
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(holder, agent, cursor, in_view, len, want)| {
            let reading = view(*holder, *agent, *cursor, *in_view, *len);
            let got = next_view_key(goal, &reading);
            (got != *want).then(|| format!("{reading:?}: wanted {want:?}, got {got:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{goal:?}:\n{}", wrong.join("\n"));
}

#[test]
fn view_key_refuses_while_a_dialog_is_up() {
    for goal in [ViewGoal::Main, ViewGoal::Agent { row: 1 }] {
        for holder in [KeyHolder::Box, KeyHolder::Panel, KeyHolder::TasksPill] {
            let reading = ViewReading {
                dialog: true,
                ..view(holder, true, Some(1), Some(1), 2)
            };
            assert_eq!(
                next_view_key(goal, &reading),
                ViewStep::Refuse(ViewRefusal::DialogUp),
                "{goal:?} {holder:?}"
            );
        }
    }
}

#[test]
fn view_key_returns_to_main() {
    use KeyHolder::{Box, Panel, TasksPill};
    use ViewStep::{Done, Press, Refuse};
    check_steps(
        ViewGoal::Main,
        &[
            (Box, false, None, Some(0), 2, Done),
            (Box, true, None, Some(1), 2, Press(Key::Down)),
            (TasksPill, false, None, Some(0), 2, Press(Key::Up)),
            (TasksPill, true, None, Some(1), 2, Press(Key::Down)),
            (Panel, false, Some(0), Some(0), 2, Press(Key::Up)),
            (Panel, true, Some(1), Some(0), 2, Press(Key::Up)),
            (Panel, true, Some(0), Some(1), 2, Press(Key::Enter)),
            (Panel, true, Some(2), Some(1), 3, Press(Key::Up)),
            (Panel, true, None, Some(1), 2, Refuse(ViewRefusal::NoPanel)),
        ],
    );
}

#[test]
fn view_key_opens_an_agent() {
    use KeyHolder::{Box, Panel, TasksPill};
    use ViewStep::{Done, Press, Refuse};
    check_steps(
        ViewGoal::Agent { row: 1 },
        &[
            (
                Box,
                false,
                None,
                Some(0),
                1,
                Refuse(ViewRefusal::RowMissing),
            ),
            (
                Panel,
                false,
                Some(0),
                Some(0),
                1,
                Refuse(ViewRefusal::RowMissing),
            ),
            (Box, false, None, None, 0, Press(Key::Down)),
            (Box, true, None, Some(1), 2, Done),
            (Box, false, None, Some(1), 2, Press(Key::Down)),
            (Box, true, None, Some(2), 3, Press(Key::Down)),
            (Box, false, None, Some(0), 2, Press(Key::Down)),
            (TasksPill, true, None, Some(1), 2, Press(Key::Up)),
            (TasksPill, false, None, Some(0), 2, Press(Key::Down)),
            (Panel, true, Some(1), Some(1), 2, Press(Key::Up)),
            (Panel, false, Some(1), Some(0), 2, Press(Key::Enter)),
            (Panel, false, Some(0), Some(0), 2, Press(Key::Down)),
            (Panel, true, Some(2), Some(2), 3, Press(Key::Up)),
            (Panel, true, Some(2), Some(0), 3, Press(Key::Up)),
            (Panel, false, None, Some(0), 2, Refuse(ViewRefusal::NoPanel)),
        ],
    );
}

/// Why `step` breaks the key bounds for a reading whose keys `holder`
/// holds, or `None` when it keeps them.
fn out_of_bounds(step: &ViewStep, holder: KeyHolder) -> Option<&'static str> {
    let ViewStep::Press(key) = step else {
        return None;
    };
    match key {
        Key::Left | Key::Stash | Key::Digit(_) | Key::Tab | Key::Text(_) => {
            Some("a key no view step sends")
        }
        Key::Enter if holder != KeyHolder::Panel => Some("Enter outside the panel"),
        Key::Up if holder == KeyHolder::Box => Some("Up from the box"),
        _ => None,
    }
}

#[test]
fn view_keys_never_leave_their_bounds() {
    let positions = [None, Some(0), Some(1), Some(2), Some(3)];
    let mut wrong = Vec::new();
    for goal in [
        ViewGoal::Main,
        ViewGoal::Agent { row: 1 },
        ViewGoal::Agent { row: 2 },
    ] {
        for holder in [KeyHolder::Box, KeyHolder::Panel, KeyHolder::TasksPill] {
            for agent in [false, true] {
                for cursor in positions {
                    for in_view in positions {
                        for len in 0..=4 {
                            let reading = view(holder, agent, cursor, in_view, len);
                            let step = next_view_key(goal, &reading);
                            if let Some(why) = out_of_bounds(&step, holder) {
                                wrong.push(format!("{goal:?} {reading:?} -> {step:?}: {why}"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
