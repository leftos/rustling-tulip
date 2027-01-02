//! Wire protocol between the rustling-tulip daemon and its clients.
//!
//! All messages are JSON-encoded. Both directions are tagged enums (`type` field)
//! so that adding a new variant is backward-compatible: older peers either match a
//! known variant or surface an `Error` for the unknown one.

pub mod env_rows;
pub mod error_codes;

mod accounts;
mod agent;
mod appearance;
mod catalog;
mod chat;
mod client_message;
mod costs;
mod daemon_message;
mod dashboard;
mod devices;
mod dispatch;
mod features;
mod gate;
mod gate_log;
mod git;
mod handshake;
mod history;
mod host_fs;
mod inbound;
mod linear;
mod perf;
mod plan;
mod presets;
mod preview;
mod push;
mod remote;
mod screen;
mod session;
mod spawn;
mod summary;
mod tabs;
mod workspace;
mod worktree;

pub use accounts::*;
pub use agent::*;
pub use appearance::*;
pub use catalog::*;
pub use chat::*;
pub use client_message::*;
pub use costs::*;
pub use daemon_message::*;
pub use dashboard::*;
pub use devices::*;
pub use dispatch::*;
pub use features::*;
pub use gate::*;
pub use gate_log::*;
pub use git::*;
pub use handshake::*;
pub use history::*;
pub use host_fs::*;
pub use inbound::*;
pub use linear::*;
pub use perf::*;
pub use plan::*;
pub use presets::*;
pub use preview::*;
pub use push::*;
pub use remote::*;
pub use screen::*;
pub use session::*;
pub use spawn::*;
pub use summary::*;
pub use tabs::*;
pub use workspace::*;
pub use worktree::*;

include!(concat!(env!("OUT_DIR"), "/protocol_version.rs"));

pub(crate) fn default_true() -> bool {
    true
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::panic,
    reason = "tests assert preconditions with expect/panic; failure messages aid debugging"
)]
mod tests;
