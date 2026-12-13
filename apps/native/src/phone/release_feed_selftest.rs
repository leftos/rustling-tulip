//! Launched with [`RELEASE_FEED_SELFTEST_ARG`], the app reads the newest
//! release from the release feed once, off the main thread, over the TLS
//! config the phone installs for the feed, and logs the version it found:
//! the simulator's run check (`tools/ios/sim-run.ps1`) passes the argument.

use anyhow::{Result, anyhow};

/// The launch argument that runs the feed read once at start.
pub const RELEASE_FEED_SELFTEST_ARG: &str = "--release-feed-selftest";

/// Runs the read on a thread of its own and logs
/// `phone: release feed self-test passed (<version>)` or
/// `phone: release feed self-test failed`.
pub fn start() {
    let spawned = std::thread::Builder::new()
        .name("release-feed-selftest".to_owned())
        .spawn(|| match read_newest() {
            Ok(version) => tracing::info!("phone: release feed self-test passed ({version})"),
            Err(err) => {
                tracing::warn!(error = %format!("{err:#}"), "phone: release feed self-test failed");
            }
        });
    if let Err(err) = spawned {
        tracing::warn!(error = %err, "phone: release feed self-test failed");
    }
}

/// The newest release the feed lists; a feed that lists none is the error.
fn read_newest() -> Result<semver::Version> {
    update_core::newest_release(&update_core::feed_base())?
        .ok_or_else(|| anyhow!("the release feed lists no release"))
}
