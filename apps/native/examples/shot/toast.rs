//! The toast shots: permission and question cards, and their capture.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{Context as _, Result};
use chrono::Utc;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, IntoElement, Render, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, size,
};
use rustling_tulip_native::offscreen::show_cloaked;
use rustling_tulip_native::target::HostKey;
use rustling_tulip_native::ui_theme::theme;
use rustling_tulip_native::{
    AppToast, AppToastKind, AskBlock, AskBox, AskChoice, CardText, TOAST_CARD_WIDTH, TextInput,
    ToastPresses, TypedRow, card_height, key_of, toast_card,
};

use crate::capture::capture;
use crate::consts::LOAD_WAIT;
use crate::shot::Shot;
use crate::win32;

/// The ask block of a permission, with Allow and Deny.
fn permission_ask() -> AskBlock {
    let choice = |label: &str, choice| AskChoice {
        label: label.to_owned(),
        hint: None,
        choice,
        description: None,
    };
    AskBlock {
        session_id: "s1".to_owned(),
        label: "Permission ·".to_owned(),
        text: "Bash".to_owned(),
        command: Some("gh pr merge 118 --squash".to_owned()),
        since: Some(Utc::now()),
        choices: vec![
            choice("Allow", protocol::PromptChoice::Allow),
            choice("Deny", protocol::PromptChoice::Deny),
        ],
        questions: Vec::new(),
        typed: None,
    }
}

/// The ask block of a single-choice question whose three answers are long
/// sentences, each with a description.
fn question_ask() -> AskBlock {
    let choice = |index: u16, label: &str, description: &str| AskChoice {
        label: label.to_owned(),
        hint: Some((index + 1).to_string()),
        choice: protocol::PromptChoice::Option { index },
        description: Some(description.to_owned()),
    };
    AskBlock {
        session_id: "s3".to_owned(),
        label: "Question ·".to_owned(),
        text: "Which way should the release go out?".to_owned(),
        command: None,
        since: Some(Utc::now()),
        choices: vec![
            choice(
                0,
                "Tag it now and publish the installer once the signing step has passed",
                "The release goes out today, signed, with the notes as they stand.",
            ),
            choice(
                1,
                "Hold it until the phone app's terminal fixes land, then tag both together",
                "One release carries both changes; the notes cover the phone app too.",
            ),
            choice(
                2,
                "Publish a preview build only, for the people who asked to try it first",
                "Nothing is tagged; the preview channel gets the build.",
            ),
        ],
        questions: Vec::new(),
        typed: Some(AskBox::type_something()),
    }
}

/// A card's controls, doing nothing: nothing presses them in a shot. With
/// `typed`, the card draws its text box with that input.
fn idle_presses(typed: Option<Entity<TextInput>>) -> ToastPresses {
    ToastPresses {
        answer: Rc::new(|_, _, _| {}),
        go: Rc::new(|_, _, _| {}),
        dismiss: Rc::new(|_, _, _| {}),
        typed: typed.map(|input| TypedRow {
            input,
            send: Rc::new(|_, _, _| {}),
            take_keys: Rc::new(|_, _, _| {}),
        }),
    }
}

/// A Needs you card, a Finished card and a Needs you card asking a question
/// with long answers and its text box, as the app's own toasts draw them.
struct ToastShot {
    needs_you: AppToast,
    finished: AppToast,
    question: AppToast,
    /// The question card's text box input, empty, showing its placeholder.
    typed: Entity<TextInput>,
}

impl ToastShot {
    fn new(cx: &mut Context<Self>) -> Self {
        let typed = cx.new(|cx| TextInput::new("", AskBox::type_something().placeholder, cx));
        let toast = |id: &str, kind, title: &str, body: &str| {
            AppToast::new(
                key_of(&HostKey::Local, id),
                kind,
                title.to_owned(),
                body.to_owned(),
                Instant::now(),
            )
        };
        Self {
            needs_you: toast(
                "s1",
                AppToastKind::NeedsYou { has_answers: false },
                "Needs you · box",
                "Petal: Waiting for your permission to merge the pull request that \
                 moves the sessions table",
            )
            .waiting_on(Some(permission_ask()), None),
            finished: toast("s2", AppToastKind::Finished, "Finished", "Bramble"),
            question: toast(
                "s3",
                AppToastKind::NeedsYou { has_answers: false },
                "Needs you · web",
                "Thistle: Which way should the release go out?",
            )
            .waiting_on(Some(question_ask()), None),
            typed,
        }
    }
}

impl Render for ToastShot {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = |toast: &AppToast, typed: Option<Entity<TextInput>>, cx: &App| {
            div()
                .w(px(TOAST_CARD_WIDTH))
                .h(px(card_height(toast, false, &CardText::new(cx), f32::MAX)))
                .child(toast_card(toast, false, None, idle_presses(typed), cx))
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(16.0))
            .bg(gpui::rgb(theme(cx).surface))
            .child(card(&self.needs_you, None, cx))
            .child(card(&self.finished, None, cx))
            .child(card(&self.question, Some(self.typed.clone()), cx))
    }
}

/// Opens [`ToastShot`] in a cloaked window, captures it, and quits; `slot`
/// receives the outcome. No daemon is involved.
pub(super) fn start_toast_shot(
    shot: Shot,
    slot: Rc<RefCell<Option<Result<()>>>>,
    cx: &mut App,
) -> Result<()> {
    let window_size = shot.view.window_size();
    let (width, height) = window_size;
    let bounds = Bounds::centered(None, size(px(width.into()), px(height.into())), cx);
    let handle = cx
        .open_window_sync(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: false,
                show: false,
                ..Default::default()
            },
            move |window, cx| {
                show_cloaked(window, window_size);
                cx.new(ToastShot::new)
            },
        )
        .context("opening the window")?;
    let address = handle.update(cx, |_, window, _| win32::window_address(window))??;
    cx.spawn(async move |cx| {
        cx.background_executor().timer(LOAD_WAIT).await;
        let result = capture(shot.out, address, &Mutex::new(None)).await;
        *slot.borrow_mut() = Some(result);
        cx.update(|cx| cx.quit());
    })
    .detach();
    Ok(())
}
