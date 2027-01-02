//! The `Shot` request: its arguments, the files it seeds and the layout it starts from.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use rustling_tulip_native::builtin_themes::DRACULA;
use rustling_tulip_native::theme_store::{THEMES_DIR, ThemeStore};
use serde_json::{Value, json};

use crate::consts::{SHOT_INSTALLER, SHOT_LAB_HOST, SHOT_PHONE_COPIES, SHOT_TAILNET_HOST};
use crate::phone_data::shot_phone_local_path;
use crate::texts::{
    FOOTER_OLD, README_MD, SHOT_PHONE_MD, SHOT_PHONE_MD_PATH, SHOT_PHONE_RS, SHOT_PHONE_RS_PATH,
};
use crate::view::View;

/// The file the `viewer` shot views, and the line its open asks for.
const VIEWER_FILE: &str = "footer.rs";

/// The file the `viewer-md` shot views.
const VIEWER_MD_FILE: &str = "README.md";

/// What to show and where to write it.
pub(super) struct Shot {
    pub(super) view: View,
    pub(super) out: PathBuf,
    pub(super) ui_dir: PathBuf,
}

impl Shot {
    pub(super) fn from_args(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let view = View::parse(args.next().as_deref().unwrap_or("main"))?;
        let out = match args.next() {
            Some(out) => PathBuf::from(out),
            None => default_dir()?.join(format!("{}.png", view.name())),
        };
        if let Some(extra) = args.next() {
            bail!("unexpected argument {extra:?}; usage: shot [<view>] [<out.png>]");
        }
        let out = std::path::absolute(&out)
            .with_context(|| format!("resolving the output path {}", out.display()))?;
        let dir = out
            .parent()
            .with_context(|| format!("the output path {} has no folder", out.display()))?;
        let ui_dir = dir.join(".ui");
        Ok(Self { view, out, ui_dir })
    }

    /// The sample file the view needs in place before it draws, if any.
    #[expect(
        clippy::too_many_lines,
        reason = "a flat exhaustive match over the views"
    )]
    fn sample_text(&self) -> Option<&'static str> {
        match self.view {
            View::Viewer => Some(FOOTER_OLD),
            View::ViewerMd => Some(README_MD),
            View::Main
            | View::MainCompact
            | View::MainTabs
            | View::MainNarrow
            | View::SourceControl
            | View::Diff
            | View::DiffWrap
            | View::Settings
            | View::SettingsClaude
            | View::Spawn
            | View::Jump
            | View::Dashboard
            | View::DashboardCompact
            | View::DashboardRepo
            | View::DashboardRepoNarrow
            | View::Connections
            | View::ConnectionsSsh
            | View::ConnectionsScanError
            | View::Menu
            | View::Update
            | View::UpdateNotes
            | View::UpdateCountdown
            | View::Chat
            | View::ChatCompact
            | View::ChatModelPicker
            | View::ChatBtw
            | View::ChatWaiting
            | View::ChatDraftClear
            | View::Summary
            | View::Themes
            | View::ThemesEdit
            | View::MultiHost
            | View::SpawnHosts
            | View::SettingsHosts
            | View::SettingsDashboard
            | View::SettingsLinear
            | View::SettingsAccounts
            | View::SettingsAccountsRows
            | View::SettingsSounds
            | View::SettingsToastPosition
            | View::Accounts
            | View::Gates
            | View::GatesHosts
            | View::GatesReserved
            | View::GateLog
            | View::GateLogFind
            | View::Costs
            | View::Plan
            | View::PlanEmpty
            | View::PlanError
            | View::PlanBacklog
            | View::PlanDetail
            | View::PlanDetailNarrow
            | View::PlanDetailStart
            | View::PlanDetailAnswer
            | View::OpenShell
            | View::SafeStart
            | View::PanesAccent
            | View::PanesAccentChosen
            | View::UpdateHost
            | View::UpdateHostBreaks
            | View::Dispatch
            | View::DispatchLog
            | View::Subagents
            | View::HostRebind
            | View::Perf
            | View::Exited
            | View::Abandoned
            | View::EmptyMain
            | View::FirstConnect
            | View::PhoneHome
            | View::PhoneHomeSorted
            | View::PhoneHomeHosts
            | View::PhoneUpdateHost
            | View::PhoneUpdateHostBreaks
            | View::PhoneHomeLinear
            | View::PhoneSheet
            | View::PhoneSession
            | View::PhoneSessionSheet
            | View::PhoneSessionWaiting
            | View::PhoneComposerEdit
            | View::PhoneTerminal
            | View::PhoneLinear
            | View::PhoneLinearTitle
            | View::PhoneSettings
            | View::PhoneSettingsAppearance
            | View::PhoneSettingsKeys
            | View::PhoneSettingsKeyEdit
            | View::PhoneSettingsReplies
            | View::PhoneSettingsReplyGroup
            | View::PhoneSpawn
            | View::PhoneSpawnTarget
            | View::PhoneSpawnAdvanced
            | View::PhoneViewer
            | View::PhoneViewerMd
            | View::PhoneBrowser
            | View::PhoneIpad
            | View::PhoneIpadPortrait
            | View::PhoneIpadCollapsed
            | View::PhoneLandscapeHome
            | View::PhoneLandscapeTerminal
            | View::PhonePairing
            | View::Toast => None,
        }
    }

    /// Creates the output folders and clears the layout an earlier run saved,
    /// so every run starts from the same state; a `main-compact` shot then
    /// seeds the sidebar's compact leaf density, which no keystroke in a
    /// cloaked window can reach.
    pub(super) fn prepare(&self) -> Result<()> {
        std::fs::create_dir_all(&self.ui_dir)
            .with_context(|| format!("creating {}", self.ui_dir.display()))?;
        let saved = self.ui_dir.join("native-ui.json");
        if let Err(err) = std::fs::remove_file(&saved)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(err).with_context(|| format!("clearing {}", saved.display()));
        }
        let sample_text = self.sample_text();
        if let Some(text) = sample_text {
            let sample = self.viewer_sample();
            return std::fs::write(&sample, text)
                .with_context(|| format!("writing {}", sample.display()));
        }
        if matches!(self.view, View::Update | View::UpdateNotes) {
            let installer = self.ui_dir.join(SHOT_INSTALLER);
            return std::fs::write(&installer, b"stand-in installer")
                .with_context(|| format!("writing {}", installer.display()));
        }
        if self.view == View::Themes {
            return self.seed_themes();
        }
        let state = match self.view {
            View::MainCompact => compact_ui_state(),
            View::MainTabs => json!({ "sidebar_view": "tabs" }),
            View::DiffWrap => json!({ "diff_wrap": true }),
            View::Dashboard => json!({ "dashboard": { "view": "by_status" } }),
            View::DashboardCompact => json!({ "dashboard": { "view": "compact" } }),
            View::DashboardRepo | View::DashboardRepoNarrow => {
                json!({ "dashboard": { "view": "repo" } })
            }
            View::Connections | View::ConnectionsSsh | View::ConnectionsScanError => {
                connections_ui_state()
            }
            View::MultiHost
            | View::HostRebind
            | View::SpawnHosts
            | View::SettingsHosts
            | View::GatesHosts
            | View::UpdateHost
            | View::UpdateHostBreaks => multi_host_ui_state(),
            View::Perf => perf_ui_state(),
            View::PhoneHomeSorted => phone_home_sorted_ui_state(),
            View::PhoneHomeHosts | View::PhoneSpawnTarget => phone_home_hosts_ui_state(),
            View::PhoneIpadCollapsed => phone_ipad_collapsed_ui_state(),
            view if view.is_phone() => phone_home_ui_state(),
            _ => return Ok(()),
        };
        let layout = serde_json::to_vec_pretty(&state)
            .with_context(|| format!("serializing the layout for {}", saved.display()))?;
        std::fs::write(&saved, layout).with_context(|| format!("writing {}", saved.display()))?;
        if matches!(self.view, View::PhoneViewer | View::PhoneViewerMd) {
            return self.seed_phone_viewer();
        }
        Ok(())
    }

    /// Writes the `themes` shot's user themes: one good, one that does not
    /// parse, and one named after a built-in. A run starts from none.
    fn seed_themes(&self) -> Result<()> {
        let dir = self.ui_dir.join(THEMES_DIR);
        if let Err(err) = std::fs::remove_dir_all(&dir)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(err).with_context(|| format!("clearing {}", dir.display()));
        }
        let id = ThemeStore::new(dir.clone())
            .save("Harbour", &DRACULA, Some("dracula"), Some("dracula"))
            .map_err(|err| anyhow!("saving the shot's theme: {err}"))?;
        std::fs::copy(dir.join(format!("{id}.json")), dir.join("nord.json"))
            .with_context(|| format!("writing the shadow file in {}", dir.display()))?;
        std::fs::write(dir.join("broken.json"), "{")
            .with_context(|| format!("writing the broken file in {}", dir.display()))
    }

    /// The file the `viewer` or `viewer-md` shot's tab views, beside the
    /// layout file.
    pub(super) fn viewer_sample(&self) -> PathBuf {
        let file = if self.view == View::ViewerMd {
            VIEWER_MD_FILE
        } else {
            VIEWER_FILE
        };
        self.ui_dir.join(file)
    }

    /// The fetched copy the `phone-viewer` or `phone-viewer-md` shot's page
    /// shows, under the shot's copies folder.
    fn seed_phone_viewer(&self) -> Result<()> {
        let (host_path, text) = if self.view == View::PhoneViewerMd {
            (SHOT_PHONE_MD_PATH, SHOT_PHONE_MD)
        } else {
            (SHOT_PHONE_RS_PATH, SHOT_PHONE_RS)
        };
        let path = self
            .ui_dir
            .join(SHOT_PHONE_COPIES)
            .join(shot_phone_local_path(host_path));
        let dir = path
            .parent()
            .with_context(|| format!("the copy {} has no folder", path.display()))?;
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
    }
}

/// The layout a `main-compact` shot starts from: the sidebar's leaves one
/// line each. A file holding the general section alone loads as the layout
/// defaults everywhere else, which is what a missing file loads as.
fn compact_ui_state() -> Value {
    json!({ "general": { "leaf_density": "compact" } })
}

/// The SSH host the `connections` shots have saved.
const SHOT_SSH_SAVED: &str = "me@buildbox";

/// The layout the `connections` shots start from: a saved tailnet host,
/// which had 4 sessions last time, and a saved SSH host switched off.
fn connections_ui_state() -> Value {
    json!({
        "saved_hosts": [
            { "name": SHOT_TAILNET_HOST, "port": 8787 },
            { "kind": "ssh", "name": SHOT_SSH_SAVED, "enabled": false },
        ],
        "host_session_counts": { SHOT_TAILNET_HOST: 4 },
    })
}

/// The layout the `multi-host` shot starts from: "box" and "lab" saved and
/// switched on, so launch connects both.
fn multi_host_ui_state() -> Value {
    json!({
        "saved_hosts": [
            { "name": SHOT_TAILNET_HOST, "port": 8787 },
            { "name": SHOT_LAB_HOST, "port": 8787 },
        ],
    })
}

/// The layout the `perf` shot starts from: the `multi-host` shot's, with
/// This PC and "box" tracked.
fn perf_ui_state() -> Value {
    let mut state = multi_host_ui_state();
    state["perf_tracked"] = json!(["local", SHOT_TAILNET_HOST]);
    state
}

/// The layout the `phone-home` shot starts from: "box" alone saved.
fn phone_home_ui_state() -> Value {
    json!({ "saved_hosts": [{ "name": SHOT_TAILNET_HOST, "port": 8787 }] })
}

/// The layout the `phone-home-sorted` shot starts from: the `phone-home`
/// one, Home in the Desktop tabs order.
fn phone_home_sorted_ui_state() -> Value {
    let mut state = phone_home_ui_state();
    state["phone_order"] = json!("desktop_tabs");
    state
}

/// The layout the `phone-ipad-collapsed` shot starts from: the
/// `phone-home` fixture's, its list collapsed.
fn phone_ipad_collapsed_ui_state() -> Value {
    let mut state = phone_home_ui_state();
    state["phone_list_collapsed"] = json!(true);
    state
}

/// The layout the `phone-home-hosts` shot starts from: "box", then "lab",
/// saved.
fn phone_home_hosts_ui_state() -> Value {
    json!({
        "saved_hosts": [
            { "name": SHOT_TAILNET_HOST, "port": 8787 },
            { "name": SHOT_LAB_HOST, "port": 8787 },
        ],
    })
}

/// `.tmp/shots` under the repo root.
fn default_dir() -> Result<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .context("the native client's folder has no repo root two levels up")?;
    Ok(root.join(".tmp").join("shots"))
}
