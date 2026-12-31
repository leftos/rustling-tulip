//! Answering a chat prompt: `ChatAnswer`'s runner, spawned from
//! `server/chat.rs`, and `AnswerPrompt`'s, spawned from
//! `server/dashboard.rs`. It types the recipe the session's agent plugin builds
//! for the answer ([`crate::screen::dialogs::recipe_for`]) into the
//! terminal under the session's typing lane, one group of keys at a time,
//! each group only once the screen reads as the step before expects.
//!
//! An answer is not an owner key: it bumps no owner epoch. Once the screen
//! shows the answered prompt gone it clears the record's pending prompt, but
//! only a pending prompt of the kind it answered, and not while a question's
//! card has moved on to its next question or its review.
//! "No, and tell the agent this" denies with the recipe, then sends the text
//! as a chat send does, under the same turn.

use std::time::Duration;

use agent_api::{AnswerRecipe, AnswerRefusal, RecipeStep, ScreenExpect};
use chrono::{DateTime, Utc};
use protocol::error_codes::{CHAT_REFUSED, INVALID_REQUEST};
use protocol::{
    AgentId, ChatAnswerKind, ChatPrompt, ChatPromptKind, ChatScreen, ComposerState, PendingInput,
};
use tokio::time::{Instant, timeout};
use tracing::debug;

use crate::chat_mirror::RestoreAge;
use crate::inject::{
    NO_RESPONSE, OWNER_TYPED, SEND_LANE_WAIT, TypeRefusal, TypeTarget, check_typed_text,
    return_to_main, screen_reader, take_lane, type_message_under,
};
use crate::screen::dialogs::{expect_holds, prompt_identity, recipe_for};
use crate::sync::lock;
use crate::typing_lane::{Holder, TypingTurn};
use crate::view_drive::{KEY_WAIT, Reading, ScreenReader};

/// The longest an answer types for, from taking the lane to its last
/// reading.
const ANSWER_CEILING: Duration = Duration::from_secs(30);

pub(crate) const PROMPT_GONE: &str = "the prompt is no longer up";
pub(crate) const NOT_THIS_DIALOG: &str = "that answer does not fit the prompt on screen";
const NOT_TAKEN: &str = "the terminal did not take the answer";
const DENIED_NOT_SENT: &str = "the denial was typed, but the message was not sent";
const DENY_IN_AGENT_VIEW: &str = "a denial with a message works only in the main conversation";

/// Answer the prompt `prompt_id` on `target`'s screen with `kind`.
///
/// # Errors
///
/// The lane is held by another writer ([`protocol::error_codes::BUSY`]);
/// the text is empty or holds a control character ([`INVALID_REQUEST`]); or
/// the prompt is no longer up, the plugin has no recipe for the answer, the
/// screen did not move as a step expects, the owner typed, or the terminal
/// did not answer within [`ANSWER_CEILING`] ([`CHAT_REFUSED`]).
pub async fn answer(
    target: &TypeTarget,
    prompt_id: &str,
    kind: &ChatAnswerKind,
) -> Result<(), TypeRefusal> {
    answer_within(target, prompt_id, kind, ANSWER_CEILING).await
}

/// [`answer`], with `ceiling` in place of [`ANSWER_CEILING`].
pub(crate) async fn answer_within(
    target: &TypeTarget,
    prompt_id: &str,
    kind: &ChatAnswerKind,
    ceiling: Duration,
) -> Result<(), TypeRefusal> {
    answer_asked(target, Asked::Mirror(prompt_id), kind, ceiling).await
}

/// Answer the prompt whose identity ([`prompt_identity`]) is `identity` on
/// `target`'s screen with `kind`, with no chat mirror involved: the caller
/// has checked that it is the dialog for `pending`, which the session's
/// record has waited on since `since`.
///
/// # Errors
///
/// As [`answer`], the prompt being gone when, under the lane, the record's
/// status changed since `since`, it no longer waits on `pending`, or the
/// screen no longer shows a prompt of that identity.
pub(crate) async fn answer_identified(
    target: &TypeTarget,
    identity: u64,
    since: DateTime<Utc>,
    pending: &PendingInput,
    kind: &ChatAnswerKind,
) -> Result<(), TypeRefusal> {
    let asked = Asked::Waiting {
        identity,
        since,
        pending,
    };
    answer_asked(target, asked, kind, ANSWER_CEILING).await
}

/// Which prompt an answer is for.
#[derive(Clone, Copy)]
enum Asked<'a> {
    /// The prompt the chat mirror shows under this id.
    Mirror(&'a str),
    /// The prompt of this identity ([`prompt_identity`]), for `pending`,
    /// which the record has waited on since `since`.
    Waiting {
        identity: u64,
        since: DateTime<Utc>,
        pending: &'a PendingInput,
    },
}

impl Asked<'_> {
    /// The identity of the prompt asked for, read under the lane.
    fn identity(self, target: &TypeTarget) -> Result<u64, TypeRefusal> {
        match self {
            Self::Mirror(prompt_id) => mirror_identity(target, prompt_id),
            Self::Waiting {
                identity,
                since,
                pending,
            } => {
                let still = target
                    .sessions
                    .get(&target.session_id)
                    .is_some_and(|record| {
                        let record = lock(&record);
                        record.status_since == Some(since)
                            && record.pending_input.as_ref() == Some(pending)
                    });
                if still {
                    Ok(identity)
                } else {
                    Err(TypeRefusal::refused(PROMPT_GONE))
                }
            }
        }
    }
}

/// The answer to the prompt `asked`, typed within `ceiling`.
async fn answer_asked(
    target: &TypeTarget,
    asked: Asked<'_>,
    kind: &ChatAnswerKind,
    ceiling: Duration,
) -> Result<(), TypeRefusal> {
    let mut progress = Progress::default();
    match timeout(ceiling, run(target, asked, kind, &mut progress)).await {
        Ok(answered) => answered,
        Err(_) => Err(progress.expired()),
    }
}

/// How far an answer got: what its ceiling's refusal says.
#[derive(Default)]
struct Progress {
    /// The answer denies, then sends a message.
    deny: bool,
    /// A reading showed the answered prompt gone.
    gone: bool,
    /// The message's paste is typed.
    pasted: bool,
}

impl Progress {
    /// The refusal for an answer whose ceiling passed here.
    fn expired(&self) -> TypeRefusal {
        if self.pasted {
            TypeRefusal::left_in_box(NO_RESPONSE)
        } else if self.deny && self.gone {
            TypeRefusal::refused(DENIED_NOT_SENT)
        } else {
            TypeRefusal::refused(NO_RESPONSE)
        }
    }
}

/// The answer's steps within its ceiling, recording in `progress` how far
/// it got.
async fn run(
    target: &TypeTarget,
    asked: Asked<'_>,
    kind: &ChatAnswerKind,
    progress: &mut Progress,
) -> Result<(), TypeRefusal> {
    // An effort step waits out the step before it rather than refusing:
    // the stepper is clicked several times in a row.
    let turn = if matches!(kind, ChatAnswerKind::Adjust { .. }) {
        target
            .pty
            .typing()
            .take(Holder::ChatAnswer, SEND_LANE_WAIT)
            .await
            .map_err(TypeRefusal::busy)?
    } else {
        take_lane(target, Holder::ChatAnswer).await?
    };
    let mut reader = screen_reader(target);
    let identity = asked.identity(target)?;
    let reading = reader.current().await;
    let Some(shown) = shown_prompt(&reading)
        .filter(|prompt| prompt_identity(prompt) == identity)
        .cloned()
    else {
        return Err(TypeRefusal::refused(PROMPT_GONE));
    };
    let returns = in_agent_view_without_dialog(&reading);
    if !returns && in_agent_view(&reading) && matches!(kind, ChatAnswerKind::DenyWithText { .. }) {
        return Err(TypeRefusal::refused(DENY_IN_AGENT_VIEW));
    }
    let kind = checked(kind)?;
    let recipe = recipe_on(target, &shown, &kind)?;
    let (reading, shown) = if returns {
        let reading = return_to_main(target, &turn, &mut reader, reading).await?;
        let shown = still_shown(target, &shown, &reading, &kind, &recipe)?;
        (reading, shown)
    } else {
        (reading, shown)
    };
    // Read before the answer, while the screen still shows the choice.
    let restore = restore_message(&shown, &kind);
    let deny_text = match &kind {
        ChatAnswerKind::DenyWithText { text } => Some(text.as_str()),
        _ => None,
    };
    progress.deny = deny_text.is_some();
    let mut answerer = Answerer {
        target,
        turn: &turn,
        reader: &mut reader,
        answered: Answered {
            identity: prompt_identity(&shown),
            kind: shown.kind,
            pending: pending_input(target),
            moves_within_card: kind == ChatAnswerKind::Back,
        },
        cleared: false,
        progress: &mut *progress,
        restore,
    };
    answerer.type_recipe(&recipe, reading.chat).await?;
    if let Some(text) = deny_text {
        type_message_under(target, &turn, &mut reader, text, &mut progress.pasted).await?;
        // The next writer starts from the frame the Enter brought.
        reader.after_key().await;
    }
    Ok(())
}

/// The identity of the prompt the mirror shows as `prompt_id`.
fn mirror_identity(target: &TypeTarget, prompt_id: &str) -> Result<u64, TypeRefusal> {
    match target.mirror.current_prompt(&target.session_id) {
        Some((id, identity)) if id == prompt_id => Ok(identity),
        _ => Err(TypeRefusal::refused(PROMPT_GONE)),
    }
}

/// The prompt `reading` shows.
fn shown_prompt(reading: &Reading) -> Option<&ChatPrompt> {
    reading.chat.as_ref().and_then(|chat| chat.prompt.as_ref())
}

/// What the session's record says it waits for; `None` when nothing is
/// pending or the record is gone.
fn pending_input(target: &TypeTarget) -> Option<PendingInput> {
    let record = target.sessions.get(&target.session_id)?;
    let record = lock(&record);
    record.pending_input.clone()
}

/// Whether `reading` shows an agent's view.
fn in_agent_view(reading: &Reading) -> bool {
    reading
        .view
        .as_ref()
        .is_some_and(|view| view.agent_in_view.is_some())
}

/// Whether `reading` shows an agent's view with no dialog up, which in
/// practice is a Heads up notice for main: the keys must go to main first.
/// A dialog in an agent's view takes its keys where it is.
fn in_agent_view_without_dialog(reading: &Reading) -> bool {
    in_agent_view(reading) && reading.view.as_ref().is_some_and(|view| !view.dialog)
}

/// `kind` with its text as a chat send types it ([`check_typed_text`]).
fn checked(kind: &ChatAnswerKind) -> Result<ChatAnswerKind, TypeRefusal> {
    let mut kind = kind.clone();
    if let ChatAnswerKind::TypeSomething { text }
    | ChatAnswerKind::AllowWithText { text }
    | ChatAnswerKind::DenyWithText { text } = &mut kind
    {
        *text = check_typed_text(text).map_err(|why| TypeRefusal {
            code: INVALID_REQUEST,
            message: why.to_owned(),
        })?;
    }
    Ok(kind)
}

/// The plugin's recipe for `kind` on `prompt`.
fn recipe_on(
    target: &TypeTarget,
    prompt: &ChatPrompt,
    kind: &ChatAnswerKind,
) -> Result<AnswerRecipe, TypeRefusal> {
    recipe_for(&target.agent, prompt, kind).map_err(|refusal| {
        debug!(session_id = %target.session_id, ?refusal, ?kind, "chat answer: no recipe");
        recipe_refusal(refusal)
    })
}

/// The prompt main shows in `reading`, after the return, when it is still
/// the prompt `shown` checked in the agent's view ([`same_prompt`]).
fn still_shown(
    target: &TypeTarget,
    shown: &ChatPrompt,
    reading: &Reading,
    kind: &ChatAnswerKind,
    recipe: &AnswerRecipe,
) -> Result<ChatPrompt, TypeRefusal> {
    let same =
        shown_prompt(reading).filter(|main| same_prompt(&target.agent, main, shown, kind, recipe));
    let Some(main) = same else {
        debug!(session_id = %target.session_id, "chat answer: main shows another prompt after the return");
        return Err(TypeRefusal::refused(PROMPT_GONE));
    };
    Ok(main.clone())
}

/// Whether `main` is still the prompt `shown`: of the same kind, with
/// subjects that match ([`subjects_match`]: a clipped notice shows only
/// its leading title rows, or none), the same option labels in order when
/// both have options (a clipped notice has none), and giving `kind` the
/// same `recipe`.
fn same_prompt(
    agent: &AgentId,
    main: &ChatPrompt,
    shown: &ChatPrompt,
    kind: &ChatAnswerKind,
    recipe: &AnswerRecipe,
) -> bool {
    let labels = |prompt: &ChatPrompt| {
        prompt
            .options
            .iter()
            .map(|option| option.label.clone())
            .collect::<Vec<_>>()
    };
    main.kind == shown.kind
        && subjects_match(&main.subject, &shown.subject)
        && (main.options.is_empty() || shown.options.is_empty() || labels(main) == labels(shown))
        && recipe_for(agent, main, kind).as_ref() == Ok(recipe)
}

/// Whether two subjects may name one prompt: each with its runs of
/// whitespace collapsed to one space and trimmed, either is empty or one
/// starts with the other.
fn subjects_match(a: &str, b: &str) -> bool {
    let normal = |subject: &str| subject.split_whitespace().collect::<Vec<_>>().join(" ");
    let (a, b) = (normal(a), normal(b));
    a.is_empty() || b.is_empty() || a.starts_with(&b) || b.starts_with(&a)
}

/// The `Error` that answers a plugin's refusal to build a recipe.
fn recipe_refusal(refusal: AnswerRefusal) -> TypeRefusal {
    let (code, message) = match refusal {
        AnswerRefusal::TextEmpty => (INVALID_REQUEST, "the answer is empty".to_owned()),
        AnswerRefusal::ControlCharacter => (
            INVALID_REQUEST,
            "the answer holds a control character".to_owned(),
        ),
        AnswerRefusal::Unsupported => (
            CHAT_REFUSED,
            "this agent's prompts cannot be answered from the chat".to_owned(),
        ),
        AnswerRefusal::UnknownOption(number) => {
            (CHAT_REFUSED, format!("the prompt has no option {number}"))
        }
        AnswerRefusal::NotThisDialog => (CHAT_REFUSED, NOT_THIS_DIALOG.to_owned()),
        AnswerRefusal::TooManyOptions => (
            CHAT_REFUSED,
            "the option takes more than one key".to_owned(),
        ),
    };
    TypeRefusal { code, message }
}

/// The heading a Rewind choice screen's body starts with.
const RESTORE_HEADING: &str = "Restore to the point before you sent this message:";

/// The message a Restore takes the conversation back to before, and how long
/// ago it was sent when the screen shows its age row.
#[derive(Debug, PartialEq, Eq)]
struct Restore {
    message: String,
    age: Option<RestoreAge>,
}

/// The message a Restore takes the conversation back to before, when `kind`
/// answers Rewind's choice screen with one: the screen's first paragraph
/// names the message after its heading, and the second opens with its age. "Restore code" restores the code and
/// no conversation, and a Summarize, Never mind or close restores nothing.
fn restore_message(prompt: &ChatPrompt, kind: &ChatAnswerKind) -> Option<Restore> {
    let ChatAnswerKind::Option { number } = kind else {
        return None;
    };
    if prompt.kind != ChatPromptKind::Overlay || prompt.subject != "Rewind" {
        return None;
    }
    let option = prompt
        .options
        .iter()
        .find(|option| option.number == *number)?;
    let label = option.label.trim();
    if !label.starts_with("Restore") || label == "Restore code" {
        return None;
    }
    let (heading, quoted) = prompt.body.split_once('\n')?;
    if heading.trim() != RESTORE_HEADING {
        return None;
    }
    let mut paragraphs = quoted.split("\n\n");
    let message = paragraphs.next().unwrap_or(quoted);
    // Read now, while the screen shows the row.
    let read_at = Utc::now();
    let age = paragraphs
        .next()
        .and_then(|rest| rest.lines().next())
        .and_then(restore_age)
        .map(|(age, unit)| RestoreAge {
            age,
            unit,
            at: read_at,
        });
    // A wrapped message is joined with single spaces, as the transcript's
    // turn text reads.
    let message = message.split_whitespace().collect::<Vec<_>>().join(" ");
    (!message.is_empty()).then_some(Restore { message, age })
}

/// The time a Rewind choice screen's age row, `(52s ago)`, names in whole
/// seconds, minutes, hours or days, and the width of its unit: the row rounds
/// down to that unit.
fn restore_age(row: &str) -> Option<(Duration, Duration)> {
    let count = row.trim().strip_prefix('(')?.strip_suffix(" ago)")?;
    let unit = count.chars().last()?;
    let n: u64 = count[..count.len() - unit.len_utf8()].parse().ok()?;
    let seconds = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        _ => return None,
    };
    let age = n.checked_mul(seconds).map(Duration::from_secs)?;
    Some((age, Duration::from_secs(seconds)))
}

/// The chat screen `reading` shows, when the plugin could read one: `None`
/// with no chat reading, or with one that recognised nothing on the screen
/// (no box and no prompt).
fn readable(reading: Reading) -> Option<ChatScreen> {
    reading
        .chat
        .filter(|chat| chat.prompt.is_some() || chat.composer != ComposerState::Unknown)
}

/// Whether answering a prompt of `kind` answers the record's pending prompt
/// `pending`: a permission dialog a permission prompt, a question or its
/// review step a question, a plan its approval. A Heads up or a trust
/// dialog answers none.
fn answers(kind: &ChatPromptKind, pending: &PendingInput) -> bool {
    matches!(
        (kind, pending),
        (ChatPromptKind::Permission, PendingInput::Permission { .. })
            | (
                ChatPromptKind::Question | ChatPromptKind::Review,
                PendingInput::Question { .. }
            )
            | (ChatPromptKind::Plan, PendingInput::PlanApproval { .. })
    )
}

/// Whether `now` is the same question card at its next step — its next
/// question or its review — which the record still waits on when `answered`
/// is a question.
fn keeps_pending(answered: &ChatPromptKind, now: &ChatScreen) -> bool {
    *answered == ChatPromptKind::Question
        && now.prompt.as_ref().is_some_and(|prompt| {
            matches!(
                prompt.kind,
                ChatPromptKind::Question | ChatPromptKind::Review
            )
        })
}

/// Whether answering a question of `kind` leaves the card `pending` names
/// going on: the hook named several questions, so one answered is never the
/// card's end, whatever the screen shows after the key; its next question or
/// its review follows. A review answered, or a card of one question, ends it.
fn card_goes_on(kind: &ChatPromptKind, pending: &PendingInput) -> bool {
    *kind == ChatPromptKind::Question
        && matches!(pending, PendingInput::Question { questions } if questions.len() > 1)
}

/// Whether `now`, typed on `before`, holds `step`'s expectation; `gone` is
/// whether it shows the answered prompt gone.
fn step_holds(
    step: &RecipeStep,
    before: Option<&ChatScreen>,
    now: &ChatScreen,
    gone: bool,
) -> bool {
    match &step.expect {
        ScreenExpect::DialogGone => gone,
        // A repaint of the dialog as it was is not the step taken, and a
        // stale repaint that already reads the answer is not the text step
        // taken either.
        ScreenExpect::SameDialog | ScreenExpect::FieldReads(..) => {
            before != Some(now) && expect_holds(&step.expect, before, Some(now))
        }
        // A key that may do nothing: the same prompt up is enough.
        ScreenExpect::SameDialogMayStay => !gone && expect_holds(&step.expect, before, Some(now)),
        expect => expect_holds(expect, before, Some(now)),
    }
}

/// What a step's reading must show beyond the step's own expectation.
#[derive(Clone, Copy)]
enum Also<'a> {
    Nothing,
    /// A change from this reading, the one before the answer's first key:
    /// the last step of a recipe whose last expectation is no check.
    Moved(Option<&'a ChatScreen>),
    /// The box back and taking text: the denial before its message.
    BoxReady,
}

impl Also<'_> {
    /// Whether `now`, typed on `before`, shows what this asks for.
    fn holds(self, before: Option<&ChatScreen>, now: &ChatScreen) -> bool {
        match self {
            Self::Nothing => true,
            Self::Moved(first) => first != Some(now),
            Self::BoxReady => expect_holds(&ScreenExpect::ComposerReady, before, Some(now)),
        }
    }
}

/// The prompt an answer's keys are typed on.
struct Answered {
    identity: u64,
    kind: ChatPromptKind,
    /// The record's pending input just before the first key.
    pending: Option<PendingInput>,
    /// Whether the answer only moves within the card (Back), so that it
    /// answers nothing and clears no pending prompt.
    moves_within_card: bool,
}

/// An answer typing its recipe under its turn of the lane.
struct Answerer<'a> {
    target: &'a TypeTarget,
    turn: &'a TypingTurn,
    reader: &'a mut ScreenReader,
    answered: Answered,
    /// Whether the prompt has been seen gone and the clear run.
    cleared: bool,
    progress: &'a mut Progress,
    /// The Restore the answer picks, noted once its last key is typed.
    restore: Option<Restore>,
}

impl Answerer<'_> {
    /// Type `recipe`'s steps on the screen read as `first`; for a denial
    /// with a message, its last step must also bring the box back.
    async fn type_recipe(
        &mut self,
        recipe: &AnswerRecipe,
        first: Option<ChatScreen>,
    ) -> Result<(), TypeRefusal> {
        let mut before = first.clone();
        for (at, step) in recipe.steps.iter().enumerate() {
            let last = at + 1 == recipe.steps.len();
            let also = match (last, self.progress.deny, &step.expect) {
                (true, true, _) => Also::BoxReady,
                (true, false, ScreenExpect::Any | ScreenExpect::NoticeAnswered) => {
                    Also::Moved(first.as_ref())
                }
                _ => Also::Nothing,
            };
            if self.turn.owner_typed_since() {
                return Err(TypeRefusal::refused(OWNER_TYPED));
            }
            self.reader.arm();
            for key in &step.keys {
                self.turn.press(&self.target.pty, key.to_bytes());
            }
            if last {
                self.note_restore();
            }
            before = Some(self.settle_on(step, before.as_ref(), also).await?);
        }
        Ok(())
    }

    /// The last step's keys are typed: note the Restore they pick, once,
    /// whatever the screen shows next, since a screen that repaints late may
    /// still have taken it.
    fn note_restore(&mut self) {
        if let Some(restore) = self.restore.take() {
            self.target
                .mirror
                .note_restore(&self.target.session_id, &restore.message, restore.age);
        }
    }

    /// Wait up to [`KEY_WAIT`] for a readable settled reading that holds
    /// `step`'s expectation, typed on `before`, and `also`; the screen it
    /// shows.
    async fn settle_on(
        &mut self,
        step: &RecipeStep,
        before: Option<&ChatScreen>,
        also: Also<'_>,
    ) -> Result<ChatScreen, TypeRefusal> {
        let deadline = Instant::now() + KEY_WAIT;
        let box_ready = matches!(also, Also::BoxReady);
        while let Some(reading) = self.reader.next_before(deadline).await {
            let Some(now) = readable(reading) else {
                continue;
            };
            let gone = self.gone(&now);
            if gone {
                self.progress.gone = true;
                self.clear_once(&now);
            }
            if box_ready && gone && now.prompt.is_some() {
                debug!(session_id = %self.target.session_id, "chat answer: another prompt came up after the denial");
                return Err(TypeRefusal::refused(DENIED_NOT_SENT));
            }
            if step_holds(step, before, &now, gone) && also.holds(before, &now) {
                return Ok(now);
            }
        }
        if step.expect == ScreenExpect::SameDialogMayStay
            && let Some(now) = readable(self.reader.read())
            && !self.gone(&now)
            && step_holds(step, before, &now, false)
            && also.holds(before, &now)
        {
            // The key did nothing, so no reading came: the screen as it stands.
            return Ok(now);
        }
        debug!(session_id = %self.target.session_id, ?step, "chat answer: the screen did not move as expected");
        let why = if box_ready && self.progress.gone {
            DENIED_NOT_SENT
        } else {
            NOT_TAKEN
        };
        Err(TypeRefusal::refused(why))
    }

    /// Whether `now` shows the answered prompt gone: no prompt and no
    /// dialog, or a prompt that is another one.
    fn gone(&self, now: &ChatScreen) -> bool {
        match &now.prompt {
            Some(prompt) => prompt_identity(prompt) != self.answered.identity,
            None => now.composer != ComposerState::Dialog,
        }
    }

    /// The first time the prompt is seen gone, clear the record's pending
    /// prompt, when it is of the answered prompt's kind and is still the one
    /// pending before the first key, or came while none was. A question's
    /// card moving to its next question or its review is that same question
    /// still pending, so it clears nothing ([`keeps_pending`]). An answer
    /// that only moves within the card ([`Answered::moves_within_card`])
    /// clears nothing, whatever the screen shows after its key.
    fn clear_once(&mut self, now: &ChatScreen) {
        if self.cleared
            || self.answered.moves_within_card
            || keeps_pending(&self.answered.kind, now)
        {
            return;
        }
        self.cleared = true;
        let kind = self.answered.kind.clone();
        let captured = self.answered.pending.take();
        self.target.sessions.clear_answered_prompt_if(
            &self.target.session_id,
            "chat answer",
            |record| {
                record.pending_input.as_ref().is_some_and(|pending| {
                    answers(&kind, pending)
                        && (captured.is_none() || record.pending_input == captured)
                        && !card_goes_on(&kind, pending)
                })
            },
        );
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::{restore_message, same_prompt, step_holds};
    use crate::screen::dialogs::recipe_for;
    use agent_api::{Key, RecipeStep, ScreenExpect};
    use protocol::{
        ChatAnswerKind, ChatOption, ChatPrompt, ChatPromptKind, ChatScreen, ComposerState,
    };
    use std::time::Duration;

    /// The body of the 2.1.330 capture's choice screen for a message with
    /// code changes: its heading and the quoted message, then the lines that
    /// follow.
    const CODE_BODY: &str = "Restore to the point before you sent this message:\n\
                             WRITEFILE please create cats.md\n\n\
                             (52s ago)\n\
                             The conversation goes back to before this message.\n\
                             The code will be restored -3 in cats.md.";
    /// The choice screen's options, in order.
    const CODE_LABELS: [&str; 7] = [
        "Restore code and conversation",
        "Restore conversation",
        "Restore code",
        "Summarize from here",
        "Summarize up to here",
        "Never mind",
        "Close",
    ];

    /// A Rewind choice screen's prompt with `body` and `labels`.
    fn rewind_prompt(body: &str, labels: &[&str]) -> ChatPrompt {
        ChatPrompt {
            id: "p-rewind".to_owned(),
            kind: ChatPromptKind::Overlay,
            subject: "Rewind".to_owned(),
            body: body.to_owned(),
            options: labels
                .iter()
                .enumerate()
                .map(|(at, label)| ChatOption {
                    number: u32::try_from(at + 1).expect("few options"),
                    label: (*label).to_owned(),
                    description: None,
                    selected: false,
                })
                .collect(),
            questions: Vec::new(),
            can_amend: false,
            always_allow_tip: None,
            multi: false,
            cursor: None,
            adjust: None,
            preview: None,
        }
    }

    /// A Heads up prompt titled `subject` with `labels` as its options.
    fn heads_up(subject: &str, labels: &[&str]) -> ChatPrompt {
        ChatPrompt {
            id: "p-heads-up".to_owned(),
            kind: ChatPromptKind::HeadsUp,
            subject: subject.to_owned(),
            body: String::new(),
            ..rewind_prompt("", labels)
        }
    }

    /// Whether `main` is still `shown` for `kind`, with `shown`'s own
    /// recipe.
    fn still_same(main: &ChatPrompt, shown: &ChatPrompt, kind: &ChatAnswerKind) -> bool {
        let agent = agent_registry::default_agent();
        let recipe = recipe_for(&agent, shown, kind).expect("the shown prompt has a recipe");
        same_prompt(&agent, main, shown, kind, &recipe)
    }

    const OFFER: [&str; 3] = ["Learn more", "Knew this already", "Dismiss"];

    /// A repaint of a screen that already reads the answer is not the text
    /// step taken: the `Working · Ns` clock ticks the screen every second, and
    /// a stale reading that already reads the answer would otherwise pass the
    /// step and let its Enter send a mixed answer.
    #[test]
    fn a_repaint_that_already_reads_the_answer_is_not_the_step_taken() {
        let screen = |label: &str| ChatScreen {
            composer: ComposerState::Dialog,
            prompt: Some(ChatPrompt {
                options: vec![ChatOption {
                    number: 3,
                    label: label.to_owned(),
                    description: None,
                    selected: true,
                }],
                multi: true,
                ..rewind_prompt("", &[])
            }),
        };
        let step = RecipeStep {
            keys: vec![Key::Text("yes".to_owned())],
            expect: ScreenExpect::FieldReads(3, "yes".to_owned()),
        };
        let read = screen("yes");
        assert!(
            !step_holds(&step, Some(&read), &read, false),
            "a repaint that already reads the answer is not the step taken"
        );
        let mixed = screen("yesyes");
        assert!(
            !step_holds(&step, Some(&read), &mixed, false),
            "a field holding older text does not hold"
        );
    }

    #[test]
    fn a_clipped_notice_is_not_its_revealed_self() {
        let clipped = heads_up("Heads up · The nightly sync job", &[]);
        let revealed = heads_up("", &OFFER);
        assert!(!still_same(&revealed, &clipped, &ChatAnswerKind::Reveal));
    }

    #[test]
    fn a_clipped_notice_matches_a_longer_title_of_its_own() {
        let shown = heads_up("Heads up · The nightly sync job you set up earlier", &[]);
        let main = heads_up(
            "Heads up ·  The nightly sync job you set up earlier\n copies every note in this folder,",
            &[],
        );
        assert!(still_same(&main, &shown, &ChatAnswerKind::Reveal));
        assert!(still_same(&shown, &main, &ChatAnswerKind::Reveal));
    }

    #[test]
    fn notices_whose_choices_differ_are_not_one() {
        let offer = heads_up("Heads up · The nightly sync job", &OFFER);
        let explanation = heads_up(
            "Heads up · The nightly sync job",
            &["Got it", "Chat in main session", "Dismiss"],
        );
        assert!(!still_same(&explanation, &offer, &option(1)));
        assert!(still_same(&offer, &offer, &option(1)));
    }

    fn option(number: u32) -> ChatAnswerKind {
        ChatAnswerKind::Option { number }
    }

    #[test]
    fn a_restore_of_the_conversation_names_the_message() {
        let prompt = rewind_prompt(CODE_BODY, &CODE_LABELS);
        for number in [1, 2] {
            assert_eq!(
                restore_message(&prompt, &option(number))
                    .map(|restore| restore.message)
                    .as_deref(),
                Some("WRITEFILE please create cats.md"),
                "option {number}"
            );
        }
    }

    #[test]
    fn a_restore_of_the_code_alone_and_the_other_answers_name_nothing() {
        let prompt = rewind_prompt(CODE_BODY, &CODE_LABELS);
        for number in 3..=7 {
            assert_eq!(
                restore_message(&prompt, &option(number)),
                None,
                "option {number}"
            );
        }
    }

    #[test]
    fn a_restored_message_reads_with_single_spaces() {
        let body = "Restore to the point before you sent this message:\n\
                    WRITEFILE  please   create cats.md\n\n\
                    (1m ago)";
        let prompt = rewind_prompt(body, &CODE_LABELS);
        assert_eq!(
            restore_message(&prompt, &option(2))
                .map(|restore| restore.message)
                .as_deref(),
            Some("WRITEFILE please create cats.md")
        );
    }

    #[test]
    fn restore_message_returns_the_age_row() {
        let age = |body: &str| {
            restore_message(&rewind_prompt(body, &CODE_LABELS), &option(2))
                .expect("the restore names a message")
                .age
                .map(|age| (age.age, age.unit))
        };
        let secs = Duration::from_secs;
        assert_eq!(age(CODE_BODY), Some((secs(52), secs(1))));
        let heading =
            "Restore to the point before you sent this message:\nWRITEFILE please create cats.md";
        assert_eq!(
            age(&format!("{heading}\n\n(2m ago)")),
            Some((secs(120), secs(60)))
        );
        assert_eq!(
            age(&format!("{heading}\n\n(3h ago)")),
            Some((secs(10_800), secs(3_600)))
        );
        assert_eq!(
            age(&format!("{heading}\n\n(1d ago)")),
            Some((Duration::from_hours(24), Duration::from_hours(24)))
        );
        assert_eq!(age(heading), None, "no age row");
        assert_eq!(age(&format!("{heading}\n\n(soon ago)")), None, "no count");
    }

    #[test]
    fn a_prompt_that_is_no_rewind_choice_names_nothing() {
        let mut subject = rewind_prompt(CODE_BODY, &CODE_LABELS);
        subject.subject = "Heads up".to_owned();
        assert_eq!(restore_message(&subject, &option(1)), None);

        let mut kind = rewind_prompt(CODE_BODY, &CODE_LABELS);
        kind.kind = ChatPromptKind::Question;
        assert_eq!(restore_message(&kind, &option(1)), None);

        let body = rewind_prompt("Some other body", &CODE_LABELS);
        assert_eq!(
            restore_message(&body, &option(1)),
            None,
            "a body without the heading names no message"
        );

        let prompt = rewind_prompt(CODE_BODY, &CODE_LABELS);
        assert_eq!(restore_message(&prompt, &ChatAnswerKind::Submit), None);
        assert_eq!(restore_message(&prompt, &option(0)), None, "no such option");
    }
}
