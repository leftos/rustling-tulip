//! Keeps the words of what the agent says it is doing between two frames that
//! give them: its spinner row can lose them between two steps of one turn, and
//! a strip that comes and goes moves the whole chat.

use agent_api::ActivityRow;
use chrono::{DateTime, TimeDelta, Utc};

/// How long after they were last seen the words stay while the spinner row
/// says nothing.
const KEEP: TimeDelta = TimeDelta::seconds(3);

/// The words held of a session's activity.
#[derive(Debug, Default)]
pub(crate) struct ActivityHold {
    /// The words, and when a row last gave them.
    held: Option<(String, DateTime<Utc>)>,
}

impl ActivityHold {
    /// Take what the spinner `row` says at `now`; whether the words held
    /// changed.
    pub(crate) fn take(&mut self, row: ActivityRow, now: DateTime<Utc>) -> bool {
        match row {
            ActivityRow::Doing(words) => {
                let changed = self.text() != Some(words.as_str());
                self.held = Some((words, now));
                changed
            }
            ActivityRow::Unsaid => self.held.take_if(|(_, seen)| now - *seen >= KEEP).is_some(),
            ActivityRow::NoSpinner => self.held.take().is_some(),
        }
    }

    /// The words held; none when none are.
    pub(crate) fn text(&self) -> Option<&str> {
        self.held.as_ref().map(|(words, _)| words.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Second `n` of the test's day.
    fn at(n: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + TimeDelta::seconds(n)
    }

    fn doing(words: &str) -> ActivityRow {
        ActivityRow::Doing(words.to_owned())
    }

    /// A hold that saw `Build it` at second 100.
    fn held() -> ActivityHold {
        let mut hold = ActivityHold::default();
        assert!(hold.take(doing("Build it"), at(100)));
        hold
    }

    #[test]
    fn a_row_saying_nothing_keeps_the_words_for_three_seconds() {
        let mut hold = held();
        assert!(!hold.take(ActivityRow::Unsaid, at(102)));
        assert_eq!(hold.text(), Some("Build it"));
        assert!(hold.take(ActivityRow::Unsaid, at(103)));
        assert_eq!(hold.text(), None);
    }

    #[test]
    fn the_three_seconds_count_from_when_the_words_were_last_seen() {
        let mut hold = held();
        assert!(!hold.take(doing("Build it"), at(102)));
        assert!(!hold.take(ActivityRow::Unsaid, at(104)));
        assert_eq!(hold.text(), Some("Build it"));
    }

    #[test]
    fn no_spinner_drops_them_at_once() {
        let mut hold = held();
        assert!(hold.take(ActivityRow::NoSpinner, at(100)));
        assert_eq!(hold.text(), None);
    }

    #[test]
    fn new_words_replace_the_held_ones() {
        let mut hold = held();
        assert!(hold.take(doing("Test it"), at(101)));
        assert_eq!(hold.text(), Some("Test it"));
    }

    #[test]
    fn a_row_saying_nothing_alone_holds_none() {
        let mut hold = ActivityHold::default();
        assert!(!hold.take(ActivityRow::Unsaid, at(100)));
        assert_eq!(hold.text(), None);
    }
}
