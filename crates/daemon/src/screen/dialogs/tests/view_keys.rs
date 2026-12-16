//! The test that view keys walk the captured screens.

use agent_api::{Key, ViewGoal, ViewRefusal, ViewStep};

use super::support::view_of;
use crate::screen::dialogs::next_view_key;

#[test]
fn view_keys_walk_the_captured_screens() {
    use ViewStep::{Done, Press, Refuse};
    let cases: [(&str, &str, ViewStep); 8] = [
        (
            "v173",
            include_str!("../../fixtures/v173-agent-view-main-reading.txt"),
            Press(Key::Down),
        ),
        (
            "v174",
            include_str!("../../fixtures/v174-agent-view-heads-up-builtin.txt"),
            Press(Key::Down),
        ),
        (
            "v190",
            include_str!("../../fixtures/v190-agent-view-tasks-pill-focused.txt"),
            Press(Key::Down),
        ),
        (
            "v196",
            include_str!("../../fixtures/v196-agent-view-down-on-tasks-pill.txt"),
            Press(Key::Down),
        ),
        (
            "v175",
            include_str!("../../fixtures/v175-main-heads-up-panel-keys.txt"),
            Press(Key::Up),
        ),
        (
            "v198",
            include_str!("../../fixtures/v198-main-up-lands-on-tasks-pill.txt"),
            Press(Key::Up),
        ),
        (
            "v176",
            include_str!("../../fixtures/v176-main-heads-up-box-keys.txt"),
            Done,
        ),
        (
            "v192",
            include_str!("../../fixtures/v192-agent-view-ask-with-chat-about-this.txt"),
            Refuse(ViewRefusal::DialogUp),
        ),
    ];
    let agent = agent_registry::default_agent();
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(name, text, want)| {
            let got = next_view_key(&agent, ViewGoal::Main, &view_of(text));
            (got != *want).then(|| format!("{name}: wanted {want:?}, got {got:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "captures step the wrong way to main:\n{}",
        wrong.join("\n")
    );
}
