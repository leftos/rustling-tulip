//! The spawn dialog on screen: opening and closing it, its keys, clicks and
//! text fields, and its rendering. The state and every rule live in
//! [`crate::spawn_form`]; spawning goes through [`crate::RootView::spawn`].

mod accessors;
mod actions;
mod fields;
mod layers;
mod lists;
mod open;
mod targets;
mod widgets;

use gpui::{Bounds, Entity, Pixels, ScrollHandle, Subscription, Task};
use protocol::OptionValue;

use crate::agent_options::{FieldEditor, FieldView};
use crate::buttons::{ButtonKind, ButtonSize};
use crate::spawn_form::{Control, Lock, Prefill, SpawnForm};
use crate::spawns::PaneAim;
use crate::text_input::TextInput;
#[cfg(test)]
use widgets::reveal_offset;
pub(crate) use widgets::{
    check_label, checkbox_row, choice_button, close_button, dialog_card, dialog_footer,
    dialog_title_bar, field, field_label, input_box, labelled_text, muted, note, now_unix,
    option_button, popup_panel, press_control, reveal_when_focused, segmented,
};

/// The spawn dialog's width, as on the Spawn board: a window-like cap; its text wraps and its height follows.
const DIALOG_WIDTH: f32 = 640.0;
/// The padding at the sides of a dialog's header, body and footer.
const DIALOG_PAD_X: f32 = 18.0;
/// The size of a dialog's title.
const TITLE_SIZE: f32 = 16.0;
/// The side of a dialog's close button.
const CLOSE_SIZE: f32 = 28.0;
/// The corner radius of a dialog's close button.
const CLOSE_RADIUS: f32 = 6.0;
/// The size of a field's label.
const LABEL_SIZE: f32 = 12.0;
/// The size of a checkbox's label, and of a note under it.
const CHECK_LABEL_SIZE: f32 = 13.0;
const NOTE_SIZE: f32 = 12.0;
/// The side of a checkbox's box and of a radio's ring.
const CHECK_SIZE: f32 = 16.0;
/// The corner radius of a checkbox's box.
const CHECK_RADIUS: f32 = 4.0;
/// The side of a chosen radio's dot.
const RADIO_DOT: f32 = 7.0;
/// The least outer height of a segment of a segmented control: fixed so every segment lines up.
const SEGMENT_HEIGHT: f32 = 32.0;
/// The corner radius of a segment, and of the control round the segments.
pub(crate) const SEGMENT_RADIUS: f32 = 6.0;
const SEGMENTED_RADIUS: f32 = 8.0;
/// The size of a segment's label.
const SEGMENT_TEXT_SIZE: f32 = 12.5;
/// The dialog's ordinary buttons: outlined, regular.
const OUTLINED: (ButtonKind, ButtonSize) = (ButtonKind::Outlined, ButtonSize::Regular);
/// The opacity of a disabled control, as `buttons.rs` dims a button.
pub(crate) const DISABLED_OPACITY: f32 = 0.45;
/// The corner radius of a notice box in the dialog.
const NOTICE_RADIUS: f32 = 8.0;
/// The corner radius of a branch list, as a popover's.
const LIST_RADIUS: f32 = 10.0;
/// The dialog's greatest height, as a share of the window's; the body
/// scrolls past it.
const PANEL_MAX_HEIGHT: f32 = 0.9;
const DIALOG_TITLE: &str = "Spawn session";
pub(crate) const SHARE_TITLE: &str = "Share this worktree?";
pub(crate) const SHARE_BODY: &str = "A session is already running in the worktree you picked. Both agents will see each other's uncommitted edits, and concurrent writes to the same file will overwrite one another.";
const RANDOM_TIP: &str = "Generate a random worktree branch name";
pub(crate) const SUGGESTING: &str = "Picking a name no existing branch uses…";
pub(crate) const FETCH_FAILED: &str =
    "Couldn't reach the remote — comparing against the last fetched refs.";
const CURRENT_TAB_DISABLED: &str = "The current tab cannot host terminal panes";
pub(crate) const ARGS_LABEL: &str = "Extra arguments";
pub(crate) const ARGS_PLACEHOLDER: &str = r#"--flag value "quoted value""#;
pub(crate) const ARGS_HELP: &str = "Added after the agent's own arguments. Use a Secret env row for anything secret, not an argument.";
pub(crate) const NO_ENV: &str = "No extra env vars.";
pub(crate) const ENV_VALUE_PLACEHOLDER: &str = "value";
const REMOVE_ENV_TIP: &str = "Remove env var";
/// A saved secret row's read-only value, and its button.
pub(crate) const SAVED_SECRET: &str = "Saved secret";
pub(crate) const REPLACE_SECRET: &str = "Replace";
/// A secret row's reveal button, while masked and while revealed.
pub(crate) const SHOW_SECRET: &str = "Show";
pub(crate) const HIDE_SECRET: &str = "Hide";
pub(crate) const SECRET_TOGGLE: &str = "Secret";
/// The tallest a branch list grows before it scrolls.
const LIST_MAX_HEIGHT: f32 = 200.0;
/// The Target list's query field while it is empty.
pub(crate) const TARGET_QUERY_PLACEHOLDER: &str = "Type to search";
/// The Target list's one row while its query matches no target.
pub(crate) const NO_TARGET_MATCH: &str = "No matching repo or workspace";
pub(crate) const CURRENT_TAG: &str = "current";
pub(crate) const PREVIEW_HEADERS: [&str; 4] = ["Repo", "Branch", "Action", "Path"];

/// Where the spawn dialog was opened from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SpawnEntry {
    /// "+ Session", Ctrl+Shift+N or the main area's "Spawn a session".
    Toolbar,
    /// A pane's "New session…": the pane takes the session when the Open-in
    /// choice is the current tab. `preselect` names the session whose repo
    /// or workspace the dialog starts on.
    Pane {
        aim: PaneAim,
        preselect: Option<String>,
    },
    /// Held on one target or tab, pinned to an existing worktree when the
    /// lock names one, and starting on `preselect`'s repo or workspace when
    /// given: "Launch session here" in Manage worktrees, or a container
    /// menu's spawn row.
    Locked {
        lock: Lock,
        preselect: Option<String>,
    },
    /// A Shift-duplicate: held on the source's repo or workspace when it
    /// has one, and filled from `prefill` over the agent's Settings values.
    Duplicate {
        lock: Option<Lock>,
        prefill: Box<Prefill>,
    },
}

/// The open spawn dialog: its form and its text fields.
pub(crate) struct SpawnDialog {
    form: SpawnForm,
    /// The pane it was opened from, if any.
    aim: Option<PaneAim>,
    branch_input: Entity<TextInput>,
    base_input: Entity<TextInput>,
    /// The Extra arguments field.
    args_input: Entity<TextInput>,
    /// One field per text or model field of the chosen agent, in order.
    option_inputs: Vec<OptionInput>,
    /// One pair of fields per env row of the form, in order.
    env_inputs: Vec<EnvInputs>,
    _subscriptions: Vec<Subscription>,
    /// Wakes the view when the wait for a branch suggestion runs out.
    timer: Option<Task<()>>,
    /// Sends a repo's preview request once its debounce runs out.
    preview_timer: Option<Task<()>>,
    /// Where the body is scrolled to.
    scroll: ScrollHandle,
    /// The focus moved since the body last scrolled the focused control
    /// into view.
    reveal: bool,
    /// Where the dialog card was last laid out; a branch list stays inside.
    panel_bounds: Option<Bounds<Pixels>>,
    /// Where the field whose list shows was last laid out.
    list_anchor: Option<Bounds<Pixels>>,
    /// Where the Target field was last laid out while its list showed.
    target_anchor: Option<Bounds<Pixels>>,
    /// The open Target list's query field, which has the keyboard while
    /// the list shows.
    target_query: Entity<TextInput>,
    /// Where the open Target list's rows are scrolled to.
    target_scroll: ScrollHandle,
    /// Where the open Target list, query field and all, was last laid out:
    /// a press there is inside the list, though it is drawn outside the
    /// field.
    target_list_bounds: Option<Bounds<Pixels>>,
    /// Where the open branch, base or env name list is scrolled to.
    list_scroll: ScrollHandle,
}

/// The spawn dialog while open: its form, or the state it opens in while no
/// repo is registered.
pub(crate) enum SpawnModal {
    Form(Box<SpawnDialog>),
    /// [`crate::remote_mode::spawn_no_repos_note`]'s wording (the host's
    /// short name on a remote one) with Add repo, Spawn disabled; the first
    /// repo to arrive opens the form from `entry`.
    NoRepos(Box<SpawnEntry>),
}

impl SpawnEntry {
    /// The target the dialog is held on, if any.
    fn lock(&self) -> Option<&Lock> {
        match self {
            Self::Locked { lock, .. } => Some(lock),
            Self::Duplicate { lock, .. } => lock.as_ref(),
            Self::Toolbar | Self::Pane { .. } => None,
        }
    }
}

/// Which of the dialog's laid-out bounds a measurement is.
#[derive(Debug, Clone, Copy)]
enum Measured {
    Panel,
    ListAnchor,
    TargetAnchor,
    TargetList,
}

impl SpawnDialog {
    /// The text field a control is, if it is one: the Target field is its
    /// list's query field while the list shows.
    fn input(&self, control: &Control) -> Option<&Entity<TextInput>> {
        match control {
            Control::TargetField if self.form.target_list_open() => Some(&self.target_query),
            Control::Branch => Some(&self.branch_input),
            Control::Base => Some(&self.base_input),
            Control::Args => Some(&self.args_input),
            Control::FieldText(id) => self
                .option_inputs
                .iter()
                .find(|input| &input.field == id)
                .map(|input| &input.input),
            Control::EnvKey(index) => self.env_inputs.get(*index).map(|row| &row.key),
            Control::EnvValue(index) => self.env_inputs.get(*index).map(|row| &row.value),
            _ => None,
        }
    }

    fn inputs(&self) -> impl Iterator<Item = &Entity<TextInput>> {
        [
            &self.branch_input,
            &self.base_input,
            &self.target_query,
            &self.args_input,
        ]
        .into_iter()
        .chain(self.option_inputs.iter().map(|input| &input.input))
        .chain(
            self.env_inputs
                .iter()
                .flat_map(|row| [&row.key, &row.value]),
        )
    }
}

/// The key and value fields of one env row, and what watches them.
struct EnvInputs {
    key: Entity<TextInput>,
    value: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

/// The text field of one of the chosen agent's text or model fields, and
/// what watches it. It keeps the text as typed; the form reads it trimmed.
pub(crate) struct OptionInput {
    /// The agent field's id.
    pub(crate) field: String,
    pub(crate) input: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

/// Which text field an event came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Field {
    Branch,
    Base,
    /// An agent's text or model field, by its id.
    Option(String),
    Args,
    EnvKey(usize),
    EnvValue(usize),
}

impl Field {
    /// The control the field is.
    pub(crate) fn control(&self) -> Control {
        match self {
            Self::Branch => Control::Branch,
            Self::Base => Control::Base,
            Self::Option(id) => Control::FieldText(id.clone()),
            Self::Args => Control::Args,
            Self::EnvKey(index) => Control::EnvKey(*index),
            Self::EnvValue(index) => Control::EnvValue(*index),
        }
    }
}

/// The text and placeholder a text or model field's input shows; `None`
/// for a field of another kind.
pub(crate) fn text_field(field: &FieldView) -> Option<(String, String)> {
    let placeholder = match &field.editor {
        FieldEditor::Text { placeholder } | FieldEditor::Model { placeholder, .. } => {
            placeholder.clone().unwrap_or_default()
        }
        FieldEditor::Toggle | FieldEditor::Choice { .. } | FieldEditor::Unknown => return None,
    };
    let text = match &field.value {
        OptionValue::Text(text) => text.clone(),
        OptionValue::Bool(_) | OptionValue::Null => String::new(),
    };
    Some((text, placeholder))
}

/// How a button looks.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Look {
    pub(crate) selected: bool,
    pub(crate) focused: bool,
    pub(crate) enabled: bool,
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::reveal_offset;

    #[test]
    fn visible_control_keeps_the_offset() {
        let offset = reveal_offset(px(100.0)..px(300.0), px(150.0)..px(200.0), px(-40.0));
        assert_eq!(offset, px(-40.0));
    }

    #[test]
    fn control_below_scrolls_to_its_bottom() {
        let offset = reveal_offset(px(100.0)..px(300.0), px(280.0)..px(330.0), px(-40.0));
        assert_eq!(offset, px(-70.0), "its bottom meets the viewport's");
    }

    #[test]
    fn control_above_scrolls_to_its_top() {
        let offset = reveal_offset(px(100.0)..px(300.0), px(80.0)..px(120.0), px(-40.0));
        assert_eq!(offset, px(-20.0), "its top meets the viewport's");
    }

    #[test]
    fn control_taller_than_viewport_aligns_top() {
        let below = reveal_offset(px(100.0)..px(300.0), px(250.0)..px(500.0), px(0.0));
        assert_eq!(below, px(-150.0), "from below, its top shows");
        let above = reveal_offset(px(100.0)..px(300.0), px(50.0)..px(320.0), px(-60.0));
        assert_eq!(above, px(-10.0), "from above too");
    }
}
