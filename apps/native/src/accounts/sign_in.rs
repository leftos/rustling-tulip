//! A Settings row's sign-in: when it ends, what the row and the popover say
//! and offer about it, and the login a row's press started.

use std::fmt::Display;

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use protocol::{AccountLoginState, AccountSnapshot, AccountUsageStatus};

use super::{Login, RELOGIN_LINE, login_status};

/// How long before a sign-in ends its row says so, in hours.
const WINDOW_HOURS: i64 = 168;
/// What a sign-in reads as once its end has passed and it is not refused.
const ENDED_LEAD: &str = "Sign-in ended";
/// The end of the line of a row not in use, beside its Log in again button.
const RENEW_LINE: &str = "Press Log in again to renew it.";
/// The line of an account in use, with another saved, whose login cannot be
/// saved while it is in use.
const SWITCH_THEN_LOG_IN: &str = "Switch to another account, then log in again.";
/// The end of the line of the only saved account, in use and ending.
const RENEW_IN_SESSION: &str = "Log in again in a session to renew it.";
/// The line of the only saved account, in use and refused.
const LOG_IN_IN_SESSION: &str = "Log in again in a session";
/// The end of the popover's line for an account the Settings page can renew.
const POPOVER_FROM_SETTINGS: &str = "log in again from Settings › Accounts";
/// The end of the popover's line for an account only a session can renew.
const POPOVER_IN_SESSION: &str = "log in again in a session";
/// A row's line while the login its press started runs.
pub(crate) const FINISH_IN_BROWSER: &str = "Finish signing in in the browser window that opened.";
/// A row's line after the login its press started succeeded.
pub(crate) const SIGNED_IN_AGAIN: &str = "Signed in again.";
/// The tooltip of a login button disabled only because a login runs.
pub(crate) const ANOTHER_LOGIN_TIP: &str = "Another login is running";

/// What a row says and offers about its sign-in, in place of the usual.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SignIn {
    /// The Settings row's line.
    pub(crate) settings: String,
    /// The popover row's line.
    pub(crate) popover: String,
    /// Whether the Settings row offers Log in again.
    pub(crate) button: bool,
    /// Whether the lines take the asking colour: the sign-in is ending.
    pub(crate) asking: bool,
}

/// What `account`'s rows say and offer at `now` in time zone `tz`, or `None`
/// where they read as usual. `others` says another account is saved. A
/// sign-in the provider refused reads as usual while the account is not in
/// use; in use, a login there cannot be saved, so the row offers none.
pub(crate) fn sign_in<Tz: TimeZone>(
    account: &AccountSnapshot,
    others: bool,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Option<SignIn>
where
    Tz::Offset: Display,
{
    match account.status {
        AccountUsageStatus::ReloginRequired => account.active.then(|| refused(others)),
        AccountUsageStatus::StoreUnwritable => None,
        _ => ending(account, others, now, tz),
    }
}

/// The lines of a refused account in use.
fn refused(others: bool) -> SignIn {
    let (settings, popover) = if others {
        (SWITCH_THEN_LOG_IN.to_owned(), RELOGIN_LINE.to_owned())
    } else {
        (
            format!("{LOG_IN_IN_SESSION}."),
            LOG_IN_IN_SESSION.to_owned(),
        )
    };
    SignIn {
        settings,
        popover,
        button: false,
        asking: false,
    }
}

/// The lines of an account whose sign-in ends within the window.
fn ending<Tz: TimeZone>(
    account: &AccountSnapshot,
    others: bool,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Option<SignIn>
where
    Tz::Offset: Display,
{
    let ends = account.sign_in_ends_at?;
    if ends - now > TimeDelta::hours(WINDOW_HOURS) {
        return None;
    }
    let lead = lead(ends, now, tz);
    let from_settings = format!("{lead} · {POPOVER_FROM_SETTINGS}");
    let (settings, popover, button) = if !account.active {
        (format!("{lead}. {RENEW_LINE}"), from_settings, true)
    } else if others {
        (
            format!("{lead}. {SWITCH_THEN_LOG_IN}"),
            from_settings,
            false,
        )
    } else {
        (
            format!("{lead}. {RENEW_IN_SESSION}"),
            format!("{lead} · {POPOVER_IN_SESSION}"),
            false,
        )
    };
    Some(SignIn {
        settings,
        popover,
        button,
        asking: true,
    })
}

/// `Sign-in ends Fri Jan 12`, with `today` or `tomorrow` on those days in
/// `tz`, and [`ENDED_LEAD`] once `ends` has passed.
fn lead<Tz: TimeZone>(ends: DateTime<Utc>, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: Display,
{
    if ends <= now {
        return ENDED_LEAD.to_owned();
    }
    let day = ends.with_timezone(tz);
    let today = now.with_timezone(tz).date_naive();
    let when = match (day.date_naive() - today).num_days() {
        0 => "today".to_owned(),
        1 => "tomorrow".to_owned(),
        _ => day.format("%a %b %-d").to_string(),
    };
    format!("Sign-in ends {when}")
}

/// What one row shows of the login a row's press started.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RowLogin {
    /// The row's login runs, so the row holds Cancel login.
    pub(crate) running: bool,
    /// The row's lines about the login.
    pub(crate) status: Option<String>,
}

/// What the row of account `number` shows of `login`, started by the press on
/// the row of account `owner`; nothing on any other row.
pub(crate) fn row_login(owner: Option<u32>, number: u32, login: Option<&Login>) -> RowLogin {
    if owner != Some(number) {
        return RowLogin::default();
    }
    match login {
        Some(Login::Running { .. }) => RowLogin {
            running: true,
            status: Some(FINISH_IN_BROWSER.to_owned()),
        },
        Some(Login::Ended { state, .. }) => RowLogin {
            running: false,
            status: if *state == AccountLoginState::Succeeded {
                Some(SIGNED_IN_AGAIN.to_owned())
            } else {
                login_status(login)
            },
        },
        None => RowLogin::default(),
    }
}

/// The status lines under the table: those of a login no row's press started.
pub(crate) fn page_status(owner: Option<u32>, login: Option<&Login>) -> Option<String> {
    owner.map_or_else(|| login_status(login), |_| None)
}

/// The button in a row's Log in again place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowButton {
    None,
    LogIn,
    Cancel,
}

/// The button of a row that offers Log in again (`offers`) or not, showing
/// `login`.
pub(crate) fn row_button(offers: bool, login: &RowLogin) -> RowButton {
    if login.running {
        RowButton::Cancel
    } else if offers {
        RowButton::LogIn
    } else {
        RowButton::None
    }
}

/// Whether a button that starts a login takes a press.
pub(crate) const fn login_live(writing: bool, locked: bool, running: bool) -> bool {
    !writing && !locked && !running
}

/// The tooltip of a login button disabled only because a login runs.
pub(crate) const fn busy_tip(writing: bool, locked: bool, running: bool) -> Option<&'static str> {
    if running && !writing && !locked {
        Some(ANOTHER_LOGIN_TIP)
    } else {
        None
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "a test fails with the message of the precondition it lost"
)]
mod tests {
    use chrono::{DateTime, FixedOffset, TimeDelta, TimeZone, Utc};
    use protocol::{
        AccountKind, AccountLoginState, AccountSnapshot, AccountUsageStatus, DaemonMessage,
    };

    use super::{
        ANOTHER_LOGIN_TIP, ENDED_LEAD, FINISH_IN_BROWSER, LOG_IN_IN_SESSION, POPOVER_FROM_SETTINGS,
        POPOVER_IN_SESSION, RENEW_IN_SESSION, RENEW_LINE, RowButton, SIGNED_IN_AGAIN,
        SWITCH_THEN_LOG_IN, SignIn, busy_tip, login_live, page_status, row_button, row_login,
        sign_in,
    };
    use crate::accounts::{
        AccountsState, LOGIN_SUCCEEDED, RELOGIN_LINE, WriteAction, login_status,
    };
    use crate::target::HostKey;

    /// Monday 11 January 2027 01:30 in a zone two hours east of UTC, where
    /// UTC still reads Sunday the 10th.
    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2027, 1, 10, 23, 30, 0)
            .single()
            .unwrap_or_default()
    }

    fn zone() -> FixedOffset {
        FixedOffset::east_opt(2 * 3600).unwrap_or(FixedOffset::east_opt(0).expect("UTC"))
    }

    fn account(number: u32, ends: Option<TimeDelta>) -> AccountSnapshot {
        AccountSnapshot {
            number,
            email: format!("a{number}@example.com"),
            alias: None,
            organization_name: None,
            kind: AccountKind::Oauth,
            active: false,
            disabled: false,
            status: AccountUsageStatus::Ok,
            five_hour: None,
            seven_day: None,
            model_limits: Vec::new(),
            extra_usage: None,
            prepaid: None,
            may_spend_credits: false,
            sign_in_ends_at: ends.map(|ends| now() + ends),
            fetched_at: None,
            error: None,
        }
    }

    fn line(lead: &str, rest: &str) -> String {
        format!("{lead}. {rest}")
    }

    #[test]
    fn a_row_says_when_its_sign_in_ends_from_seven_days_before() {
        let week = TimeDelta::days(7);
        let minute = TimeDelta::minutes(1);
        let none = sign_in(&account(2, Some(week + minute)), true, now(), &zone());
        assert_eq!(none, None, "outside the window");
        assert_eq!(sign_in(&account(2, None), true, now(), &zone()), None);
        let cases = [
            (week, "Sign-in ends Mon Jan 18"),
            (TimeDelta::days(1), "Sign-in ends tomorrow"),
            (TimeDelta::minutes(40), "Sign-in ends today"),
            (-minute, ENDED_LEAD),
            (TimeDelta::zero(), ENDED_LEAD),
        ];
        for (ends, lead) in cases {
            let shown =
                sign_in(&account(2, Some(ends)), true, now(), &zone()).expect("inside the window");
            assert_eq!(shown.settings, line(lead, RENEW_LINE), "{ends}");
            assert_eq!(shown.popover, format!("{lead} · {POPOVER_FROM_SETTINGS}"));
            assert!(shown.button && shown.asking, "{ends}");
        }
    }

    #[test]
    fn an_account_in_use_offers_no_button_and_says_what_to_do() {
        let lead = "Sign-in ends tomorrow";
        let mut used = account(1, Some(TimeDelta::days(1)));
        used.active = true;
        let with_others = sign_in(&used, true, now(), &zone());
        assert_eq!(
            with_others,
            Some(SignIn {
                settings: line(lead, SWITCH_THEN_LOG_IN),
                popover: format!("{lead} · {POPOVER_FROM_SETTINGS}"),
                button: false,
                asking: true,
            })
        );
        let alone = sign_in(&used, false, now(), &zone());
        assert_eq!(
            alone,
            Some(SignIn {
                settings: line(lead, RENEW_IN_SESSION),
                popover: format!("{lead} · {POPOVER_IN_SESSION}"),
                button: false,
                asking: true,
            })
        );
    }

    #[test]
    fn a_refused_sign_in_changes_only_on_the_account_in_use() {
        let mut refused = account(2, Some(TimeDelta::days(1)));
        refused.status = AccountUsageStatus::ReloginRequired;
        assert_eq!(sign_in(&refused, true, now(), &zone()), None, "as before");
        refused.active = true;
        let with_others = sign_in(&refused, true, now(), &zone()).expect("its own line");
        assert_eq!(with_others.settings, SWITCH_THEN_LOG_IN);
        assert_eq!(with_others.popover, RELOGIN_LINE);
        assert!(!with_others.button && !with_others.asking);
        let alone = sign_in(&refused, false, now(), &zone()).expect("its own line");
        assert_eq!(alone.settings, format!("{LOG_IN_IN_SESSION}."));
        assert_eq!(alone.popover, LOG_IN_IN_SESSION);
        assert!(!alone.button);
        let mut unwritable = account(2, Some(TimeDelta::days(1)));
        unwritable.status = AccountUsageStatus::StoreUnwritable;
        assert_eq!(sign_in(&unwritable, true, now(), &zone()), None);
    }

    #[test]
    fn a_login_button_is_live_and_tipped_by_why_it_waits() {
        assert!(login_live(false, false, false));
        assert!(!login_live(false, false, true));
        assert_eq!(busy_tip(false, false, true), Some(ANOTHER_LOGIN_TIP));
        assert_eq!(busy_tip(false, true, true), None, "the locked tip wins");
        assert_eq!(busy_tip(true, false, true), None);
        assert_eq!(busy_tip(false, false, false), None);
    }

    /// The row of account 2, pressed, and of account 3, beside the page's
    /// own button and status lines.
    #[derive(Debug, PartialEq, Eq)]
    struct Cell {
        pressed: (RowButton, bool),
        pressed_lines: Option<String>,
        other: (RowButton, bool),
        page_button_live: bool,
        page_lines: Option<String>,
    }

    fn cell(state: &AccountsState, host: &HostKey) -> Cell {
        let owner = state.login_row(host);
        let login = state.login(host);
        let writing = state.writing(host);
        let running = state.login_running(host);
        let row = |number| {
            let shown = row_login(owner, number, login);
            let button = row_button(true, &shown);
            let live = match button {
                RowButton::Cancel => !writing,
                RowButton::LogIn => login_live(writing, false, running),
                RowButton::None => false,
            };
            ((button, live), shown.status)
        };
        let (pressed, pressed_lines) = row(2);
        let (other, other_lines) = row(3);
        assert_eq!(other_lines, None, "only the pressed row has lines");
        Cell {
            pressed,
            pressed_lines,
            other,
            page_button_live: login_live(writing, false, running),
            page_lines: page_status(owner, login),
        }
    }

    fn started(id: Option<&str>) -> DaemonMessage {
        login(AccountLoginState::Started, id)
    }

    fn login(state: AccountLoginState, id: Option<&str>) -> DaemonMessage {
        DaemonMessage::AccountLogin {
            state,
            session_id: None,
            message: None,
            request_id: id.map(str::to_owned),
        }
    }

    fn accounts(numbers: &[u32]) -> DaemonMessage {
        DaemonMessage::AccountsUpdated {
            accounts: numbers.iter().map(|&n| account(n, None)).collect(),
            auto: None,
        }
    }

    /// A host listing accounts 2 and 3, the press on row 2 sent.
    fn pressed() -> (AccountsState, HostKey) {
        let mut state = AccountsState::default();
        let host = HostKey::Local;
        state.fold(&host, &accounts(&[2, 3]));
        state.sent_write(&host, WriteAction::LogIn, "w1".to_owned());
        state.start_login(&host, Some(2));
        (state, host)
    }

    const LIVE: (RowButton, bool) = (RowButton::LogIn, true);
    const WAITS: (RowButton, bool) = (RowButton::LogIn, false);

    fn idle(page_lines: Option<String>) -> Cell {
        Cell {
            pressed: LIVE,
            pressed_lines: None,
            other: LIVE,
            page_button_live: true,
            page_lines,
        }
    }

    fn ended(state: AccountLoginState) -> Cell {
        let status = match state {
            AccountLoginState::Succeeded => Some(SIGNED_IN_AGAIN.to_owned()),
            _ => login_status(Some(&super::Login::Ended {
                state,
                message: None,
            })),
        };
        Cell {
            pressed_lines: status,
            ..idle(None)
        }
    }

    fn waiting() -> Cell {
        Cell {
            pressed: WAITS,
            pressed_lines: None,
            other: WAITS,
            page_button_live: false,
            page_lines: None,
        }
    }

    fn running() -> Cell {
        Cell {
            pressed: (RowButton::Cancel, true),
            pressed_lines: Some(FINISH_IN_BROWSER.to_owned()),
            ..waiting()
        }
    }

    fn another_runs() -> Cell {
        Cell {
            page_lines: login_status(Some(&super::Login::Running { session_id: None })),
            ..waiting()
        }
    }

    #[test]
    fn the_pressed_row_holds_the_login_it_started() {
        use AccountLoginState::{Cancelled, Failed, Succeeded};
        let mut state = AccountsState::default();
        state.fold(&HostKey::Local, &accounts(&[2, 3]));
        assert_eq!(cell(&state, &HostKey::Local), idle(None), "idle");

        let (mut state, host) = pressed();
        assert_eq!(cell(&state, &host), waiting(), "sent, no answer");
        state.fold(&host, &started(Some("w1")));
        assert_eq!(cell(&state, &host), running(), "started");

        for end in [Succeeded, Failed, Cancelled] {
            let (mut state, host) = pressed();
            state.fold(&host, &started(Some("w1")));
            state.fold(&host, &login(end, None));
            assert_eq!(cell(&state, &host), ended(end), "{end:?}");
            state.fold(&host, &started(None));
            assert_eq!(cell(&state, &host), another_runs(), "another after {end:?}");
        }

        let (mut state, host) = pressed();
        assert!(state.refused(&host, "w1", "another login is running"));
        assert_eq!(cell(&state, &host), idle(None), "refused start");

        let (mut state, host) = pressed();
        state.fold(&host, &started(Some("w1")));
        state.fold(&host, &welcome());
        state.fold(&host, &accounts(&[2, 3]));
        assert_eq!(cell(&state, &host), idle(None), "reconnected");

        let (mut state, host) = pressed();
        state.fold(&host, &started(Some("w1")));
        state.fold(&host, &accounts(&[3]));
        assert_eq!(state.login_row(&host), None, "the account is gone");
        assert_eq!(
            cell(&state, &host).page_lines,
            another_runs().page_lines,
            "its run shows on the page"
        );

        let (mut state, host) = pressed();
        state.fold(&host, &started(Some("w1")));
        state.fold(&host, &accounts(&[3]));
        state.fold(&host, &login(Succeeded, None));
        assert_eq!(
            cell(&state, &host).page_lines.as_deref(),
            Some(LOGIN_SUCCEEDED),
            "a gone account's run is the page's"
        );

        let mut state = AccountsState::default();
        state.fold(&HostKey::Local, &accounts(&[2, 3]));
        state.fold(&HostKey::Local, &started(None));
        assert_eq!(
            cell(&state, &HostKey::Local),
            another_runs(),
            "another client's login"
        );
    }

    fn welcome() -> DaemonMessage {
        DaemonMessage::Welcome {
            protocol_version: 1,
            supported_versions: vec![1],
            features: Vec::new(),
            daemon_id: None,
            origin: None,
            build_version: None,
        }
    }
}
