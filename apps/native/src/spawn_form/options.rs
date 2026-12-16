//! The runtime, its agent's options, the extra arguments and environment
//! variables, and the controls: the keyboard focus ring and what a press does.

use std::time::Instant;

use protocol::env_rows::is_secret_key;
use protocol::{ClientMessage, OptionValue, SpawnPlacement};

use super::helpers::controls_of;
use super::{
    AgentChoice, ArgsNote, BranchCache, Control, EnvOrigin, EnvProblem, EnvRow, EnvRowNote,
    ListField, OpenChoice, Outcome, Runtime, SpawnForm, WorktreeMode, host_in, split_extra_args,
    valid_env_key,
};
use crate::agent_options::{FieldEditor, FieldView};
use crate::runtime_icon::{RuntimeIcon, agent_icon};
use crate::spawn_preview::ReuseChoice;

impl SpawnForm {
    pub(crate) fn runtime(&self) -> Runtime {
        match &self.runtime.agent {
            Some(agent) if !self.runtime.plain_shell => Runtime::Agent(agent.clone()),
            _ => Runtime::PlainShell,
        }
    }

    /// Whether the session runs a plain shell: chosen, or no agent listed.
    pub(super) fn plain_shell(&self) -> bool {
        self.runtime() == Runtime::PlainShell
    }

    /// The runtimes the dialog offers: the daemon's agents in its order,
    /// then a plain shell.
    pub(crate) fn runtimes(&self) -> Vec<Runtime> {
        self.agents
            .iter()
            .map(|descriptor| Runtime::Agent(descriptor.id.clone()))
            .chain([Runtime::PlainShell])
            .collect()
    }

    /// A runtime's label: its agent's tag, or "Plain shell".
    pub(crate) fn runtime_label(&self, runtime: &Runtime) -> String {
        match runtime {
            Runtime::Agent(agent) => self
                .agents
                .iter()
                .find(|descriptor| &descriptor.id == agent)
                .map_or_else(|| agent.0.clone(), |descriptor| descriptor.tag.clone()),
            Runtime::PlainShell => "Plain shell".to_owned(),
        }
    }

    /// A runtime's icon: its agent's, or the generic glyph for a plain
    /// shell, whose program the daemon picks.
    pub(crate) fn runtime_icon(&self, runtime: &Runtime) -> RuntimeIcon {
        match runtime {
            Runtime::Agent(agent) => agent_icon(
                self.agents
                    .iter()
                    .find(|descriptor| &descriptor.id == agent),
            ),
            Runtime::PlainShell => RuntimeIcon::Generic,
        }
    }

    fn select_runtime(&mut self, runtime: Runtime) {
        match runtime {
            Runtime::Agent(agent) => {
                self.runtime.agent = Some(agent);
                self.runtime.touched.agent = true;
                if self.runtime.plain_shell {
                    self.runtime.plain_shell = false;
                    self.runtime.touched.shell_or_agent = true;
                }
            }
            Runtime::PlainShell => {
                self.runtime.plain_shell = true;
                self.runtime.touched.shell_or_agent = true;
            }
        }
    }

    pub(crate) fn advanced_open(&self) -> bool {
        self.advanced.open
    }

    /// The chosen agent's options; `None` for a plain shell.
    pub(super) fn chosen_agent(&self) -> Option<&AgentChoice> {
        match self.runtime() {
            Runtime::Agent(agent) => self.options.get(&agent),
            Runtime::PlainShell => None,
        }
    }

    /// The chosen agent's fields as the dialog draws them; none for a plain
    /// shell.
    pub(crate) fn option_fields(&self) -> Vec<FieldView> {
        self.chosen_agent()
            .map(|choice| choice.options.fields())
            .unwrap_or_default()
    }

    /// The value the chosen agent's field `id` shows; `None` when no such
    /// field shows.
    pub(crate) fn option_value(&self, id: &str) -> Option<OptionValue> {
        self.option_fields()
            .into_iter()
            .find(|field| field.id == id)
            .map(|field| field.value)
    }

    /// The user typed `text` in the agent's text or model field `id`.
    pub(crate) fn edit_option_text(&mut self, id: &str, text: &str) {
        self.set_option(id, OptionValue::Text(text.to_owned()));
    }

    /// Sets the chosen agent's field `id` to `value`, unless the field does
    /// not show or is disabled.
    fn set_option(&mut self, id: &str, value: OptionValue) {
        let open = self
            .option_fields()
            .iter()
            .any(|field| field.id == id && !field.disabled);
        let Runtime::Agent(agent) = self.runtime() else {
            return;
        };
        if let Some(choice) = self.options.get_mut(&agent).filter(|_| open) {
            choice.options.set(id, value);
            choice.touched.insert(id.to_owned());
        }
    }

    /// Picks the choice whose selector part is `selector` in field `id`.
    fn choose_option(&mut self, id: &str, selector: &str) {
        let value = self
            .option_fields()
            .into_iter()
            .find(|field| field.id == id)
            .and_then(|field| match field.editor {
                FieldEditor::Choice { choices, .. } => choices
                    .into_iter()
                    .find(|choice| choice.selector == selector)
                    .map(|choice| choice.value),
                _ => None,
            });
        if let Some(value) = value {
            self.set_option(id, value);
        }
    }

    /// Flips the toggle field `id`.
    fn toggle_option(&mut self, id: &str) {
        let on = self.option_value(id) == Some(OptionValue::Bool(true));
        self.set_option(id, OptionValue::Bool(!on));
    }

    /// The chosen choice of each choice field and each toggle that is on.
    pub(crate) fn chosen_options(&self) -> Vec<Control> {
        self.option_fields()
            .into_iter()
            .filter_map(|field| match field.editor {
                FieldEditor::Choice { choices, .. } => choices
                    .into_iter()
                    .find(|choice| choice.value == field.value)
                    .map(|choice| Control::FieldChoice {
                        field: field.id,
                        choice: choice.selector,
                    }),
                FieldEditor::Toggle => (field.value == OptionValue::Bool(true))
                    .then_some(Control::FieldToggle(field.id)),
                FieldEditor::Text { .. } | FieldEditor::Model { .. } | FieldEditor::Unknown => None,
            })
            .collect()
    }

    /// The controls of the agent fields placed at `placement` that can be
    /// changed, in the order they are drawn.
    fn field_controls(&self, placement: SpawnPlacement) -> Vec<Control> {
        self.option_fields()
            .iter()
            .filter(|field| field.placement == placement && !field.disabled)
            .flat_map(controls_of)
            .collect()
    }

    /// Whether the Extra arguments field shows: for an agent, not a plain
    /// shell (the dialog spawns an agent interactive only).
    pub(crate) fn args_shown(&self) -> bool {
        !self.plain_shell()
    }

    /// Whether the target's host takes a spawn's own extra arguments.
    pub(crate) fn args_supported(&self) -> bool {
        host_in(&self.hosts, self.target.host()).is_some_and(|host| host.extra_args)
    }

    pub(crate) fn args_text(&self) -> &str {
        &self.advanced.args
    }

    /// The user typed in the Extra arguments field.
    pub(crate) fn edit_args(&mut self, text: &str) {
        text.clone_into(&mut self.advanced.args);
    }

    /// The line under the shown Extra arguments field: the host is too old
    /// for them, or the text does not split. `None` while it is hidden.
    pub(crate) fn args_note(&self) -> Option<ArgsNote> {
        if !self.args_shown() {
            return None;
        }
        if !self.args_supported() {
            return Some(ArgsNote::HostTooOld);
        }
        split_extra_args(&self.advanced.args).err()
    }

    /// The arguments the spawn sends: the field's text split, while the
    /// field shows on a host that takes them; else none.
    pub(super) fn extra_args(&self) -> Vec<String> {
        if !self.args_shown() || !self.args_supported() {
            return Vec::new();
        }
        split_extra_args(&self.advanced.args).unwrap_or_default()
    }

    pub(crate) fn env_rows(&self) -> &[EnvRow] {
        &self.advanced.env
    }

    /// The user typed in row `index`'s key field. Until the user touches
    /// the row's Secret toggle, it follows the key's name pattern.
    pub(crate) fn edit_env_key(&mut self, index: usize, text: &str) {
        self.advanced.secrets_dropped = None;
        if let Some(row) = self.advanced.env.get_mut(index) {
            text.clone_into(&mut row.key);
            let secret = is_secret_key(row.key.trim());
            if !row.secret_touched && row.secret != secret {
                row.secret = secret;
                row.revealed = false;
            }
        }
    }

    /// The user typed in row `index`'s value field. A `$` typed into an
    /// empty value opens the variable-name list under it.
    pub(crate) fn edit_env_value(&mut self, index: usize, text: &str) {
        self.advanced.secrets_dropped = None;
        let Some(row) = self.advanced.env.get_mut(index) else {
            return;
        };
        let opens = row.value.is_empty() && text == "$";
        text.clone_into(&mut row.value);
        if opens {
            self.env_list_to(index);
            self.env_list.open();
            let rows = self.list_rows(ListField::EnvValue(index));
            self.env_list.refiltered(&rows, text);
        }
    }

    /// Points the name list at env row `index`, closing it first when it
    /// was on another row.
    pub(super) fn env_list_to(&mut self, index: usize) {
        if self.env_list_row != Some(index) {
            self.env_list.close();
            self.env_list_row = Some(index);
        }
    }

    /// What is wrong with row `index`: a key that is not a variable name, a
    /// value without a key, or a key an earlier row has. A row with neither
    /// key nor value is fine; it is dropped.
    pub(crate) fn env_problem(&self, index: usize) -> Option<EnvProblem> {
        let row = self.advanced.env.get(index)?;
        let key = row.key.trim();
        if key.is_empty() {
            return (!row.value.is_empty()).then_some(EnvProblem::InvalidKey);
        }
        if !valid_env_key(key) {
            return Some(EnvProblem::InvalidKey);
        }
        let mut earlier = self.advanced.env.iter().take(index);
        earlier
            .any(|other| other.key.trim() == key)
            .then_some(EnvProblem::Duplicate)
    }

    pub(super) fn env_valid(&self) -> bool {
        (0..self.advanced.env.len()).all(|index| self.env_problem(index).is_none())
    }

    /// The line under env row `index` about where its value is kept, for a
    /// non-empty literal value only: [`EnvRowNote::Saved`] while its Secret
    /// toggle is on, [`EnvRowNote::PatternKeepsSecret`] when the user turned
    /// it off but the key's name still has the daemon save the value
    /// securely. A reference, or a plain row with the toggle off, has none.
    /// It never blocks Spawn.
    pub(crate) fn env_row_note(&self, index: usize) -> Option<EnvRowNote> {
        let row = self.advanced.env.get(index)?;
        if !row.is_literal() {
            return None;
        }
        if row.secret {
            Some(EnvRowNote::Saved)
        } else {
            is_secret_key(row.key.trim()).then_some(EnvRowNote::PatternKeepsSecret)
        }
    }

    /// Whether env row `index` shows its Secret toggle: not while its value
    /// is a reference.
    pub(crate) fn env_secret_shown(&self, index: usize) -> bool {
        self.advanced
            .env
            .get(index)
            .is_some_and(|row| !row.is_reference())
    }

    /// Whether env row `index` shows its Show / Hide button: a row whose
    /// Secret toggle is on and shows.
    pub(crate) fn env_reveal_shown(&self, index: usize) -> bool {
        self.advanced
            .env
            .get(index)
            .is_some_and(|row| row.secret && !row.is_reference())
    }

    /// Whether env row `index`'s value field draws dots for its text: a
    /// secret row the user has not revealed.
    pub(crate) fn env_value_masked(&self, index: usize) -> bool {
        self.env_reveal_shown(index)
            && self
                .advanced
                .env
                .get(index)
                .is_some_and(|row| !row.revealed)
    }

    /// Whether env row `index` was revealed: its Show / Hide button reads
    /// Hide.
    pub(crate) fn env_revealed(&self, index: usize) -> bool {
        self.advanced.env.get(index).is_some_and(|row| row.revealed)
    }

    /// The keys of the non-empty literal rows whose Secret toggle is on, for
    /// the daemon to save securely.
    pub(super) fn secret_env_keys(&self) -> Vec<String> {
        self.advanced
            .env
            .iter()
            .filter(|row| row.secret && row.is_literal() && !row.key.trim().is_empty())
            .map(|row| row.key.trim().to_owned())
            .collect()
    }

    /// The Secret toggle on env row `index` was pressed: the key no longer
    /// sets it, and a row turned secret again starts masked.
    fn toggle_env_secret(&mut self, index: usize) {
        if let Some(row) = self.advanced.env.get_mut(index) {
            row.secret = !row.secret;
            row.secret_touched = true;
            row.revealed = false;
        }
    }

    /// Replace on a saved secret row: the value empties for typing a new
    /// secret, and the value field takes the focus.
    fn replace_env_secret(&mut self, index: usize) {
        let Some(row) = self.advanced.env.get_mut(index) else {
            return;
        };
        if !row.is_saved_secret() {
            return;
        }
        row.value.clear();
        row.origin = EnvOrigin::Typed;
        row.secret = true;
        row.secret_touched = true;
        row.revealed = false;
        self.focus = Control::EnvValue(index);
    }

    /// The focusable controls, in the order they are drawn.
    pub(crate) fn controls(&self) -> Vec<Control> {
        let mut ring = vec![Control::Close];
        if !self.locked {
            ring.push(Control::TargetField);
        }
        ring.extend(self.runtimes().into_iter().map(Control::Runtime));
        ring.extend(self.field_controls(SpawnPlacement::Main));
        if self.tab_lock.is_none() {
            if self.tabs.current.is_some() {
                ring.push(Control::OpenIn(OpenChoice::CurrentTab));
            }
            ring.push(Control::OpenIn(OpenChoice::NewTab));
            ring.extend(
                self.tabs
                    .others
                    .iter()
                    .map(|t| Control::OpenIn(OpenChoice::Tab(t.id.clone()))),
            );
        }
        ring.extend(self.worktree_controls());
        ring.extend(self.advanced_controls());
        ring.push(Control::Cancel);
        if self.can_submit() {
            ring.push(Control::Submit);
        }
        ring
    }

    /// The Advanced toggle, and while open its controls.
    fn advanced_controls(&self) -> Vec<Control> {
        let mut ring = vec![Control::AdvancedToggle];
        if !self.advanced.open {
            return ring;
        }
        ring.extend(self.field_controls(SpawnPlacement::Advanced));
        if self.args_shown() && self.args_supported() {
            ring.push(Control::Args);
        }
        for index in 0..self.advanced.env.len() {
            ring.extend(self.env_row_controls(index));
        }
        ring.push(Control::EnvAdd);
        ring
    }

    /// Env row `index`'s controls in Tab order: its key; its Replace button
    /// while it holds a saved secret, else its value, Show / Hide and Secret
    /// toggle where they show; its remove button.
    pub(super) fn env_row_controls(&self, index: usize) -> Vec<Control> {
        let mut controls = vec![Control::EnvKey(index)];
        if self
            .advanced
            .env
            .get(index)
            .is_some_and(EnvRow::is_saved_secret)
        {
            controls.push(Control::EnvReplace(index));
        } else {
            controls.push(Control::EnvValue(index));
            if self.env_reveal_shown(index) {
                controls.push(Control::EnvReveal(index));
            }
            if self.env_secret_shown(index) {
                controls.push(Control::EnvSecret(index));
            }
        }
        controls.push(Control::EnvRemove(index));
        controls
    }

    /// The worktree and branch controls: a repo's checkbox leads, a
    /// workspace's branch field does.
    fn worktree_controls(&self) -> Vec<Control> {
        if !self.git_choices_shown() {
            return Vec::new();
        }
        let mut branch = Vec::new();
        if !self.pinning() {
            branch.push(Control::Branch);
            if self.use_worktree {
                branch.push(Control::Random);
            }
        }
        let mut worktree = vec![Control::UseWorktree];
        if self.use_worktree {
            worktree.push(Control::Mode(WorktreeMode::New));
            worktree.push(Control::Mode(WorktreeMode::Existing));
        }
        if self.pinning() {
            worktree.extend(
                self.existing
                    .options
                    .iter()
                    .map(|o| Control::Existing(o.key.clone())),
            );
        }
        let mut base = Vec::new();
        if self.base_shown() {
            base.push(Control::Base);
            if self.is_workspace() && self.preview_enabled() {
                base.push(Control::Preview);
            }
            if self.collision().is_some() {
                base.extend(ReuseChoice::ALL.map(Control::Reuse));
            }
        }
        if self.is_workspace() {
            branch.into_iter().chain(worktree).chain(base).collect()
        } else {
            worktree.into_iter().chain(branch).chain(base).collect()
        }
    }

    /// The focused control; one that is gone gives way to the first.
    pub(crate) fn focused(&self) -> Control {
        let ring = self.controls();
        if ring.contains(&self.focus) {
            self.focus.clone()
        } else {
            ring.into_iter().next().unwrap_or(Control::Close)
        }
    }

    pub(crate) fn set_focus(&mut self, control: Control) {
        self.focus = control;
    }

    /// Tab (`forward`) or Shift+Tab: the next or previous control, wrapping.
    pub(crate) fn move_focus(&mut self, forward: bool) {
        let ring = self.controls();
        let at = ring.iter().position(|c| *c == self.focus).unwrap_or(0);
        let len = ring.len();
        let next = if forward {
            (at + 1) % len
        } else {
            (at + len - 1) % len
        };
        if let Some(control) = ring.into_iter().nth(next) {
            self.focus = control;
        }
    }

    /// A click on `control`, or Space or Enter while it has the focus.
    pub(crate) fn press(
        &mut self,
        control: &Control,
        cache: &mut BranchCache,
        now: Instant,
    ) -> Outcome {
        self.focus = control.clone();
        let messages = match control {
            Control::Close | Control::Cancel => return Outcome::Close,
            Control::Submit => return self.submit(cache),
            Control::TargetField => {
                if !self.close_target_list() {
                    self.open_target_list();
                }
                Vec::new()
            }
            Control::Target(target) => self.pick_target(target, cache, now),
            Control::Runtime(runtime) => {
                self.select_runtime(runtime.clone());
                Vec::new()
            }
            Control::OpenIn(choice) => {
                self.open_in = choice.clone();
                Vec::new()
            }
            Control::UseWorktree => self.toggle_use_worktree(cache, now),
            Control::Mode(mode) => self.set_mode(*mode),
            Control::Existing(key) => {
                self.existing.selected = Some(key.clone());
                Vec::new()
            }
            Control::Random => self.random(cache, now),
            Control::Preview => self.preview.request().into_iter().collect(),
            Control::Reuse(choice) => {
                if self.collision().is_some() {
                    self.preview.choose(*choice);
                }
                Vec::new()
            }
            Control::Branch
            | Control::Base
            | Control::FieldText(_)
            | Control::Args
            | Control::EnvKey(_)
            | Control::EnvValue(_) => Vec::new(),
            Control::FieldChoice { .. }
            | Control::FieldToggle(_)
            | Control::FieldSuggestion { .. }
            | Control::AdvancedToggle
            | Control::EnvReveal(_)
            | Control::EnvSecret(_)
            | Control::EnvReplace(_)
            | Control::EnvRemove(_)
            | Control::EnvAdd => {
                self.press_option(control);
                Vec::new()
            }
        };
        Outcome::Stay(messages)
    }

    /// A press on an agent field's or an Advanced control.
    fn press_option(&mut self, control: &Control) {
        if matches!(
            control,
            Control::EnvAdd
                | Control::EnvRemove(_)
                | Control::EnvSecret(_)
                | Control::EnvReplace(_)
        ) {
            self.advanced.secrets_dropped = None;
        }
        match control {
            Control::FieldChoice { field, choice } => self.choose_option(field, choice),
            Control::FieldToggle(field) => self.toggle_option(field),
            Control::FieldSuggestion { field, value } => {
                self.set_option(field, OptionValue::Text(value.clone()));
            }
            Control::AdvancedToggle => {
                self.advanced.open = !self.advanced.open;
                self.advanced.chosen = true;
            }
            Control::EnvAdd => {
                self.advanced.env.push(EnvRow::default());
                self.focus = Control::EnvKey(self.advanced.env.len() - 1);
            }
            Control::EnvRemove(index) => {
                if *index < self.advanced.env.len() {
                    self.advanced.env.remove(*index);
                }
                self.env_list.close();
                self.env_list_row = None;
                self.focus = Control::EnvAdd;
            }
            Control::EnvSecret(index) => self.toggle_env_secret(*index),
            Control::EnvReveal(index) => {
                if let Some(row) = self.advanced.env.get_mut(*index) {
                    row.revealed = !row.revealed;
                }
            }
            Control::EnvReplace(index) => self.replace_env_secret(*index),
            _ => {}
        }
    }

    /// Random: forget the cached name and ask for another; the field keeps
    /// its value until the reply.
    fn random(&mut self, cache: &mut BranchCache, now: Instant) -> Vec<ClientMessage> {
        cache.remove(&self.target);
        self.branch.auto = true;
        self.request_suggestion(true, now).into_iter().collect()
    }
}
