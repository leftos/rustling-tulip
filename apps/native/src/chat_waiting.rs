//! The waiting card: what Chat shows, read-only, while its session waits on a
//! prompt its hooks reported and the chat holds no card read off the screen.
//! Its content is the Dashboard's and Home's own ask block, so they cannot
//! disagree. Plain Rust: which wait it shows and when; `chat_cards` draws it.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use chrono::SecondsFormat;

use crate::dashboard_rows::AskBlock;
use crate::needs_you::WAITING_FOR_INPUT;

/// How long a loaded chat has shown no card for a wait before the waiting
/// card shows, so one half-drawn frame of a readable dialog never flashes it.
pub(crate) const WAITING_GRACE: Duration = Duration::from_secs(1);

/// The card for one wait: what the session asks, under an id no prompt of
/// the daemon's carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WaitingCard {
    /// `waiting:`, the wait's status stamp and a hash of what it asks, so a
    /// new wait has a new id, and so has the next prompt of the same one.
    pub(crate) id: String,
    /// What the session asks, as Home and the Dashboard read it.
    pub(crate) ask: AskBlock,
}

impl WaitingCard {
    /// The card for the wait `ask` was read from.
    pub(crate) fn of(ask: AskBlock) -> Self {
        let since = ask.since.map_or_else(String::new, |since| {
            since.to_rfc3339_opts(SecondsFormat::AutoSi, true)
        });
        Self {
            id: format!("waiting:{since}:{:016x}", asked(&ask)),
            ask,
        }
    }
}

/// A hash of what `ask` asks, the same for the same prompt in every
/// snapshot. The text of a prompt that says nothing itself is left out: it
/// names the terminal's title, which changes while the prompt stays.
fn asked(ask: &AskBlock) -> u64 {
    let mut hasher = DefaultHasher::new();
    ask.label.hash(&mut hasher);
    let own_text = Some(&ask.text).filter(|text| !text.starts_with(WAITING_FOR_INPUT));
    own_text.hash(&mut hasher);
    ask.command.hash(&mut hasher);
    for question in &ask.questions {
        (&question.header, &question.question).hash(&mut hasher);
        question.options.len().hash(&mut hasher);
        for option in &question.options {
            (&option.label, &option.description).hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// What a chat holds now that decides whether the waiting card may show.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ChatNow {
    /// Whether the chat's rows have loaded; a stale chat's have.
    pub(crate) loaded: bool,
    /// Whether the chat shows a card read off the screen.
    pub(crate) card_up: bool,
}

/// The wait a chat's session is in, and when its waiting card may show.
#[derive(Debug, Default)]
pub(crate) struct WaitingGrace {
    /// The id of the wait's card; none while the session waits on nothing.
    wait: Option<String>,
    /// When the card may show, from the last event that held it back.
    ready_at: Option<Instant>,
}

impl WaitingGrace {
    /// The chat loaded at `now` while its session was in `wait`: the card
    /// may show at once.
    pub(crate) fn loaded(&mut self, wait: Option<String>, now: Instant) {
        self.wait = wait;
        self.ready_at = Some(now);
    }

    /// The session's snapshot says at `now` that it is in `wait`: a wait not
    /// seen before starts the grace, the same one changes nothing.
    pub(crate) fn follow(&mut self, wait: Option<String>, now: Instant) {
        if self.wait != wait {
            self.wait = wait;
            self.ready_at = Some(now + WAITING_GRACE);
        }
    }

    /// A screen reading dropped the chat's card at `now`: the grace starts
    /// again.
    pub(crate) fn card_dropped(&mut self, now: Instant) {
        self.ready_at = Some(now + WAITING_GRACE);
    }

    /// When the wait's grace ends, for the timer that wakes the view; none
    /// with no wait, or once it has ended.
    pub(crate) fn ends_at(&self, now: Instant) -> Option<Instant> {
        self.wait.as_ref()?;
        self.ready_at.filter(|ready_at| *ready_at > now)
    }

    /// The card `chat` shows at `now`, its content read by `ask`: none until
    /// the chat has loaded, while it shows a card of its own, inside the
    /// grace, or once the session no longer waits.
    pub(crate) fn card(
        &self,
        chat: ChatNow,
        now: Instant,
        ask: impl FnOnce() -> Option<AskBlock>,
    ) -> Option<WaitingCard> {
        let ready = self.ready_at.is_some_and(|ready_at| now >= ready_at);
        if !chat.loaded || chat.card_up || !ready {
            return None;
        }
        let card = WaitingCard::of(ask()?);
        (self.wait.as_ref() == Some(&card.id)).then_some(card)
    }
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "test fixtures")]
mod tests {
    use std::collections::BTreeSet;
    use std::time::{Duration, Instant};

    use protocol::SessionSnapshot;
    use serde_json::{Value, json};

    use super::{ChatNow, WAITING_GRACE, WaitingCard, WaitingGrace};
    use crate::dashboard_rows::{AskBlock, RowInput, ask_block, row_of};
    use crate::sidebar::SidebarModel;

    const FIRST: &str = "2026-01-01T00:00:00Z";
    const SECOND: &str = "2026-01-01T00:05:00Z";
    /// A loaded chat with no card of its own.
    const BARE: ChatNow = ChatNow {
        loaded: true,
        card_up: false,
    };

    /// A session with `status` since `since`, waiting on `pending`.
    fn session(status: &str, since: &str, pending: &Value) -> SessionSnapshot {
        serde_json::from_value(json!({
            "id": "s1",
            "label": "s1",
            "kind": "single",
            "members": [],
            "status": status,
            "status_since": since,
            "pending_input": pending,
            "mode": "interactive",
            "started_at": "2026-01-01T00:00:00Z",
            "exit_code": null,
            "metrics": {
                "input_tokens": 0,
                "output_tokens": 0,
                "cost_usd": 0.0,
                "last_activity_at": null,
            },
            "recent_actions": [],
            "agent": "claude",
        }))
        .expect("session fixture")
    }

    fn questions() -> Value {
        json!({
            "kind": "question",
            "questions": [
                { "question": "Which branch?", "header": "Branch", "options": ["main", "dev"] },
                { "question": "Which checks?", "header": "", "options": ["fmt"], "multi_select": true },
            ],
        })
    }

    /// What Home and the Dashboard read off `session`.
    fn ask(session: &SessionSnapshot) -> Option<AskBlock> {
        let row = row_of(&SidebarModel::default(), session);
        ask_block(&RowInput {
            row: &row,
            session,
            facts: None,
            agents: &[],
            unseen: false,
            prompt: None,
            drawer_open: false,
        })
    }

    /// The questions waited on since `since`.
    fn waiting(since: &str) -> Option<AskBlock> {
        ask(&session("awaiting_input", since, &questions()))
    }

    fn id_of(ask: Option<AskBlock>) -> Option<String> {
        ask.map(|ask| WaitingCard::of(ask).id)
    }

    /// The grace of a chat that loaded at `now` on the [`FIRST`] wait.
    fn loaded_waiting(now: Instant) -> WaitingGrace {
        let mut grace = WaitingGrace::default();
        grace.loaded(id_of(waiting(FIRST)), now);
        grace
    }

    fn shows(grace: &WaitingGrace, chat: ChatNow, now: Instant) -> bool {
        grace.card(chat, now, || waiting(FIRST)).is_some()
    }

    /// An instant just inside a grace that began at `start`.
    fn inside(start: Instant) -> Instant {
        start + WAITING_GRACE.saturating_sub(Duration::from_millis(1))
    }

    #[test]
    fn a_chat_that_has_not_loaded_shows_no_card() {
        let now = Instant::now();
        let mut grace = WaitingGrace::default();
        grace.follow(id_of(waiting(FIRST)), now);
        let loading = ChatNow {
            loaded: false,
            card_up: false,
        };
        assert!(!shows(&grace, loading, now + WAITING_GRACE));
        assert!(shows(&grace, BARE, now + WAITING_GRACE));
    }

    #[test]
    fn the_card_goes_at_once_when_the_wait_ends() {
        let now = Instant::now();
        let mut grace = loaded_waiting(now);
        assert!(shows(&grace, BARE, now));
        let working = ask(&session("working", SECOND, &questions()));
        assert_eq!(working, None, "a working session asks nothing");
        assert_eq!(grace.card(BARE, now, || working), None);
        let answered = ask(&session("awaiting_input", FIRST, &Value::Null));
        assert_eq!(grace.card(BARE, now, || answered), None);
        grace.follow(None, now);
        assert!(!shows(&grace, BARE, now + WAITING_GRACE));
        assert_eq!(grace.ends_at(now), None, "nothing left to wake for");
    }

    #[test]
    fn a_card_read_off_the_screen_takes_its_place() {
        let now = Instant::now();
        let grace = loaded_waiting(now);
        let card_up = ChatNow {
            loaded: true,
            card_up: true,
        };
        assert!(shows(&grace, BARE, now));
        assert!(!shows(&grace, card_up, now));
        assert!(!shows(&grace, card_up, now + WAITING_GRACE));
    }

    #[test]
    fn a_wait_the_chat_loaded_on_shows_at_once() {
        let now = Instant::now();
        let grace = loaded_waiting(now);
        assert!(shows(&grace, BARE, now));
        assert_eq!(grace.ends_at(now), None);
    }

    #[test]
    fn a_dropped_card_starts_the_grace_again() {
        let now = Instant::now();
        let mut grace = loaded_waiting(now);
        let dropped = now + Duration::from_secs(5);
        grace.card_dropped(dropped);
        assert!(!shows(&grace, BARE, dropped));
        assert!(!shows(&grace, BARE, inside(dropped)));
        assert_eq!(grace.ends_at(dropped), Some(dropped + WAITING_GRACE));
        let again = inside(dropped);
        grace.card_dropped(again);
        assert!(!shows(&grace, BARE, dropped + WAITING_GRACE), "restarted");
        assert!(shows(&grace, BARE, again + WAITING_GRACE));
    }

    #[test]
    fn a_wait_begun_or_changed_while_loaded_shows_after_the_grace() {
        let now = Instant::now();
        let mut grace = WaitingGrace::default();
        grace.loaded(None, now);
        let begun = now + Duration::from_secs(5);
        grace.follow(id_of(waiting(FIRST)), begun);
        assert!(!shows(&grace, BARE, inside(begun)));
        assert!(shows(&grace, BARE, begun + WAITING_GRACE));

        let changed = begun + Duration::from_secs(5);
        grace.follow(id_of(waiting(SECOND)), changed);
        let card = |at| grace.card(BARE, at, || waiting(SECOND));
        assert_eq!(card(inside(changed)), None);
        assert!(card(changed + WAITING_GRACE).is_some());
    }

    #[test]
    fn a_stale_chat_keeps_what_it_showed() {
        let now = Instant::now();
        let mut grace = loaded_waiting(now);
        let relisted = now + Duration::from_secs(60);
        assert!(shows(&grace, BARE, relisted));
        grace.follow(id_of(waiting(FIRST)), relisted);
        assert!(
            shows(&grace, BARE, relisted),
            "the same wait listed again changes nothing"
        );
    }

    #[test]
    fn each_wait_has_an_id_of_its_own_no_prompt_carries() {
        let first = id_of(waiting(FIRST));
        assert!(
            first
                .as_deref()
                .is_some_and(|id| id.starts_with("waiting:2026-01-01T00:00:00Z:")),
            "{first:?}"
        );
        assert_ne!(first, id_of(waiting(SECOND)));
    }

    #[test]
    fn another_prompt_under_the_same_stamp_is_another_wait() {
        let asking = |pending: &Value| id_of(ask(&session("awaiting_input", FIRST, pending)));
        let permission = |tool: &str, summary: &str| json!({ "kind": "permission", "tool_name": tool, "summary": summary });
        let described = |description: &str| {
            json!({
                "kind": "question",
                "questions": [{
                    "question": "Which branch?",
                    "options": ["main"],
                    "option_descriptions": [description],
                }],
            })
        };
        let prompts = [
            questions(),
            permission("Bash", "cargo test"),
            permission("Bash", "cargo build"),
            permission("Edit", "cargo test"),
            described("the default"),
            described("the trunk"),
            json!({ "kind": "plan_approval", "plan": "Ship it" }),
            json!({ "kind": "plan_approval", "plan": "Hold it" }),
        ];
        let ids: BTreeSet<Option<String>> = prompts.iter().map(asking).collect();
        assert_eq!(ids.len(), prompts.len(), "{ids:?}");

        let now = Instant::now();
        let mut grace = loaded_waiting(now);
        let later = now + Duration::from_secs(5);
        grace.follow(asking(&questions()), later);
        assert!(shows(&grace, BARE, later), "the same prompt listed again");
        let next = permission("Bash", "cargo test");
        grace.follow(asking(&next), later);
        let card = |at| grace.card(BARE, at, || ask(&session("awaiting_input", FIRST, &next)));
        assert_eq!(card(inside(later)), None, "the next one starts the grace");
        assert!(card(later + WAITING_GRACE).is_some());
    }

    #[test]
    fn a_terminal_title_that_changes_under_a_prompt_keeps_its_id() {
        let nameless = json!({ "kind": "permission", "tool_name": "", "summary": "ls" });
        let titled = |title: &str| {
            let mut session = session("awaiting_input", FIRST, &nameless);
            session.terminal_title = Some(title.to_owned());
            ask(&session).expect("a waiting session asks")
        };
        let (before, after) = (titled("Reading files"), titled("Running tests"));
        assert_ne!(before.text, after.text, "the text names the title");
        assert_eq!(WaitingCard::of(before).id, WaitingCard::of(after).id);
    }

    #[test]
    fn it_holds_what_the_ask_block_says_for_each_kind_of_prompt() {
        let now = Instant::now();
        let permission =
            json!({ "kind": "permission", "tool_name": "Bash", "summary": "gh pr merge 118" });
        let plan = json!({ "kind": "plan_approval", "plan": "Ship it" });
        for pending in [questions(), permission, plan] {
            let session = session("awaiting_input", FIRST, &pending);
            let home = ask(&session).expect("a waiting session asks");
            let mut grace = WaitingGrace::default();
            grace.loaded(id_of(ask(&session)), now);
            let card = grace.card(BARE, now, || ask(&session));
            assert_eq!(card.map(|card| card.ask), Some(home), "{pending}");
        }
    }
}
