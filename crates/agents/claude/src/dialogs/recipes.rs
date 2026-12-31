//! Turns an answer to a prompt into the keys that give it.

use agent_api::{AnswerRecipe, AnswerRefusal, Key, RecipeStep, ScreenExpect};
use protocol::{ChatAnswerKind, ChatOption, ChatPrompt, ChatPromptKind};

use super::TYPE_SOMETHING;
use super::model_picker::MORE_MODELS;
use super::overlay::overlay_recipe;

/// The label of the plan option a plan's feedback is typed into, before
/// any text replaces it.
const PLAN_FEEDBACK_LABEL: &str = "Tell Claude what to change";

/// The keys that give `answer` to `prompt`.
pub(crate) fn recipe(
    prompt: &ChatPrompt,
    answer: &ChatAnswerKind,
) -> Result<AnswerRecipe, AnswerRefusal> {
    if let ChatAnswerKind::Adjust { raise } = answer {
        return adjust_recipe(prompt, *raise);
    }
    if *answer == ChatAnswerKind::Reveal {
        return reveal_recipe(prompt);
    }
    match prompt.kind {
        ChatPromptKind::Question => return question_recipe(prompt, answer),
        ChatPromptKind::Review => return review_recipe(prompt, answer),
        ChatPromptKind::ModelPicker => return picker_recipe(prompt, answer),
        ChatPromptKind::Overlay => return overlay_recipe(prompt, answer),
        ChatPromptKind::McpServer if prompt.multi => return mcp_servers_recipe(prompt, answer),
        ChatPromptKind::Permission
        | ChatPromptKind::Plan
        | ChatPromptKind::Trust
        | ChatPromptKind::McpServer
        | ChatPromptKind::HeadsUp
        | ChatPromptKind::Confirm => {}
        ChatPromptKind::Unknown => return Err(AnswerRefusal::Unsupported),
    }
    if field_focused(prompt) {
        return match answer {
            ChatAnswerKind::TypeSomething { text } if prompt.kind == ChatPromptKind::Plan => {
                typed_text(text, ScreenExpect::Any).map(|steps| AnswerRecipe {
                    steps: steps.into(),
                })
            }
            _ => Err(AnswerRefusal::NotThisDialog),
        };
    }
    match answer {
        ChatAnswerKind::Option { number } => option_recipe(prompt, *number),
        ChatAnswerKind::AllowWithText { text } => allow_with_text(prompt, text),
        ChatAnswerKind::DenyWithText { text } => deny_with_text(prompt, text),
        ChatAnswerKind::TypeSomething { text } => plan_feedback(prompt, text),
        _ => Err(AnswerRefusal::NotThisDialog),
    }
}

/// The number of a plan's feedback option: the one labelled
/// [`PLAN_FEEDBACK_LABEL`], else the last option when the cursor is on it
/// (its label replaced by the text typed so far).
fn feedback_option(prompt: &ChatPrompt) -> Option<u32> {
    if prompt.kind != ChatPromptKind::Plan {
        return None;
    }
    if let Some(option) = prompt
        .options
        .iter()
        .find(|option| option.label == PLAN_FEEDBACK_LABEL)
    {
        return Some(option.number);
    }
    let last = prompt.options.last()?;
    (prompt.cursor == Some(last.number)).then_some(last.number)
}

/// Whether a text field has the keyboard, so a digit would be typed into
/// it: a plan with the cursor on its feedback option, or a permission
/// dialog whose option 1 was turned into its amend field.
fn field_focused(prompt: &ChatPrompt) -> bool {
    match prompt.kind {
        ChatPromptKind::Plan => prompt.cursor.is_some() && prompt.cursor == feedback_option(prompt),
        ChatPromptKind::Permission => !prompt.can_amend && prompt.cursor == Some(1),
        _ => false,
    }
}

/// The steps that type `text` into a focused field and send it, the Enter
/// waiting for `entered`.
///
/// The Enter is a step of its own, typed once a reading shows the text in
/// the field: Claude Code reads text and an Enter that reach it in one input
/// chunk as a paste, and a paste's Enter is a newline in the field.
fn typed_text(text: &str, entered: ScreenExpect) -> Result<[RecipeStep; 2], AnswerRefusal> {
    check_field_text(text)?;
    Ok([
        RecipeStep {
            keys: vec![Key::Text(text.to_owned())],
            expect: ScreenExpect::SameDialog,
        },
        RecipeStep {
            keys: vec![Key::Enter],
            expect: entered,
        },
    ])
}

/// Whether `text` may be typed into a field as keys: not empty, and with no
/// control character, a newline or a tab included, since each would act as
/// a key.
fn check_field_text(text: &str) -> Result<(), AnswerRefusal> {
    if text.trim().is_empty() {
        return Err(AnswerRefusal::TextEmpty);
    }
    if text.chars().any(char::is_control) {
        return Err(AnswerRefusal::ControlCharacter);
    }
    Ok(())
}

/// Bringing a clipped Heads up's choices on screen: ctrl+x and Tab in one
/// write (a bare ctrl+x is a chord prefix that swallows the next key), which
/// focuses the notice and scrolls it to its key row. Only a Heads up with no
/// options, the clipped state, takes it.
fn reveal_recipe(prompt: &ChatPrompt) -> Result<AnswerRecipe, AnswerRefusal> {
    if prompt.kind != ChatPromptKind::HeadsUp || !prompt.options.is_empty() {
        return Err(AnswerRefusal::NotThisDialog);
    }
    Ok(one_step(
        vec![Key::CtrlX, Key::Tab],
        ScreenExpect::OptionsShown,
    ))
}

/// A recipe of one step.
pub(super) fn one_step(keys: Vec<Key>, expect: ScreenExpect) -> AnswerRecipe {
    AnswerRecipe {
        steps: vec![RecipeStep { keys, expect }],
    }
}

/// The digit key of option `number` of `prompt`.
fn digit_for(prompt: &ChatPrompt, number: u32) -> Result<Key, AnswerRefusal> {
    if !prompt.options.iter().any(|option| option.number == number) {
        return Err(AnswerRefusal::UnknownOption(number));
    }
    Key::digit(number).ok_or(AnswerRefusal::TooManyOptions)
}

/// Choosing option `number`: its digit, or on a trust, new-MCP-server or
/// confirm dialog, the arrows to it and Enter.
fn option_recipe(prompt: &ChatPrompt, number: u32) -> Result<AnswerRecipe, AnswerRefusal> {
    if matches!(
        prompt.kind,
        ChatPromptKind::Trust | ChatPromptKind::McpServer | ChatPromptKind::Confirm
    ) {
        return trust_recipe(prompt, number);
    }
    if feedback_option(prompt) == Some(number) {
        return Err(AnswerRefusal::NotThisDialog);
    }
    // A Heads up may stay up when a digit is taken, but the box must not be
    // left holding the digit as text.
    let expect = if prompt.kind == ChatPromptKind::HeadsUp {
        ScreenExpect::NoticeAnswered
    } else {
        ScreenExpect::DialogGone
    };
    Ok(one_step(vec![digit_for(prompt, number)?], expect))
}

/// The key that picks the highlighted model for this session only.
const SESSION_ONLY_KEY: &str = "s";

/// Picking a model row of the `/model` picker for this session alone: the
/// arrows to its row, then `s`, which closes the picker or opens the Switch
/// model? dialog. Never Enter (it saves the default), a digit, or Left and
/// Right (they move the effort, which only [`adjust_recipe`] does). The More
/// models row is refused.
fn picker_recipe(
    prompt: &ChatPrompt,
    answer: &ChatAnswerKind,
) -> Result<AnswerRecipe, AnswerRefusal> {
    let ChatAnswerKind::Option { number } = answer else {
        return Err(AnswerRefusal::NotThisDialog);
    };
    let more_models = prompt
        .options
        .iter()
        .any(|option| option.number == *number && option.label == MORE_MODELS);
    if more_models {
        return Err(AnswerRefusal::NotThisDialog);
    }
    let mut steps: Vec<RecipeStep> = cursor_move(prompt, *number)?.into_iter().collect();
    steps.push(RecipeStep {
        keys: vec![Key::Text(SESSION_ONLY_KEY.to_owned())],
        expect: ScreenExpect::Any,
    });
    Ok(AnswerRecipe { steps })
}

/// Stepping the `/model` picker's effort one level: Right raises it, Left
/// lowers it, and the picker stays up (at either end the key changes
/// nothing). Never Enter. Refused on a picker without an effort row, and on
/// any other prompt, which has no row to adjust.
fn adjust_recipe(prompt: &ChatPrompt, raise: bool) -> Result<AnswerRecipe, AnswerRefusal> {
    if prompt.kind != ChatPromptKind::ModelPicker {
        return Err(AnswerRefusal::Unsupported);
    }
    if prompt.adjust.is_none() {
        return Err(AnswerRefusal::NotThisDialog);
    }
    let key = if raise { Key::Right } else { Key::Left };
    Ok(one_step(vec![key], ScreenExpect::SameDialogMayStay))
}

/// Moving a trust or new-MCP-server dialog's cursor from where the reading
/// shows it to option `number`, then Enter.
fn trust_recipe(prompt: &ChatPrompt, number: u32) -> Result<AnswerRecipe, AnswerRefusal> {
    let mut steps: Vec<RecipeStep> = cursor_move(prompt, number)?.into_iter().collect();
    steps.push(RecipeStep {
        keys: vec![Key::Enter],
        expect: ScreenExpect::DialogGone,
    });
    Ok(AnswerRecipe { steps })
}

/// The arrows that move the cursor from the option the reading shows it on
/// to option `number`, as one step waiting for the cursor there; `None`
/// when it is already there.
pub(super) fn cursor_move(
    prompt: &ChatPrompt,
    number: u32,
) -> Result<Option<RecipeStep>, AnswerRefusal> {
    let position = |wanted: u32| {
        prompt
            .options
            .iter()
            .position(|option| option.number == wanted)
    };
    let target = position(number).ok_or(AnswerRefusal::UnknownOption(number))?;
    let cursor = prompt
        .cursor
        .and_then(position)
        .ok_or(AnswerRefusal::NotThisDialog)?;
    if target == cursor {
        return Ok(None);
    }
    let key = if target > cursor { Key::Down } else { Key::Up };
    Ok(Some(RecipeStep {
        keys: vec![key; target.abs_diff(cursor)],
        expect: ScreenExpect::OptionSelected(number),
    }))
}

/// The keys that give `answer` to the dialog for several new MCP servers,
/// whose rows take no digit: a toggle moves the cursor to the server's row
/// and presses Space; Submit moves it to `Enable selected` and presses
/// Enter. Esc (reject all) is not offered, nor is any other answer.
fn mcp_servers_recipe(
    prompt: &ChatPrompt,
    answer: &ChatAnswerKind,
) -> Result<AnswerRecipe, AnswerRefusal> {
    let (target, last) = match answer {
        ChatAnswerKind::Toggle { number } => {
            let option = prompt
                .options
                .iter()
                .find(|option| option.number == *number)
                .ok_or(AnswerRefusal::UnknownOption(*number))?;
            let space = RecipeStep {
                keys: vec![Key::Text(" ".to_owned())],
                expect: ScreenExpect::OptionTicked(*number, !option.selected),
            };
            (*number, space)
        }
        ChatAnswerKind::Submit => {
            let enter = RecipeStep {
                keys: vec![Key::Enter],
                expect: ScreenExpect::DialogGone,
            };
            (enable_row(prompt), enter)
        }
        _ => return Err(AnswerRefusal::NotThisDialog),
    };
    let mut steps: Vec<RecipeStep> = server_row_move(prompt, target)?.into_iter().collect();
    steps.push(last);
    Ok(AnswerRecipe { steps })
}

/// The number a multi-server MCP reading gives `Enable selected`: the one
/// after its last server's.
fn enable_row(prompt: &ChatPrompt) -> u32 {
    prompt.options.last().map_or(1, |option| option.number + 1)
}

/// The arrows that move a multi-server MCP dialog's cursor from the row the
/// reading shows it on to row `number` (a server, or `Enable selected`), as
/// one step waiting for the cursor there; `None` when it is already there.
/// The rows are numbered in screen order from 1, so their distance is their
/// numbers'. Up from the first server would wrap to the last, so no move
/// goes past either end.
fn server_row_move(prompt: &ChatPrompt, number: u32) -> Result<Option<RecipeStep>, AnswerRefusal> {
    let cursor = prompt
        .cursor
        .filter(|cursor| (1..=enable_row(prompt)).contains(cursor))
        .ok_or(AnswerRefusal::NotThisDialog)?;
    if cursor == number {
        return Ok(None);
    }
    let key = if number > cursor { Key::Down } else { Key::Up };
    let count =
        usize::try_from(number.abs_diff(cursor)).map_err(|_| AnswerRefusal::NotThisDialog)?;
    Ok(Some(RecipeStep {
        keys: vec![key; count],
        expect: ScreenExpect::OptionSelected(number),
    }))
}

/// The keys that give `answer` to an `AskUserQuestion` step. A digit picks
/// a single-choice option (and moves on) or ticks a multi-select one; the
/// arrows move between questions. While the cursor is on the `Type
/// something` option every printable key goes into its field, so only
/// `Submit` and `TypeSomething` are built then. A step whose options carry
/// previews is answered by [`preview_recipe`].
fn question_recipe(
    prompt: &ChatPrompt,
    answer: &ChatAnswerKind,
) -> Result<AnswerRecipe, AnswerRefusal> {
    if prompt.preview.is_some() {
        return preview_recipe(prompt, answer);
    }
    let field_focused = prompt.cursor.is_some() && prompt.cursor == type_something_option(prompt);
    let keeps_field = matches!(
        answer,
        ChatAnswerKind::Submit | ChatAnswerKind::TypeSomething { .. }
    );
    if field_focused && !keeps_field {
        return Err(AnswerRefusal::NotThisDialog);
    }
    match answer {
        ChatAnswerKind::Option { number } if !prompt.multi => {
            if type_something_option(prompt) == Some(*number) {
                return Err(AnswerRefusal::NotThisDialog);
            }
            Ok(one_step(
                vec![digit_for(prompt, *number)?],
                ScreenExpect::Any,
            ))
        }
        ChatAnswerKind::Toggle { number } if prompt.multi => toggle(prompt, *number),
        ChatAnswerKind::Submit if prompt.multi => submit_multi(prompt),
        ChatAnswerKind::TypeSomething { text } => type_something(prompt, text),
        ChatAnswerKind::Back => Ok(one_step(vec![Key::Left], ScreenExpect::Any)),
        ChatAnswerKind::Skip => Ok(one_step(vec![Key::Right], ScreenExpect::Any)),
        _ => Err(AnswerRefusal::NotThisDialog),
    }
}

/// The keys that pick option `number` of a question step whose options carry
/// previews, where a digit only moves the cursor and no option is a `Type
/// something` field: the arrows to the option, waiting for the cursor there,
/// then Enter, waiting for the step to close. Nothing else is answered on
/// such a step.
fn preview_recipe(
    prompt: &ChatPrompt,
    answer: &ChatAnswerKind,
) -> Result<AnswerRecipe, AnswerRefusal> {
    let ChatAnswerKind::Option { number } = answer else {
        return Err(AnswerRefusal::NotThisDialog);
    };
    if prompt.multi {
        return Err(AnswerRefusal::NotThisDialog);
    }
    let mut steps: Vec<RecipeStep> = cursor_move(prompt, *number)?.into_iter().collect();
    steps.push(RecipeStep {
        keys: vec![Key::Enter],
        expect: ScreenExpect::DialogGone,
    });
    Ok(AnswerRecipe { steps })
}

/// The number of a question's `Type something` option: always its last
/// option, whose label becomes the typed text once there is some.
fn type_something_option(prompt: &ChatPrompt) -> Option<u32> {
    prompt.options.last().map(|option| option.number)
}

/// Ticking or unticking option `number` of a multi-select question.
fn toggle(prompt: &ChatPrompt, number: u32) -> Result<AnswerRecipe, AnswerRefusal> {
    let option = prompt
        .options
        .iter()
        .find(|option| option.number == number)
        .ok_or(AnswerRefusal::UnknownOption(number))?;
    Ok(one_step(
        vec![digit_for(prompt, number)?],
        ScreenExpect::OptionTicked(number, !option.selected),
    ))
}

/// Submitting a multi-select question: Down from the cursor's option past
/// the options below it to the `Next` row, then Enter.
fn submit_multi(prompt: &ChatPrompt) -> Result<AnswerRecipe, AnswerRefusal> {
    let cursor = prompt.cursor.ok_or(AnswerRefusal::NotThisDialog)?;
    let below = prompt
        .options
        .iter()
        .skip_while(|option| option.number != cursor)
        .skip(1)
        .count();
    Ok(AnswerRecipe {
        steps: vec![
            RecipeStep {
                keys: vec![Key::Down; below + 1],
                expect: ScreenExpect::SameDialog,
            },
            RecipeStep {
                keys: vec![Key::Enter],
                expect: ScreenExpect::Any,
            },
        ],
    })
}

/// Answering a question with text: the cursor moved to the `Type something`
/// option, the field emptied, then the text. A single-choice question takes
/// it with Enter ([`typed_in_field`]). On a multi-select question the text
/// ticks the option and the question stays up for more ticks and its
/// `Submit` ([`submit_multi`]); an Enter on the field would only untick it.
/// Up then moves the cursor off the field, where a digit would be typed as
/// text, so the other options' digits tick them again.
///
/// The field is emptied with `A`, Backspace and one ctrl+u per drawn row of
/// text it already holds ([`field_rows`]): an earlier answer, shown again
/// when the card comes back to the question, with the text cursor at its end.
/// ctrl+u deletes one drawn row. `A` goes first because the vim editor mode
/// reads raw keys as commands in NORMAL mode, and `A` enters INSERT at the
/// end of the text; without vim, or in INSERT, `A` types the letter and the
/// Backspace takes it back.
///
/// The emptying steps hold on the same dialog, or on the screen as it stands
/// when a key changed nothing: vim's `A` changes only the footer, which the
/// parsed screen does not carry, and a Backspace in an empty field draws
/// nothing. The text step waits for the field to read exactly the typed text
/// ([`ScreenExpect::FieldReads`]): text left past the cursor survives the
/// emptying, and a field that reads more than the answer stops the recipe
/// before its Enter or tick would send a mixed answer.
fn type_something(prompt: &ChatPrompt, text: &str) -> Result<AnswerRecipe, AnswerRefusal> {
    check_field_text(text)?;
    let field = prompt.options.last().ok_or(AnswerRefusal::NotThisDialog)?;
    let mut steps: Vec<RecipeStep> = cursor_move(prompt, field.number)?.into_iter().collect();
    let emptying = [Key::Text("A".to_owned()), Key::Backspace]
        .into_iter()
        .chain(std::iter::repeat_n(Key::ClearLine, field_rows(field)));
    steps.extend(emptying.map(|key| RecipeStep {
        keys: vec![key],
        expect: ScreenExpect::SameDialogMayStay,
    }));
    if !prompt.multi {
        steps.extend(typed_in_field(field.number, text));
        return Ok(AnswerRecipe { steps });
    }
    let above = prompt
        .options
        .iter()
        .rev()
        .nth(1)
        .ok_or(AnswerRefusal::NotThisDialog)?;
    steps.extend([
        RecipeStep {
            keys: vec![Key::Text(text.to_owned())],
            expect: ScreenExpect::FieldReads(field.number, text.to_owned()),
        },
        RecipeStep {
            keys: vec![Key::Up],
            expect: ScreenExpect::OptionSelected(above.number),
        },
    ]);
    Ok(AnswerRecipe { steps })
}

/// The text typed into `field`, and the Enter that sends a single-choice
/// answer once the field reads it; a field that reads anything else stops
/// the recipe before the Enter.
fn typed_in_field(field: u32, text: &str) -> [RecipeStep; 2] {
    [
        RecipeStep {
            keys: vec![Key::Text(text.to_owned())],
            expect: ScreenExpect::FieldReads(field, text.to_owned()),
        },
        RecipeStep {
            keys: vec![Key::Enter],
            expect: ScreenExpect::Any,
        },
    ]
}

/// How many drawn rows the `Type something` option `field` holds text on:
/// none while it shows its label; else its label's row and the rows the
/// reader joined into its description, counted against the shortest a
/// wrapped row can be, the label row's length less the longest word (a word
/// that does not fit moves down whole), so the count is never short.
pub(super) fn field_rows(field: &ChatOption) -> usize {
    if field.label == TYPE_SOMETHING {
        return 0;
    }
    let Some(rest) = field.description.as_deref() else {
        return 1;
    };
    let longest = field
        .label
        .split_whitespace()
        .chain(rest.split_whitespace())
        .map(|word| word.chars().count())
        .max()
        .unwrap_or(0);
    let shortest_row = field.label.chars().count().saturating_sub(longest).max(1);
    1 + rest.chars().count().div_ceil(shortest_row)
}

/// The review step: an option's digit submits or cancels the answers, and
/// the left arrow returns to the last question.
fn review_recipe(
    prompt: &ChatPrompt,
    answer: &ChatAnswerKind,
) -> Result<AnswerRecipe, AnswerRefusal> {
    match answer {
        ChatAnswerKind::Option { number } => Ok(one_step(
            vec![digit_for(prompt, *number)?],
            ScreenExpect::DialogGone,
        )),
        ChatAnswerKind::Back => Ok(one_step(vec![Key::Left], ScreenExpect::Any)),
        _ => Err(AnswerRefusal::NotThisDialog),
    }
}

/// Allowing with a message: Tab, with the cursor on option 1, turns it into
/// a field, then the text and Enter ([`typed_text`]).
fn allow_with_text(prompt: &ChatPrompt, text: &str) -> Result<AnswerRecipe, AnswerRefusal> {
    if prompt.kind != ChatPromptKind::Permission || !prompt.can_amend || prompt.cursor != Some(1) {
        return Err(AnswerRefusal::NotThisDialog);
    }
    let typed = typed_text(text, ScreenExpect::DialogGone)?;
    let mut steps = vec![RecipeStep {
        keys: vec![Key::Tab],
        expect: ScreenExpect::SameDialog,
    }];
    steps.extend(typed);
    Ok(AnswerRecipe { steps })
}

/// Denying with a message: the digit of the last option labelled `No`; the
/// message is sent once the input box is back, outside the recipe.
fn deny_with_text(prompt: &ChatPrompt, text: &str) -> Result<AnswerRecipe, AnswerRefusal> {
    if prompt.kind != ChatPromptKind::Permission {
        return Err(AnswerRefusal::NotThisDialog);
    }
    if text.trim().is_empty() {
        return Err(AnswerRefusal::TextEmpty);
    }
    let no = prompt
        .options
        .iter()
        .rev()
        .find(|option| option.label == "No")
        .ok_or(AnswerRefusal::NotThisDialog)?;
    Ok(one_step(
        vec![digit_for(prompt, no.number)?],
        ScreenExpect::DialogGone,
    ))
}

/// A plan's feedback: the feedback option's digit turns it into a field,
/// then the text and Enter ([`typed_text`]).
fn plan_feedback(prompt: &ChatPrompt, text: &str) -> Result<AnswerRecipe, AnswerRefusal> {
    let feedback = feedback_option(prompt).ok_or(AnswerRefusal::NotThisDialog)?;
    let typed = typed_text(text, ScreenExpect::Any)?;
    let mut steps = vec![RecipeStep {
        keys: vec![digit_for(prompt, feedback)?],
        expect: ScreenExpect::SameDialog,
    }];
    steps.extend(typed);
    Ok(AnswerRecipe { steps })
}
