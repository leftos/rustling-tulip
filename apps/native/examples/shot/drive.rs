//! Drives the shot's window to its view: the click and key steps per shot.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui::{App, Window, px};
use rustling_tulip_native::TranscriptView;
use rustling_tulip_native::chat::PaneView;
use rustling_tulip_native::{FOOTER_HEIGHT, RAIL_ITEM_HEIGHT, RAIL_WIDTH, RootView};

use crate::capture::press;
use crate::consts::{CHAT_OPEN_STRETCH, SHOT_RUN_PANE, SUMMARY_OPEN_LINE};
use crate::costs::open_costs;
use crate::fakes::ShotPeersFailed;
use crate::gate_log::GATE_LOG_WORD;
use crate::plan::{
    PLAN_ANSWER_ISSUE, PLAN_START_ISSUE, open_plan, open_plan_backlog, open_plan_detail,
    open_plan_detail_of,
};
use crate::settings::{
    drive_claude_page, drive_connections_ssh, drive_settings_accounts,
    drive_settings_accounts_rows, drive_settings_dashboard, drive_settings_linear,
    drive_settings_sounds, drive_settings_toast_position, drive_themes, drive_themes_edit,
    drive_update, drive_update_notes, open_menu, open_picker, open_picker_over, open_update_host,
};
use crate::texts::FOOTER_LOG;
use crate::view::View;
use crate::win32;

/// The Source control item's place on the rail, after Sessions and Needs You.
/// The rail's buttons stack from its top with no gap, each
/// [`RAIL_ITEM_HEIGHT`] tall.
const SOURCE_CONTROL_ITEM: f32 = 2.0;

/// The Dashboard button's place on the rail, after the three panel items.
const DASHBOARD_ITEM: f32 = 3.0;

const VIEWER_LINE: u32 = 30;

/// The folder the `open-shell` shot puts in the Open a shell dialog: longer
/// than its field.
const SHOT_SHELL_FOLDER: &str = r"C:\Users\someone\source\repos\a-very-long-folder-name\with\several\levels\of\nesting\to-overflow-the-field";

/// The jump palette query the `host-rebind` shot runs: its row for "box".
const SHOT_REBIND_QUERY: &str = "rebind box";

/// Switches pane `p1` to its chat, which opens in Compact and follows its
/// bottom.
fn open_chat(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| root.toggle_pane_view("p1", window, cx));
    Ok(())
}

/// Switches the pane following the `dispatch-log` shot's run to its log.
fn show_run_log(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.set_pane_transcript_view(SHOT_RUN_PANE, TranscriptView::Log, cx);
    });
    Ok(())
}

/// Opens the Plan tab and `identifier`'s detail, then on the second step its
/// Start form, or with `answer` its Answer in a session form.
fn drive_plan_start_form(
    identifier: &str,
    answer: bool,
    step: usize,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    if step == 0 {
        return open_plan_detail_of(identifier, window, cx);
    }
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.open_plan_start_form(answer, window, cx);
    });
    Ok(())
}

/// Sends the input that opens `view`: a keystroke dispatched in the window,
/// or, where no key opens it, a click posted to the window at `address`;
/// the `viewer` view opens a viewer tab of `sample` at a line, as a link
/// does. `step` counts the rounds of [`View::steps`].
#[expect(
    clippy::too_many_lines,
    reason = "a flat exhaustive match over the views"
)]
pub(super) fn drive(
    view: View,
    step: usize,
    address: usize,
    sample: &Path,
    window: &mut Window,
    cx: &mut App,
) -> Result<()> {
    match view {
        View::Main
        | View::MainCompact
        | View::MainTabs
        | View::MainNarrow
        | View::MultiHost
        | View::GateLog
        | View::SafeStart
        | View::PanesAccent
        | View::UpdateCountdown
        | View::Dispatch
        | View::Subagents
        | View::Exited
        | View::Abandoned
        | View::EmptyMain
        | View::FirstConnect
        | View::Toast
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
        | View::PhonePairing => Ok(()),
        View::DispatchLog => show_run_log(window, cx),
        View::PanesAccentChosen => drive_panes_accent_chosen(step, window, cx),
        View::Accounts => open_accounts(window, cx),
        View::Gates | View::GatesHosts | View::GatesReserved => show_gates(window, cx),
        View::GateLogFind => find_in_gate_log(step, window, cx),
        View::Costs => open_costs(window, cx),
        View::Plan | View::PlanEmpty | View::PlanError => open_plan(window, cx),
        View::PlanBacklog => open_plan_backlog(window, cx),
        View::PlanDetail | View::PlanDetailNarrow => open_plan_detail(window, cx),
        View::PlanDetailStart => drive_plan_start_form(PLAN_START_ISSUE, false, step, window, cx),
        View::PlanDetailAnswer => drive_plan_start_form(PLAN_ANSWER_ISSUE, true, step, window, cx),
        View::Perf => open_perf_menu(window, cx),
        View::HostRebind => drive_host_rebind(step, window, cx),
        View::OpenShell => open_shell(window, cx),
        View::SourceControl => {
            let y = (SOURCE_CONTROL_ITEM + 0.5) * RAIL_ITEM_HEIGHT;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the rail's middle lies within a few hundred logical pixels"
            )]
            let at = ((RAIL_WIDTH / 2.0).round() as i32, y.round() as i32);
            win32::click(address, at)
        }
        View::Diff | View::DiffWrap => press("ctrl-3", window, cx),
        View::Settings => press("ctrl-,", window, cx),
        View::SettingsClaude | View::SettingsHosts => drive_claude_page(step, address, window, cx),
        View::SettingsSounds => drive_settings_sounds(window, cx),
        View::SettingsToastPosition => drive_settings_toast_position(window, cx),
        View::SettingsAccounts => drive_settings_accounts(step, address, window, cx),
        View::SettingsAccountsRows => drive_settings_accounts_rows(step, address, window, cx),
        View::Spawn => {
            press("ctrl-shift-n", window, cx)?;
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| root.open_spawn_target_list(window, cx));
            Ok(())
        }
        View::SpawnHosts => press("ctrl-shift-n", window, cx),
        View::Jump => press("ctrl-shift-p", window, cx),
        View::Dashboard if step == 1 => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| {
                root.toggle_dashboard_drawer(DRAWER_SESSION, cx);
            });
            Ok(())
        }
        View::Dashboard
        | View::DashboardCompact
        | View::DashboardRepo
        | View::DashboardRepoNarrow => {
            let y = (DASHBOARD_ITEM + 0.5) * RAIL_ITEM_HEIGHT;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the rail's middle lies within a few hundred logical pixels"
            )]
            let at = ((RAIL_WIDTH / 2.0).round() as i32, y.round() as i32);
            win32::click(address, at)
        }
        View::Viewer => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            let path = sample.to_string_lossy().into_owned();
            root.update(cx, |root, _| root.open_viewer(&path, Some(VIEWER_LINE)));
            Ok(())
        }
        View::ViewerMd => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            let path = sample.to_string_lossy().into_owned();
            root.update(cx, |root, _| root.open_viewer(&path, None));
            Ok(())
        }
        View::Connections => open_picker(window, cx),
        View::UpdateHost | View::UpdateHostBreaks => open_update_host(window, cx),
        View::ConnectionsScanError => open_picker_over(Arc::new(ShotPeersFailed), window, cx),
        View::Themes => drive_themes(step, window, cx),
        View::ThemesEdit => drive_themes_edit(step, window, cx),
        View::ConnectionsSsh => drive_connections_ssh(step, window, cx),
        View::Menu => open_menu(window, cx),
        View::Update => drive_update(step, address, window, cx),
        View::UpdateNotes => drive_update_notes(step, window, cx),
        View::SettingsDashboard => drive_settings_dashboard(step, address, window, cx),
        View::SettingsLinear => drive_settings_linear(step, window, cx),
        View::Chat if step == 2 => win32::wheel_down(address, CHAT_TAIL_POINT, CHAT_TAIL_NOTCHES),
        View::ChatCompact | View::ChatModelPicker | View::ChatBtw | View::ChatWaiting => {
            open_chat(window, cx)
        }
        View::ChatDraftClear if step == 0 => open_chat(window, cx),
        View::ChatDraftClear => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| {
                root.arm_draft_clear("s-petal");
                cx.notify();
            });
            Ok(())
        }
        View::Chat => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| {
                if step == 0 {
                    root.toggle_pane_view("p1", window, cx);
                } else {
                    root.toggle_stretchtext("s-petal", "a1", CHAT_OPEN_STRETCH, cx);
                    root.toggle_chat_card("s-petal", "t3", cx);
                    root.toggle_chat_tail("s-petal", "t3", 0, FOOTER_LOG, cx);
                }
            });
            Ok(())
        }
        View::Summary => {
            let root = window
                .root::<RootView>()
                .flatten()
                .context("the window has no root view")?;
            root.update(cx, |root, cx| {
                if step == 0 {
                    root.set_pane_view("p1", PaneView::Summary, window, cx);
                } else {
                    root.toggle_summary_line("s-petal", SUMMARY_OPEN_LINE, cx);
                }
            });
            Ok(())
        }
    }
}

/// Step `step` of the `gate-log-find` shot: opens the gate log tab's find bar,
/// then types its word.
fn find_in_gate_log(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
    if step == 0 {
        return press("ctrl-f", window, cx);
    }
    for c in GATE_LOG_WORD.chars() {
        press(&c.to_string(), window, cx)?;
    }
    Ok(())
}

/// Step `step` of the `panes-accent-chosen` shot: opens the jump palette,
/// then types the Periwinkle pane's label and presses Enter, which focuses
/// it through the tab's own focus. A click cannot do it: the cloaked window
/// never becomes active, so a press on a pane raises no focus event for the
/// tab to record.
fn drive_panes_accent_chosen(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
    if step == 0 {
        return press("ctrl-shift-p", window, cx);
    }
    for c in "periwinkle".chars() {
        press(&c.to_string(), window, cx)?;
    }
    press("enter", window, cx)
}

/// Step `step` of the `host-rebind` shot: opens the jump palette, then runs
/// its `Rebind box's sessions…` row, which opens the dialog over "box".
fn drive_host_rebind(step: usize, window: &mut Window, cx: &mut App) -> Result<()> {
    if step == 0 {
        return press("ctrl-shift-p", window, cx);
    }
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.quick_jump_set_query(SHOT_REBIND_QUERY, window, cx);
    });
    press("enter", window, cx)
}

/// A point on the `chat` shot's rows, under the Tail box, and how far the
/// wheel turns there to bring the box into view.
const CHAT_TAIL_POINT: (i32, i32) = (660, 155);

const CHAT_TAIL_NOTCHES: i16 = -3;

/// Shows the Gates panel.
fn show_gates(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| root.show_gates(window, cx));
    Ok(())
}

/// Opens the CPU and RAM pills' menu, as a right-click on This PC's pill
/// does, but just above the footer so the shot shows the pills under it.
fn open_perf_menu(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    let at = gpui::point(
        px(PERF_MENU_X),
        window.viewport_size().height - px(FOOTER_HEIGHT + PERF_MENU_HEIGHT),
    );
    root.update(cx, |root, cx| root.open_perf_menu(at, cx));
    Ok(())
}

/// How far from the window's left edge the `perf` shot opens its menu.
const PERF_MENU_X: f32 = 420.0;

/// Room for the `perf` shot's menu above the footer: its header and three
/// machine rows.
const PERF_MENU_HEIGHT: f32 = 130.0;

/// Opens the Open a shell dialog on This PC with [`SHOT_SHELL_FOLDER`] in
/// its folder field, the caret at its end.
fn open_shell(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.open_shell_dialog_with_folder(SHOT_SHELL_FOLDER, window, cx);
    });
    Ok(())
}

/// Opens the accounts popover from the footer's chip.
fn open_accounts(window: &mut Window, cx: &mut App) -> Result<()> {
    let root = window
        .root::<RootView>()
        .flatten()
        .context("the window has no root view")?;
    root.update(cx, |root, cx| {
        root.toggle_accounts();
        cx.notify();
    });
    Ok(())
}

/// The session whose drawer the `dashboard` shot opens: the asking one,
/// which names [`SHOT_ISSUE`].
const DRAWER_SESSION: &str = "s-ask";
