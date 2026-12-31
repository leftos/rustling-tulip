//! Stand-in peers, openers, notifiers and autostart the shot hands the client.

use std::path::{Path, PathBuf};

use anyhow::Result;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use rustling_tulip_native::connection_picker::{PeerSource, SshTestCancel, SshTester};
use rustling_tulip_native::target::SshHost;
use rustling_tulip_native::{Notifier, NotifyState, OpenFailure, Opener, remote_access::Autostart};
use tailnet::{PeerStatus, Status, TailnetError};

/// The owner's tailnet as the `connections` shots see it: this PC and one
/// online laptop.
pub(super) struct ShotPeers;

impl PeerSource for ShotPeers {
    fn status(&self) -> Result<Status, TailnetError> {
        let node = |name: &str| PeerStatus {
            dns_name: format!("{name}."),
            user_id: 1,
            online: true,
            ..PeerStatus::default()
        };
        Ok(Status {
            self_node: Some(node("this-pc.tail1234.ts.net")),
            peer: [("nodekey:0".to_owned(), node("laptop.tail1234.ts.net"))]
                .into_iter()
                .collect(),
        })
    }
}

/// The error the `connections-scan-error` shot's Tailscale fails with.
const SHOT_SCAN_ERROR: &str = "Tailscale could not report this PC's tailnet: the local \
                               tailscaled service did not answer. Start Tailscale and sign \
                               in, then open Connections again.";

/// The text the picker shows for [`SHOT_SCAN_ERROR`]: the error's `Display`.
pub(super) fn shot_scan_error_text() -> String {
    TailnetError::Failed(SHOT_SCAN_ERROR.to_owned()).to_string()
}

/// A Tailscale whose every scan fails with [`SHOT_SCAN_ERROR`].
pub(super) struct ShotPeersFailed;

impl PeerSource for ShotPeersFailed {
    fn status(&self) -> Result<Status, TailnetError> {
        Err(TailnetError::Failed(SHOT_SCAN_ERROR.to_owned()))
    }
}

/// A Test connection that every host passes, so the shot runs no `ssh`.
pub(super) struct ShotSsh;

impl SshTester for ShotSsh {
    fn test(
        &self,
        _host: SshHost,
        _cancel: SshTestCancel,
    ) -> BoxFuture<'static, Result<(), String>> {
        futures::future::ready(Ok(())).boxed()
    }
}

/// An opener that opens nothing: the shot never leaves its window.
pub(super) struct NoOpener;

impl Opener for NoOpener {
    fn url(&self, _url: &str) -> Result<(), String> {
        Err("the shot opens nothing".to_owned())
    }

    fn scheme_registered(&self, _scheme: &str) -> bool {
        false
    }

    fn linear_app(&self, _url: &str) -> Result<(), String> {
        Err("the shot opens nothing".to_owned())
    }

    fn vscode(&self, _path: &Path, _line: u32, _column: u32) -> Result<(), OpenFailure> {
        Err(OpenFailure::Failed("the shot opens nothing".to_owned()))
    }

    fn vscode_folder(&self, _paths: &[PathBuf]) -> Result<(), OpenFailure> {
        Err(OpenFailure::Failed("the shot opens nothing".to_owned()))
    }

    fn vscode_workspace(&self, _path: &Path) -> Result<(), OpenFailure> {
        Err(OpenFailure::Failed("the shot opens nothing".to_owned()))
    }

    fn default_app(&self, _path: &Path) -> Result<(), String> {
        Err("the shot opens nothing".to_owned())
    }

    fn page(&self, _path: &Path, _suffix: &str) -> Result<(), String> {
        Err("the shot opens nothing".to_owned())
    }

    fn reveal(&self, _path: &Path) -> Result<(), String> {
        Err("the shot opens nothing".to_owned())
    }

    fn mapped_unc_hosts(&self) -> Vec<String> {
        Vec::new()
    }

    fn is_dangerous_type(&self, _extension: &str) -> bool {
        true
    }

    fn existing(&self, _reading: &Path) -> Option<Result<PathBuf, String>> {
        None
    }

    /// The shot's fake paths count as present, so its menus draw their open
    /// rows enabled.
    fn path_exists(&self, _path: &Path) -> bool {
        true
    }

    fn is_file(&self, _path: &Path) -> bool {
        true
    }

    fn repo_files(&self, _dir: &Path) -> Option<(PathBuf, Vec<String>)> {
        None
    }
}

/// A notifier that shows nothing and reports notifications on.
pub(super) struct NoNotifier;

impl Notifier for NoNotifier {
    fn notify(&self, _title: &str, _body: &str, _silent: bool, _launch: Option<&str>) {}

    fn state(&self) -> NotifyState {
        NotifyState::On
    }

    fn suppressed(&self) -> bool {
        false
    }

    fn user_busy(&self) -> bool {
        false
    }
}

/// A login launch that is off and never touches the registry.
pub(super) struct NoAutostart;

impl Autostart for NoAutostart {
    fn get(&self) -> Result<bool, String> {
        Ok(false)
    }

    fn set(&self, _enabled: bool) -> Result<(), String> {
        Ok(())
    }
}
