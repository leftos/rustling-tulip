//! What the model remembers per session, pane, tab and host: views, pop-outs,
//! font sizes, appearance and recent colours, last-used folders and saved
//! hosts with their session counts.

use protocol::{AppearanceOverrides, RepoEntry, SessionSnapshot};
use std::collections::{HashMap, HashSet};

use super::{SavedKeyClash, SidebarModel};
use crate::appearance::{AppLevel, Resolved, Source};
use crate::chat::{ChatMode, PaneView};
use crate::connection_picker::SavedHost;
use crate::popouts::{PopoutKey, SavedPopout};
use crate::sidebar::rows::{Container, ContainerKind};
use crate::sidebar::session_views::session_view_key;
use crate::sidebar::tree::container_key;
use crate::target::HostKey;
use crate::transcript_view::TranscriptView;
use crate::window_state::WindowState;
use crate::{appearance, fonts};

impl SidebarModel {
    /// The view session `session_id` of host `host` was last switched to.
    #[must_use]
    pub fn session_view(&self, host: &str, session_id: &str) -> PaneView {
        self.ui.session_views.get(host, session_id)
    }

    /// How chat panes draw tool calls.
    #[must_use]
    pub fn chat_mode(&self) -> ChatMode {
        self.ui.chat_mode
    }

    /// The widest a chat pane's column draws, in logical px; `0` for no
    /// cap.
    #[must_use]
    pub fn chat_max_width(&self) -> u32 {
        self.ui.chat_max_width
    }

    /// Sets how chat panes draw tool calls; returns whether that changed it.
    pub fn set_chat_mode(&mut self, mode: ChatMode) -> bool {
        if self.ui.chat_mode == mode {
            return false;
        }
        self.ui.chat_mode = mode;
        true
    }

    /// Sets the widest a chat pane's column draws, in logical px, `0` for
    /// no cap; returns whether that changed it.
    pub fn set_chat_max_width(&mut self, width: u32) -> bool {
        if self.ui.chat_max_width == width {
            return false;
        }
        self.ui.chat_max_width = width;
        true
    }

    /// Remembers `view` as session `session_id`'s last on host `host`;
    /// returns whether that changed what is saved.
    pub fn remember_session_view(&mut self, host: &str, session_id: &str, view: PaneView) -> bool {
        self.ui.session_views.remember(host, session_id, view)
    }

    /// Moves the remembered views of `session_ids` from host `from` to host
    /// `to`, keeping the view `to` already has for a session; returns
    /// whether that changed what is saved.
    pub fn move_session_views(
        &mut self,
        from: &HostKey,
        to: &HostKey,
        session_ids: &[String],
    ) -> bool {
        self.ui.session_views.move_sessions(
            &session_view_key(from),
            &session_view_key(to),
            session_ids,
        )
    }

    /// Forgets the view of every session of host `host`, the one whose
    /// list this is, that the list no longer holds; another host's views
    /// stay. Returns whether one went.
    pub fn drop_ended_session_views(&mut self, host: &HostKey) -> bool {
        let live: HashSet<String> = self
            .sessions_of(host)
            .iter()
            .map(|s| s.id.clone())
            .collect();
        self.ui
            .session_views
            .retain(&session_view_key(host), |session_id| {
                live.contains(session_id)
            })
    }

    /// How pane `pane_id` was last switched to draw its transcript.
    #[must_use]
    pub fn transcript_view(&self, pane_id: &str) -> TranscriptView {
        self.ui.transcript_views.get(pane_id)
    }

    /// Remembers `view` as pane `pane_id`'s; returns whether that changed
    /// what is saved.
    pub fn remember_transcript_view(&mut self, pane_id: &str, view: TranscriptView) -> bool {
        self.ui.transcript_views.remember(pane_id, view)
    }

    /// Forgets the transcript view of every pane `keep` refuses; returns
    /// whether one went.
    pub fn retain_transcript_views(&mut self, keep: impl FnMut(&str) -> bool) -> bool {
        self.ui.transcript_views.retain(keep)
    }

    /// Drops what restores views (the active tab, pop-outs, session views and
    /// the Dashboard's view), keeping every other setting.
    pub(crate) fn drop_restored_views(&mut self) {
        crate::start_guard_view::drop_restored_views(&mut self.ui);
    }

    /// Hands over the saved pop-outs, leaving none saved.
    pub fn take_saved_popouts(&mut self) -> Vec<SavedPopout> {
        std::mem::take(&mut self.ui.popouts)
    }

    /// Replaces the saved pop-outs with `popouts`.
    pub fn set_saved_popouts(&mut self, popouts: Vec<SavedPopout>) {
        self.ui.popouts = popouts;
    }

    /// Records an opened pop-out, last, with the place its window opens at;
    /// returns whether it was not already saved.
    pub fn save_popout(&mut self, key: PopoutKey, window: Option<WindowState>) -> bool {
        if self.ui.popouts.iter().any(|saved| saved.key == key) {
            return false;
        }
        self.ui.popouts.push(SavedPopout { key, window });
        true
    }

    /// Records where `key`'s pop-out window now is; returns whether the
    /// saved entry changed.
    pub fn set_popout_window(&mut self, key: &PopoutKey, state: WindowState) -> bool {
        let Some(saved) = self.ui.popouts.iter_mut().find(|saved| saved.key == *key) else {
            return false;
        };
        if saved.window.as_ref() == Some(&state) {
            return false;
        }
        saved.window = Some(state);
        true
    }

    /// Gives the saved pop-out `old` the key `new`; when `new` is already
    /// saved, `clash` says which entry stays, so no key is saved twice.
    /// Returns whether the saved list changed. `old` onto itself changes
    /// nothing.
    pub fn rekey_saved_popout(
        &mut self,
        old: &PopoutKey,
        new: PopoutKey,
        clash: SavedKeyClash,
    ) -> bool {
        if *old == new || !self.ui.popouts.iter().any(|saved| saved.key == *old) {
            return false;
        }
        if self.ui.popouts.iter().any(|saved| saved.key == new) {
            match clash {
                SavedKeyClash::KeepExisting => return self.forget_saved_popout(old),
                SavedKeyClash::KeepMoved => self.ui.popouts.retain(|saved| saved.key != new),
            }
        }
        let Some(saved) = self.ui.popouts.iter_mut().find(|saved| saved.key == *old) else {
            return false;
        };
        saved.key = new;
        true
    }

    /// Forgets the saved pop-out `key`; returns whether it was saved.
    pub fn forget_saved_popout(&mut self, key: &PopoutKey) -> bool {
        let before = self.ui.popouts.len();
        self.ui.popouts.retain(|saved| saved.key != *key);
        self.ui.popouts.len() != before
    }

    /// Forgets the saved pop-out `key` as its window closes, keeping it to
    /// save again should a quit start before the layout is next written;
    /// returns whether it was saved.
    pub fn close_saved_popout(&mut self, key: &PopoutKey) -> bool {
        let Some(index) = self.ui.popouts.iter().position(|saved| saved.key == *key) else {
            return false;
        };
        let entry = self.ui.popouts.remove(index);
        self.closed_popouts.push((index, entry));
        true
    }

    /// Saves again, each in its old place, the pop-outs whose windows closed
    /// since the layout was last written, as a quit closing every window
    /// must; one saved again since is left as it is. Returns whether any
    /// came back.
    pub fn keep_closed_popouts(&mut self) -> bool {
        let mut kept = false;
        while let Some((index, entry)) = self.closed_popouts.pop() {
            if self.ui.popouts.iter().any(|saved| saved.key == entry.key) {
                continue;
            }
            let index = index.min(self.ui.popouts.len());
            self.ui.popouts.insert(index, entry);
            kept = true;
        }
        kept
    }

    /// The layout was written: the pop-outs closed before it stay forgotten.
    pub fn popouts_written(&mut self) {
        self.closed_popouts.clear();
    }

    /// The size stored for `tab_id`, if the tab has an override.
    pub fn tab_font_size(&self, tab_id: &str) -> Option<f32> {
        self.ui.tab_font_sizes.get(tab_id).copied()
    }

    /// Records `size` as `tab_id`'s override.
    pub fn set_tab_font_size(&mut self, tab_id: &str, size: f32) {
        self.ui
            .tab_font_sizes
            .insert(tab_id.to_owned(), fonts::clamp_size(size));
    }

    /// Drops `tab_id`'s override; returns whether there was one.
    pub fn clear_tab_font_size(&mut self, tab_id: &str) -> bool {
        self.ui.tab_font_sizes.remove(tab_id).is_some()
    }

    /// Drops the overrides of the tabs that are not in `live`; returns
    /// whether any went.
    pub fn prune_tab_font_sizes(&mut self, live: &HashSet<&str>) -> bool {
        let before = self.ui.tab_font_sizes.len();
        self.ui
            .tab_font_sizes
            .retain(|tab_id, _| live.contains(tab_id.as_str()));
        self.ui.tab_font_sizes.len() != before
    }

    /// The size a pane of `session_id` in a tab overridden to `tab_size`
    /// draws at: the tab's override, else the session's size, else its
    /// container's, else the app's.
    pub fn resolved_font_size(&self, tab_size: Option<f32>, session_id: Option<&str>) -> f32 {
        self.appearance(session_id)
            .with_tab_size(tab_size)
            .font_size
            .value
    }

    /// Every appearance field of `session_id` (or of a pane showing none)
    /// as it resolves through the session, its container and the app.
    pub fn appearance(&self, session_id: Option<&str>) -> Resolved {
        self.resolve(session_id.and_then(|id| self.session(id)))
    }

    /// Every appearance field of `session_id` as it resolves when its own
    /// overrides are `own` rather than those it holds; `None` for a
    /// session the list does not hold.
    pub fn appearance_with(&self, session_id: &str, own: &AppearanceOverrides) -> Option<Resolved> {
        let mut session = self.session(session_id)?.clone();
        session.appearance.clone_from(own);
        Some(self.resolve(Some(&session)))
    }

    /// Each session's resolved accent, `0xRRGGBB`, by session id.
    pub fn session_accents(&self) -> HashMap<&str, u32> {
        self.all_sessions()
            .map(|session| {
                (
                    session.id.as_str(),
                    self.resolve(Some(session)).accent.value,
                )
            })
            .collect()
    }

    /// The accent a repo or workspace header's stripe draws in, `0xRRGGBB`:
    /// its own, else its default slot in [`appearance::ACCENT_PRESETS`] for a
    /// git repo (the first slot being the active theme's accent) and the
    /// theme's accent for a workspace. `None` for every other row, a plain
    /// folder, and a container its host no longer lists.
    pub fn container_accent(&self, container: &Container) -> Option<u32> {
        let slice = self.slice(&container.host)?;
        let overrides = match container.kind {
            ContainerKind::Repo if !container.plain => {
                return self.repo_default_or_own(&slice.repos, &container.id);
            }
            ContainerKind::Workspace => {
                &slice
                    .workspaces
                    .iter()
                    .find(|ws| ws.id == container.id)?
                    .appearance
            }
            ContainerKind::Repo
            | ContainerKind::Dir
            | ContainerKind::Shell
            | ContainerKind::Detached
            | ContainerKind::Tab
            | ContainerKind::Unbound => return None,
        };
        Some(
            appearance::resolve_container(overrides, self.app_level())
                .accent
                .value,
        )
    }

    /// The accent a git repo `repo_id` draws: its own, else its default slot
    /// ([`Self::default_repo_accent`]). `None` for a repo `repos` does not
    /// list.
    fn repo_default_or_own(&self, repos: &[RepoEntry], repo_id: &str) -> Option<u32> {
        let repo = repos.iter().find(|repo| repo.id == repo_id)?;
        let resolved = appearance::resolve_container(&repo.appearance, self.app_level());
        if resolved.accent.source == Source::BuiltIn {
            self.default_repo_accent(repos, &repo.id)
        } else {
            Some(resolved.accent.value)
        }
    }

    /// The accent a git repo with no accent of its own draws: the preset at
    /// its slot among the host's git repos that take a default, in sorted id
    /// order, `Theme` showing the active theme's accent.
    fn default_repo_accent(&self, repos: &[RepoEntry], repo_id: &str) -> Option<u32> {
        let app = self.app_level();
        let mut ids: Vec<&str> = repos
            .iter()
            .filter(|repo| {
                repo.is_git
                    && appearance::resolve_container(&repo.appearance, app)
                        .accent
                        .source
                        == Source::BuiltIn
            })
            .map(|repo| repo.id.as_str())
            .collect();
        ids.sort_unstable();
        let slots = appearance::default_accent_slots(&ids);
        let index = ids.iter().position(|id| *id == repo_id)?;
        let slot = *slots.get(index)?;
        Some(appearance::ACCENT_PRESETS[slot].shown(self.theme_base.accent))
    }

    /// The app level as the appearance cascade sees it.
    fn app_level(&self) -> AppLevel<'_> {
        AppLevel {
            font: &self.ui.terminal_font,
            theme: self.theme_base,
            frame_width: self.app_frame_width(),
        }
    }

    /// The accent of `host`'s repo `repo_id`, which the repo's own header
    /// draws ([`Self::container_accent`]) and a repo that only a workspace
    /// holds takes by the same rule: its own, else its default slot. `None`
    /// for a plain folder and a repo the host does not list.
    pub(crate) fn repo_accent(&self, host: &HostKey, repo_id: &str) -> Option<u32> {
        let repo = self.repos_of(host).iter().find(|repo| repo.id == repo_id)?;
        self.container_accent(&Container {
            key: container_key(ContainerKind::Repo, repo_id),
            id: repo_id.to_owned(),
            kind: ContainerKind::Repo,
            plain: !repo.is_git,
            name: repo.name.clone(),
            summary: None,
            hover: None,
            path: None,
            leaves: Vec::new(),
            attention: false,
            collapsed: false,
            host: host.clone(),
        })
    }

    /// `session`'s appearance through the containers of the host that lists
    /// it (This PC's for none).
    fn resolve(&self, session: Option<&SessionSnapshot>) -> Resolved {
        let slice = session.map_or(&self.local, |s| self.slice_of_session(&s.id));
        appearance::resolve(session, &slice.repos, &slice.workspaces, self.app_level())
    }

    /// The recent custom colours to offer, `0xRRGGBB`, newest first.
    pub fn recent_colors(&self) -> Vec<u32> {
        appearance::recent_swatches(&self.ui.recent_colors)
    }

    /// Puts `color` first among the recent custom colours; returns whether
    /// it went in.
    pub fn push_recent_color(&mut self, color: &str) -> bool {
        appearance::push_recent(&mut self.ui.recent_colors, color)
    }

    /// Records the active tab; returns whether it changed.
    pub fn set_active_tab(&mut self, tab_id: Option<&str>) -> bool {
        if self.ui.active_tab_id.as_deref() == tab_id {
            return false;
        }
        self.ui.active_tab_id = tab_id.map(str::to_owned);
        true
    }

    /// The folder a quick shell opens in, when the user picked one.
    pub fn quick_shell_dir(&self) -> Option<&str> {
        self.ui.quick_shell_dir.as_deref()
    }

    /// Records the quick shell's folder; returns whether it changed, so the
    /// caller knows whether there is anything to save.
    pub fn set_quick_shell_dir(&mut self, dir: Option<&str>) -> bool {
        if self.ui.quick_shell_dir.as_deref() == dir {
            return false;
        }
        self.ui.quick_shell_dir = dir.map(str::to_owned);
        true
    }

    /// Records the client version this launch runs as.
    pub fn set_last_installed_version(&mut self, version: &str) {
        self.ui.last_installed_version = Some(version.to_owned());
    }

    /// Records the windows a quit for an update found minimized.
    pub fn set_minimized_for_update(
        &mut self,
        minimized: Option<crate::window_state::MinimizedForUpdate>,
    ) {
        self.ui.minimized_for_update = minimized;
    }

    /// The folder Add repo's picker opens at, once a repo was added.
    pub fn last_repo_dir(&self) -> Option<&str> {
        self.ui.last_repo_dir.as_deref()
    }

    /// Records the folder Add repo's picker opens at next; returns whether
    /// it changed, so the caller knows whether there is anything to save.
    pub fn set_last_repo_dir(&mut self, dir: &str) -> bool {
        if self.ui.last_repo_dir.as_deref() == Some(dir) {
            return false;
        }
        self.ui.last_repo_dir = Some(dir.to_owned());
        true
    }

    /// The folder the workspace creator's file picker opens at, once a
    /// `.code-workspace` file was picked.
    pub fn last_vscode_dir(&self) -> Option<&str> {
        self.ui.last_vscode_dir.as_deref()
    }

    /// Records the folder the workspace creator's file picker opens at next;
    /// returns whether it changed, so the caller knows whether to save.
    pub fn set_last_vscode_dir(&mut self, dir: &str) -> bool {
        if self.ui.last_vscode_dir.as_deref() == Some(dir) {
            return false;
        }
        self.ui.last_vscode_dir = Some(dir.to_owned());
        true
    }

    /// Replaces the tailnet hosts the host picker offers.
    pub fn set_saved_hosts(&mut self, hosts: Vec<SavedHost>) {
        self.ui.saved_hosts = hosts;
    }

    /// The session count last recorded for the tailnet host `host`.
    pub fn host_session_count(&self, host: &str) -> Option<u32> {
        self.ui.host_session_counts.get(host).copied()
    }

    /// Records `host`'s session count; returns whether it changed, so the
    /// caller knows whether to save.
    pub fn set_host_session_count(&mut self, host: &str, count: u32) -> bool {
        self.ui.host_session_counts.insert(host.to_owned(), count) != Some(count)
    }

    /// Drops `host`'s recorded session count; returns whether it had one.
    pub fn forget_host_session_count(&mut self, host: &str) -> bool {
        self.ui.host_session_counts.remove(host).is_some()
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests assert preconditions with expect; failure messages aid debugging"
)]
mod tests {
    use super::*;
    use crate::appearance::{ACCENT_PRESETS, ThemeBase};
    use crate::target::HostKey;
    use protocol::{DaemonMessage, RepoEntry};
    use serde_json::json;

    fn repo_fixture(id: &str, accent: Option<&str>) -> RepoEntry {
        let appearance = accent.map_or_else(|| json!({}), |color| json!({ "accent_color": color }));
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "path": format!("D:/src/{id}"),
            "appearance": appearance,
        }))
        .expect("repo fixture")
    }

    fn model_with_repos(repos: Vec<RepoEntry>) -> SidebarModel {
        let mut model = SidebarModel::default();
        model.apply(&HostKey::Local, &DaemonMessage::Repos { repos });
        model
    }

    fn repo_header(id: &str) -> Container {
        Container {
            key: format!("repo:{id}"),
            id: id.to_owned(),
            kind: ContainerKind::Repo,
            plain: false,
            name: id.to_owned(),
            summary: None,
            hover: None,
            path: None,
            leaves: Vec::new(),
            attention: false,
            collapsed: false,
            host: HostKey::Local,
        }
    }

    #[test]
    fn container_accent_gives_three_default_repos_distinct_colours() {
        let model = model_with_repos(vec![
            repo_fixture("gate", None),
            repo_fixture("rustling-tulip", None),
            repo_fixture("tc3d", None),
        ]);
        let accents: Vec<u32> = ["gate", "rustling-tulip", "tc3d"]
            .iter()
            .map(|id| {
                model
                    .container_accent(&repo_header(id))
                    .expect("a git repo header has an accent")
            })
            .collect();
        let mut distinct = accents.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), 3, "three repos differ: {accents:?}");
    }

    #[test]
    fn container_accent_repo_with_its_own_keeps_it_and_takes_no_slot() {
        let with_own = model_with_repos(vec![
            repo_fixture("gate", Some("#38bdf8")),
            repo_fixture("rustling-tulip", None),
            repo_fixture("tc3d", None),
        ]);
        assert_eq!(
            with_own.container_accent(&repo_header("gate")),
            Some(0x0038_bdf8)
        );
        let defaults_only = model_with_repos(vec![
            repo_fixture("rustling-tulip", None),
            repo_fixture("tc3d", None),
        ]);
        for id in ["rustling-tulip", "tc3d"] {
            assert_eq!(
                with_own.container_accent(&repo_header(id)),
                defaults_only.container_accent(&repo_header(id)),
                "{id} keeps its slot when gate has its own accent"
            );
        }
    }

    #[test]
    fn container_accent_repos_without_their_own_take_slots_under_a_theme_accent() {
        let mut model = model_with_repos(vec![
            repo_fixture("gate", None),
            repo_fixture("rustling-tulip", None),
            repo_fixture("tc3d", None),
        ]);
        let theme = ThemeBase {
            accent: 0x12_3456,
            ..ThemeBase::default()
        };
        model.set_theme_base(theme);
        let ids = ["gate", "rustling-tulip", "tc3d"];
        let slots = appearance::default_accent_slots(&ids);
        for (&id, &slot) in ids.iter().zip(&slots) {
            assert_eq!(
                model.container_accent(&repo_header(id)),
                Some(ACCENT_PRESETS[slot].shown(theme.accent)),
                "{id} takes slot {slot}"
            );
        }
    }

    #[test]
    fn container_accent_of_a_plain_folder_stays_none() {
        let model = model_with_repos(vec![repo_fixture("gate", None)]);
        let plain = Container {
            plain: true,
            ..repo_header("gate")
        };
        assert_eq!(model.container_accent(&plain), None);
    }
}
