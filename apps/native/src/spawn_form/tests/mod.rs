//! The spawn form's unit tests, one file per part of the dialog; their shared
//! fixtures are in [`support`].

mod advanced;
mod args;
mod defaults;
mod duplicate;
mod env;
mod hosts;
mod initial_target;
mod lock;
mod support;
mod target_list;
mod worktree;

use protocol::{AgentSelection, DaemonMessage, OptionValue, WorktreeReusePolicy};
use serde_json::json;

use super::helpers::prefer_remote_base;
use super::*;
use crate::agent_options::FieldEditor;
use support::{
    Setup, box_host, box_inputs, branches, choice, claude_id, claude_settings, config,
    duplicate_on, duplicate_setup, duplicated, env, has, locked_setup, mode_of, model_of,
    open_repo, option_of, plain, press, ready_form, repo, request_of, same, session_in,
    single_group, stored_config, strings, submission, tabs, text, this_pc, workspace, worktree,
};
