//! One sample of the daemon's and the machine's load.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// One performance sample ([`crate::DaemonMessage::Perf`]). CPU is a percent of
/// the whole machine (every core together is 100); memory is in bytes. A
/// CPU figure is `None` when the daemon has no earlier reading to measure
/// against, as in the first sample after a subscribe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerfSample {
    /// When the sample was read.
    pub at: DateTime<Utc>,
    /// The daemon's sampling interval, so a client sizes its history.
    #[serde(default)]
    pub interval_ms: u32,
    /// The machine as a whole.
    #[serde(default)]
    pub machine: MachineSample,
}

/// The machine's CPU and memory in a [`PerfSample`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MachineSample {
    #[serde(default)]
    pub cpu_percent: Option<f32>,
    #[serde(default)]
    pub mem_used_bytes: u64,
    #[serde(default)]
    pub mem_total_bytes: u64,
}
