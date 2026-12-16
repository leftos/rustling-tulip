//! The sidebar model's unit tests, one file per part of the model; their
//! shared fixtures are in [`support`].

mod attention;
mod density;
mod folds;
mod labels;
mod launch;
mod order_hosts;
mod persist;
mod phone;
mod placement;
mod popouts;
mod runs;
mod saved_hosts;
mod session_views;
mod settings_load;
mod slices;
mod sort_filter;
mod support;
mod tabs_view;
mod ui_file;

use protocol::{
    AgentDescriptor, AgentId, AgentSelection, AgentState, AttentionReason, ContainerRef,
    DaemonMessage, DispatchRunSnapshot, DispatchRunStatus as Run, GridNode, OptionValue,
    PaneFollow, RepoEntry, SessionChip, SessionKind, SessionMember, SessionMode, SessionSnapshot,
    SessionStatus, SpawnConfig, SpawnTarget, SplitDirection, SubagentSnapshot, TabEntry,
    WorkspaceEntry,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};

use crate::agent_options::test_selection as agent_selection;
use crate::appearance::AppColors;
use crate::chat::{ChatMode, PaneView};
use crate::connection_picker::SavedHost;
use crate::fonts::FontSettings;
use crate::phone::key_grid::{GridKey, KeyAction, NamedKey, Step, StepKey};
use crate::phone::quick_replies::ReplyGroup;
use crate::plan::PlanFilter;
use crate::popouts::{PopoutKey, SavedPopout};
use crate::runtime_icon::RuntimeIcon;
use crate::source_control::ScUiState;
use crate::start_guard::UI_FILE;
use crate::tabs::SessionRef;
use crate::tabs::tests::{follow_pane, pane, tab};
use crate::target::{HostKey, Target};
use crate::toast_stack::ToastAnchor;
use crate::transcript_view::TranscriptView;
use crate::window_state::WindowState;
use crate::{appearance, launch_last};

use super::host_slice::{HostSlice, host_container_key, host_fold_key};
use super::labels::{leaf_tooltip, subline};
use super::order::active_container_keys;
use super::rows::{CwdHome, TreeInputs, UNBOUND_HOVER};
use super::session_views::{SessionViews, TranscriptViews};
use super::settings::{DashboardSettings, SpawnDefaults};
use super::tab_tree::{TabHost, TabRollups, build_tab_containers};
use super::tree::{build_containers, container_key, leaf, session_fold_key};
use super::ui_state::clamp_width;
use super::*;
use support::{
    BOX, Fixture, TestDir, claude_descriptor, find_leaf, flag, ids, kept_ui_copies, keys, kinds,
    leaf_hosts, leaf_ids, leaf_kinds, load_released, model_with, nesting, refs, released_general,
    released_values, remote_host, row, run_of, saved, sessions_msg, sorted_keys, split2, subagent,
    talking, test_descriptor, two_host_model, v0_5_1_alpha_ui_file, with_subagents,
};
pub(crate) use support::{in_repo, repo, run, session, shell, workspace};
