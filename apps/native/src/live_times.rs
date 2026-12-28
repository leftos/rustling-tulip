//! The times on screen that move with nothing else happening, and the one
//! timer that redraws the window for them. Nothing else redraws an idle
//! window.

use std::time::{Duration, Instant};

use chrono::{DateTime, TimeDelta, Utc};
use gpui::{Context, Task};

use crate::RootView;
use crate::settings_view::SettingsTab;

const FAST_REPAINT: Duration = Duration::from_secs(1);
const SLOW_REPAINT: Duration = Duration::from_secs(30);
/// An age this young reads in seconds.
const SECONDS_SHOWN_BELOW: i64 = 60;

/// One thing on screen that will read differently later.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Shown {
    /// The youngest of a set of ages that read in seconds below a minute and
    /// in minutes from there.
    Age(TimeDelta),
    /// A surface whose times read in minutes or coarser.
    Surface,
    /// One moment something drawn changes at, this far off, on the view's
    /// own clock.
    Moment(Duration),
    /// One moment told by the wall clock, this far off.
    WallMoment(Duration),
}

/// How long until the next change on screen; `None` when nothing shown
/// changes by itself.
pub(crate) fn next_change(shown: &[Shown]) -> Option<Duration> {
    shown
        .iter()
        .filter_map(|shown| match *shown {
            Shown::Age(age) if age.num_seconds() < SECONDS_SHOWN_BELOW => Some(FAST_REPAINT),
            Shown::Age(_) | Shown::Surface => Some(SLOW_REPAINT),
            Shown::Moment(left) => (!left.is_zero()).then_some(left),
            // The timer stands still while the machine sleeps; the wall
            // clock does not.
            Shown::WallMoment(left) => (!left.is_zero()).then_some(left.min(SLOW_REPAINT)),
        })
        .min()
}

/// The wall time when the view's clock reads `view` while the machine's reads
/// `real` and the wall clock `wall`.
pub(crate) fn wall_at(view: Instant, real: Instant, wall: DateTime<Utc>) -> DateTime<Utc> {
    let offset = |from: Instant, to: Instant| {
        // Only a span past chrono's range (about 292 million years) fails
        // here; no offset is the answer then.
        TimeDelta::from_std(to.saturating_duration_since(from)).unwrap_or_default()
    };
    wall + offset(real, view) - offset(view, real)
}

/// The one timer, with when it is due, and how often it has fired.
#[derive(Default)]
pub(crate) struct LiveTimer {
    pending: Option<(Instant, Task<()>)>,
    repaints: usize,
    /// What the phone's last draw showed on its own pages; kept, so that
    /// whoever arms the timer counts it.
    phone: Vec<Shown>,
}

impl RootView {
    /// Whether a redraw is waiting on the clock.
    #[must_use]
    pub fn live_timer_armed(&self) -> bool {
        self.live_times.pending.is_some()
    }

    /// How many times the live-time timer has redrawn the window.
    #[must_use]
    pub fn live_repaints(&self) -> usize {
        self.live_times.repaints
    }

    /// Takes what a draw of the phone shows on its own pages, then arms the
    /// timer.
    pub(crate) fn set_phone_shown(&mut self, shown: Vec<Shown>, cx: &mut Context<Self>) {
        self.live_times.phone = shown;
        self.arm_live_times(cx);
    }

    /// Sets the timer for what is shown, whichever window's draw asks. A
    /// timer due no later than that stays; with nothing to show there is
    /// none.
    pub(crate) fn arm_live_times(&mut self, cx: &mut Context<Self>) {
        let Some(delay) = next_change(&self.live_shown()) else {
            self.live_times.pending = None;
            return;
        };
        let due = (self.now)() + delay;
        if self
            .live_times
            .pending
            .as_ref()
            .is_some_and(|(at, _)| *at <= due)
        {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            // Fails only when the view is gone, and its times with it.
            this.update(cx, |this, cx| {
                this.live_times.pending = None;
                this.live_times.repaints += 1;
                cx.notify();
            })
            .ok();
        });
        self.live_times.pending = Some((due, task));
    }

    fn live_shown(&self) -> Vec<Shown> {
        [
            self.popover_shown(),
            self.gate_tail_shown(),
            self.minute_surface_shown(),
            self.fleet_block_shown(),
            self.blocked_card_shown(),
            self.pairing_lapses_in().map(Shown::WallMoment),
            self.send_backstop_in().map(Shown::Moment),
        ]
        .into_iter()
        .flatten()
        .chain(self.live_times.phone.iter().copied())
        .collect()
    }

    /// The accounts popover's ages, while it is open.
    fn popover_shown(&self) -> Option<Shown> {
        if !self.accounts_popover_open() {
            return None;
        }
        let newest = self.accounts_shown_host().and_then(|host| {
            self.accounts
                .accounts(&host)
                .iter()
                .filter_map(|a| a.fetched_at)
                .max()
        });
        let age = newest.map_or(TimeDelta::MAX, |at| self.wall_now() - at);
        Some(Shown::Age(age))
    }

    /// The age the footer's failed-gate tail reads.
    fn gate_tail_shown(&self) -> Option<Shown> {
        let now = self.wall_now();
        let end = self.gates_failure_tail_end(now)?;
        Some(Shown::Age(now - end))
    }

    /// The Settings Accounts and Remote access pages, a spawn dialog, the
    /// Worktrees tab and the phone's Linear sheet.
    fn minute_surface_shown(&self) -> Option<Shown> {
        let settings = self.settings_open()
            && matches!(
                self.settings_tab,
                SettingsTab::Accounts | SettingsTab::RemoteAccess
            );
        let up = settings
            || self.spawn_dialog_open()
            || self.worktrees_manager_open()
            || self.phone_linear_card().is_some();
        up.then_some(Shown::Surface)
    }

    /// The moment every account becomes blocked, which the need-you counts
    /// then include.
    fn fleet_block_shown(&self) -> Option<Shown> {
        let host = self.accounts_chip_host()?;
        let verdict = self.accounts.auto(&host)?.fleet_verdict.as_ref()?;
        let left = (verdict.blocked_at? - self.wall_now()).to_std().ok()?;
        Some(Shown::WallMoment(left))
    }

    /// The Needs You panel's blocked card, whose countdown reads in minutes.
    fn blocked_card_shown(&self) -> Option<Shown> {
        (self.needs_you_shown() && self.fleet_blocked_now()).then_some(Shown::Surface)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wall_time_is_as_far_from_now_as_the_views_clock() {
        let base = Instant::now();
        let later = base + Duration::from_secs(3600);
        let wall = Utc::now();
        let hour = TimeDelta::hours(1);
        for (what, view, real, expected) in [
            ("ahead", later, base, wall + hour),
            ("equal", base, base, wall),
            ("behind", base, later, wall - hour),
        ] {
            assert_eq!(wall_at(view, real, wall), expected, "{what}");
        }
    }

    #[test]
    fn the_delay_is_the_time_to_the_next_change_on_screen() {
        let age = |secs| Shown::Age(TimeDelta::seconds(secs));
        let moment = |secs| Shown::Moment(Duration::from_secs(secs));
        let wall = |secs| Shown::WallMoment(Duration::from_secs(secs));
        let table: [(&str, &[Shown], Option<u64>); 14] = [
            ("a wall-clock moment far off", &[wall(300)], Some(30)),
            ("a wall-clock moment near", &[wall(5)], Some(5)),
            ("a wall-clock moment now past", &[wall(0)], None),
            ("an idle window", &[], None),
            ("a phone tray age in seconds", &[age(12)], Some(1)),
            ("a popover age in minutes", &[age(60)], Some(30)),
            (
                "a popover with no age",
                &[Shown::Age(TimeDelta::MAX)],
                Some(30),
            ),
            (
                "a settings page, dialog, tab or sheet",
                &[Shown::Surface],
                Some(30),
            ),
            ("the all-blocked moment", &[moment(300)], Some(300)),
            ("a pairing request lapsing", &[moment(120)], Some(120)),
            ("the send backstop", &[moment(10)], Some(10)),
            ("a moment now past", &[moment(0)], None),
            (
                "a moment before a surface",
                &[Shown::Surface, moment(10)],
                Some(10),
            ),
            (
                "a young age among the rest",
                &[Shown::Surface, age(5), moment(10)],
                Some(1),
            ),
        ];
        for (what, shown, secs) in table {
            assert_eq!(next_change(shown), secs.map(Duration::from_secs), "{what}");
        }
    }
}
