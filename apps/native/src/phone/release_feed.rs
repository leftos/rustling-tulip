//! The phone's knowledge of the newest published release: what the last
//! successful read of the release feed found, when it was read and whether a
//! read is out, so the phone reads the feed at launch and on a return to the
//! foreground at most once every [`READ_EVERY`]. The wait is timed on wall
//! time, which keeps running while the device sleeps.

/// How long a successful read holds before the next one is due: six hours,
/// in milliseconds.
pub(crate) const READ_EVERY: i64 = 6 * 60 * 60 * 1000;

/// The newest release the feed listed at its last successful read, that
/// read's wall time in milliseconds since the Unix epoch, and whether a read
/// is out now.
#[derive(Debug, Default)]
pub(crate) struct ReleaseFeed {
    newest: Option<semver::Version>,
    read_at: Option<i64>,
    reading: bool,
}

impl ReleaseFeed {
    /// Whether a read should start at `now_ms` (wall milliseconds since the
    /// Unix epoch): none is out, and none has succeeded yet, the last success
    /// is [`READ_EVERY`] old, or the clock moved back past it. A failed read
    /// leaves it due.
    pub(crate) fn due(&self, now_ms: i64) -> bool {
        !self.reading
            && self.read_at.is_none_or(|read_at| {
                now_ms
                    .checked_sub(read_at)
                    .is_none_or(|gap| !(0..READ_EVERY).contains(&gap))
            })
    }

    /// A read went out; no other starts until it finishes.
    pub(crate) fn start(&mut self) {
        self.reading = true;
    }

    /// The read that went out answered `found` at `now_ms`: a success
    /// records the newest release and the time; a failure is logged and keeps
    /// the release and the time the last success left.
    pub(crate) fn finish(&mut self, found: anyhow::Result<Option<semver::Version>>, now_ms: i64) {
        self.reading = false;
        match found {
            Ok(newest) => {
                self.newest = newest;
                self.read_at = Some(now_ms);
            }
            Err(err) => tracing::warn!("release feed: the read failed: {err:#}"),
        }
    }

    /// The newest release the last successful read found.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the hosts screen's behind badge is the reader to come"
        )
    )]
    pub(crate) fn newest(&self) -> Option<&semver::Version> {
        self.newest.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::{READ_EVERY, ReleaseFeed};

    /// A wall time to read at, in milliseconds since the Unix epoch.
    const AT: i64 = 1_700_000_000_000;

    /// A feed whose one read found `newest` at `at`.
    fn read_at(at: i64, newest: semver::Version) -> ReleaseFeed {
        let mut feed = ReleaseFeed::default();
        feed.start();
        feed.finish(Ok(Some(newest)), at);
        feed
    }

    #[test]
    fn a_fresh_feed_is_due() {
        assert!(ReleaseFeed::default().due(AT));
    }

    #[test]
    fn a_read_inside_six_hours_is_not_due() {
        let feed = read_at(AT, semver::Version::new(1, 0, 0));

        assert!(!feed.due(AT));
        assert!(!feed.due(AT + READ_EVERY - 1_000));
    }

    #[test]
    fn a_read_six_hours_on_is_due_again() {
        let feed = read_at(AT, semver::Version::new(1, 0, 0));

        assert!(feed.due(AT + READ_EVERY));
    }

    #[test]
    fn a_clock_moved_backwards_is_due() {
        let feed = read_at(AT, semver::Version::new(1, 0, 0));

        assert!(feed.due(AT - 1_000));
    }

    #[test]
    fn a_read_in_flight_is_not_due() {
        let mut feed = ReleaseFeed::default();
        feed.start();

        assert!(!feed.due(AT));
    }

    #[test]
    fn a_failed_read_keeps_the_old_version_and_stays_due() {
        let mut feed = read_at(AT, semver::Version::new(1, 0, 0));
        let later = AT + READ_EVERY;
        feed.start();

        feed.finish(Err(anyhow::anyhow!("offline")), later);

        assert_eq!(feed.newest(), Some(&semver::Version::new(1, 0, 0)));
        assert!(feed.due(later));
    }
}
