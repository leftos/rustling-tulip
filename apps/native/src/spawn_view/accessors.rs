//! What the dialog shows, read by the specs, the check that refuses to open it,
//! and the host inputs its form is made from.

use gpui::{Context, Entity, Window};

use super::{SpawnDialog, SpawnModal};
use crate::combobox::ComboRow;
use crate::overlay_owner::Overlay;
use crate::spawn_form::{ArgsNote, Control, EnvRowNote, HostInputs, ListField, Lock};
use crate::spawn_preview::{
    RECREATE_LABEL, REUSE_NOTE, collision_notice, member_row, staleness_notice,
};
use crate::target::HostKey;
use crate::text_input::TextInput;
use crate::{RootShape, RootView};

impl RootView {
    /// Whether the spawn dialog is open.
    #[must_use]
    pub fn spawn_dialog_open(&self) -> bool {
        self.spawn_dialog.is_some()
    }

    /// Whether the dialog is open in its no-repos state.
    #[must_use]
    pub fn spawn_dialog_no_repos(&self) -> bool {
        matches!(self.spawn_dialog, Some(SpawnModal::NoRepos(_)))
    }

    /// The open dialog's form side, unless it is in its no-repos state.
    pub(super) fn form_dialog(&self) -> Option<&SpawnDialog> {
        match self.spawn_dialog.as_ref()? {
            SpawnModal::Form(dialog) => Some(dialog),
            SpawnModal::NoRepos(_) => None,
        }
    }

    /// The selector of the dialog's focused control, or of the focused
    /// button of its "Share this worktree?" confirm.
    #[must_use]
    pub fn spawn_dialog_focus(&self) -> Option<String> {
        let form = &self.form_dialog()?.form;
        Some(match form.share_confirm() {
            Some(button) => button.selector().to_owned(),
            None => form.focused().selector(),
        })
    }

    /// Whether the "Share this worktree?" confirm is open.
    #[must_use]
    pub fn spawn_share_confirm_open(&self) -> bool {
        self.form_dialog()
            .is_some_and(|dialog| dialog.form.share_confirm().is_some())
    }

    /// The selectors of the dialog's chosen options and ticked boxes.
    #[must_use]
    pub fn spawn_dialog_selected(&self) -> Vec<String> {
        let Some(SpawnModal::Form(dialog)) = &self.spawn_dialog else {
            return Vec::new();
        };
        let form = &dialog.form;
        let mut chosen = vec![
            Control::Target(form.target().clone()),
            Control::Runtime(form.runtime()),
            Control::OpenIn(form.open_in().clone()),
        ];
        chosen.extend(form.chosen_options());
        let worktree = form.git_choices_shown() && form.use_worktree();
        chosen.extend(worktree.then_some(Control::UseWorktree));
        chosen.extend(worktree.then_some(Control::Mode(form.mode())));
        chosen.extend(
            form.existing_selected()
                .map(|key| Control::Existing(key.to_owned())),
        );
        chosen.extend(
            (0..form.env_rows().len())
                .filter(|&index| form.env_secret_shown(index) && form.env_rows()[index].secret)
                .map(Control::EnvSecret),
        );
        chosen.extend(
            form.collision()
                .map(|_| Control::Reuse(form.reuse_choice())),
        );
        chosen.iter().map(Control::selector).collect()
    }

    /// The warning that the base trails its remote counterpart, while a
    /// repo's preview shows one.
    #[must_use]
    pub fn spawn_base_stale(&self) -> Option<String> {
        let form = &self.form_dialog()?.form;
        if form.is_workspace() {
            return None;
        }
        form.preview_members().first().and_then(staleness_notice)
    }

    /// The collision notice while it shows: its headline, then each choice
    /// with its note.
    #[must_use]
    pub fn spawn_collision(&self) -> Option<Vec<String>> {
        let form = &self.form_dialog()?.form;
        let notice = collision_notice(form.collision()?)?;
        Some(vec![
            notice.headline,
            format!("{} {REUSE_NOTE}", notice.reuse_label),
            format!("{RECREATE_LABEL} {}", notice.recreate_note),
        ])
    }

    /// Whether the workspace's Preview button can be pressed.
    #[must_use]
    pub fn spawn_preview_enabled(&self) -> bool {
        self.form_dialog()
            .is_some_and(|dialog| dialog.form.preview_enabled())
    }

    /// The workspace preview table's rows: the repo, the branch, the action
    /// badges joined by " · ", and the path.
    #[must_use]
    pub fn spawn_preview_rows(&self) -> Vec<Vec<String>> {
        let Some(SpawnModal::Form(dialog)) = &self.spawn_dialog else {
            return Vec::new();
        };
        let form = &dialog.form;
        if !form.is_workspace() {
            return Vec::new();
        }
        let (branch, default_base) = (form.branch().trim(), form.default_base());
        form.preview_members()
            .iter()
            .map(|member| {
                let row = member_row(member, branch, &default_base);
                let badges: Vec<String> = row.badges.into_iter().map(|(text, _)| text).collect();
                vec![row.repo, row.branch, badges.join(" · "), row.path]
            })
            .collect()
    }

    /// The text of the chosen agent's text or model field `field`, as
    /// typed, while the dialog shows it.
    #[must_use]
    pub fn spawn_dialog_option_text(&self, field: &str, cx: &gpui::App) -> Option<String> {
        let dialog = self.form_dialog()?;
        dialog
            .option_inputs
            .iter()
            .find(|input| input.field == field)
            .map(|input| input.input.read(cx).text().to_owned())
    }

    /// The key and value fields of every env row, while the dialog is open.
    #[must_use]
    pub fn spawn_dialog_env(&self, cx: &gpui::App) -> Option<Vec<(String, String)>> {
        let dialog = self.form_dialog()?;
        let text = |input: &Entity<TextInput>| input.read(cx).text().to_owned();
        Some(
            dialog
                .env_inputs
                .iter()
                .map(|row| (text(&row.key), text(&row.value)))
                .collect(),
        )
    }

    /// The env section's note after a move to another host dropped secret
    /// rows, while the dialog is open and shows it.
    #[must_use]
    pub fn spawn_dialog_env_section_note(&self) -> Option<String> {
        self.form_dialog()?
            .form
            .env_section_note()
            .map(str::to_owned)
    }

    /// The note under the Extra arguments field, while the dialog is open
    /// and the field shows one.
    #[must_use]
    pub fn spawn_dialog_args_note(&self) -> Option<&'static str> {
        self.form_dialog()?.form.args_note().map(ArgsNote::text)
    }

    /// The note env row `index` shows about where its value is kept, while
    /// the dialog is open and the row has one.
    #[must_use]
    pub fn spawn_dialog_env_note(&self, index: usize) -> Option<&'static str> {
        self.form_dialog()?
            .form
            .env_row_note(index)
            .map(EnvRowNote::text)
    }

    /// Whether env row `index`'s value field is masked, while the dialog is
    /// open and the row exists.
    #[must_use]
    pub fn spawn_dialog_env_masked(&self, index: usize, cx: &gpui::App) -> Option<bool> {
        let dialog = self.form_dialog()?;
        let inputs = dialog.env_inputs.get(index)?;
        Some(inputs.value.read(cx).is_masked())
    }

    /// The text of the branch field, while the dialog is open.
    #[must_use]
    pub fn spawn_dialog_branch(&self, cx: &gpui::App) -> Option<String> {
        let dialog = self.form_dialog()?;
        Some(dialog.branch_input.read(cx).text().to_owned())
    }

    /// The text of the base branch field, while the dialog is open.
    #[must_use]
    pub fn spawn_dialog_base(&self, cx: &gpui::App) -> Option<String> {
        let dialog = self.form_dialog()?;
        Some(dialog.base_input.read(cx).text().to_owned())
    }

    /// Whether the Target dropdown's list shows.
    #[must_use]
    pub fn spawn_target_list_open(&self) -> bool {
        self.form_dialog()
            .is_some_and(|dialog| dialog.form.target_list_open())
    }

    /// The selector of the Target list's highlighted row, or `None` while
    /// the list is closed.
    #[must_use]
    pub fn spawn_target_highlight(&self) -> Option<String> {
        let target = self.form_dialog()?.form.target_highlight()?;
        Some(Control::Target(target).selector())
    }

    /// The selectors of the open Target list's rows that can be picked, in
    /// order, or `None` while it is closed.
    #[must_use]
    pub fn spawn_target_rows(&self) -> Option<Vec<String>> {
        let form = &self.form_dialog()?.form;
        form.target_list_open().then(|| {
            form.filtered_targets()
                .into_iter()
                .map(|target| Control::Target(target).selector())
                .collect()
        })
    }

    /// The text of the open Target list's query field, or `None` while the
    /// list is closed.
    #[must_use]
    pub fn spawn_target_query(&self) -> Option<String> {
        let form = &self.form_dialog()?.form;
        form.target_list_open()
            .then(|| form.target_query().to_owned())
    }

    /// Opens the Target dropdown's list, as a click on the field does.
    pub fn open_spawn_target_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .form_dialog()
            .is_some_and(|dialog| !dialog.form.target_list_open())
        {
            self.press_spawn_control(&Control::TargetField, window, cx);
        }
    }

    /// The rows the branch field's list shows, or `None` while it is closed.
    #[must_use]
    pub fn spawn_branch_rows(&self) -> Option<Vec<String>> {
        self.spawn_list_rows(ListField::Branch)
    }

    /// The rows the base branch field's list shows, or `None` while it is
    /// closed.
    #[must_use]
    pub fn spawn_base_rows(&self) -> Option<Vec<String>> {
        self.spawn_list_rows(ListField::Base)
    }

    /// The rows env row `index`'s variable-name list shows, each a name and
    /// its scopes (`user · system`), or `None` while it is closed.
    #[must_use]
    pub fn spawn_env_name_rows(&self, index: usize) -> Option<Vec<(String, String)>> {
        let form = &self.form_dialog()?.form;
        let field = ListField::EnvValue(index);
        form.list_shown(field).then(|| {
            form.list_rows(field)
                .iter()
                .map(|row| (row.label(), row.detail().unwrap_or_default().to_owned()))
                .collect()
        })
    }

    fn spawn_list_rows(&self, field: ListField) -> Option<Vec<String>> {
        let form = &self.form_dialog()?.form;
        form.list_shown(field)
            .then(|| form.list_rows(field).iter().map(ComboRow::label).collect())
    }

    /// Why a spawn dialog cannot open for `lock` right now, if it cannot:
    /// another overlay is up, or the locked target left the registry. With
    /// no repo and no lock it opens in its no-repos state.
    ///
    /// `handoff` says the caller is the worktrees manager's launch, which
    /// closes the manager and Settings as part of the hand-off, so neither
    /// of those two counts against it.
    pub(crate) fn spawn_dialog_blocker(
        &self,
        lock: Option<&Lock>,
        handoff: bool,
    ) -> Option<&'static str> {
        if self.spawn_dialog.is_some()
            || self.exit.is_some()
            || self.shell_dialog.is_some()
            || self.fetch_dialog.is_some()
            || (self.appearance_editor.is_some() && !handoff)
            || (self.worktrees_manager.is_some() && !handoff)
            || self.recover.is_some()
            || self.delete_dialog.is_some()
            || self.open_in_main(Overlay::SessionMenu)
            || self.container_menu.is_some()
            || self.open_in_main(Overlay::ShellMenu)
            || self.open_in_main(Overlay::LinkMenu)
            || self.sc_picker_open
            || self.plan_menu_open()
            || self.changes.file_menu.is_some()
            || self.changes.discard.is_some()
            || self.stash.drop.is_some()
            || self.notices.has_modal()
            || self.conn().overlay().is_some()
        {
            return Some("another dialog is open");
        }
        let lock = lock?;
        let host = lock
            .target()
            .map_or(HostKey::Local, |target| target.host().clone());
        lock.unregistered(
            self.sidebar.repos_of(&host),
            self.sidebar.workspaces_of(&host),
        )
    }

    /// `host` as the spawn dialog lists it: its registry, its agents and
    /// their Settings values on that host.
    pub(crate) fn spawn_host_inputs(&self, host: &HostKey) -> HostInputs {
        HostInputs {
            host: host.clone(),
            label: self.host_name(host),
            repos: self.sidebar.repos_of(host).to_vec(),
            workspaces: self.sidebar.workspaces_of(host).to_vec(),
            agents: self.sidebar.agents(host).to_vec(),
            agent_settings: self
                .hosts
                .get(host)
                .map(|conn| conn.mirrors.agent_settings.clone())
                .unwrap_or_default(),
            offline: self.is_remote_offline(host),
            extra_args: self
                .conn_of(host)
                .is_some_and(|conn| conn.supports(protocol::FEATURE_SPAWN_EXTRA_ARGS)),
        }
    }

    /// Every host the window holds as the spawn dialog lists them, This PC
    /// first on the desktop (a phone's dormant slot is never offered), and
    /// no host that is another's duplicate; an offline host is listed with
    /// its targets disabled.
    pub(crate) fn spawn_hosts(&self) -> Vec<HostInputs> {
        self.spawn_host_keys()
            .iter()
            .map(|host| self.spawn_host_inputs(host))
            .collect()
    }

    /// The hosts [`Self::spawn_hosts`] offers a spawn, in its order, without
    /// building their inputs.
    pub fn spawn_host_keys(&self) -> Vec<HostKey> {
        self.held_hosts()
            .into_iter()
            .filter(|host| *host != HostKey::Local || self.shape == RootShape::Desktop)
            .filter(|host| self.duplicate_of(host).is_none())
            .collect()
    }

    /// The session the dialog opens next to, with its host: `preselect` on
    /// the host that lists it, else the focused pane's session on that
    /// pane's own host.
    pub(super) fn spawn_focus(
        &self,
        preselect: Option<String>,
    ) -> Option<(HostKey, protocol::SessionSnapshot)> {
        let (host, id) = if let Some(id) = preselect {
            (self.host_of_session(&id), id)
        } else {
            let tab = self.tabs.active_tab()?;
            let pane = self.tabs.focused_pane(&tab.id)?;
            (self.tabs.pane_host(&tab.id, &pane), self.focused_session()?)
        };
        let session = self.sidebar.session_on(&host, &id)?.clone();
        Some((host, session))
    }
}
