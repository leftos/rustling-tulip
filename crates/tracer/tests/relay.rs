//! `rt-tracer relay` reaches the relay and not the tracer's own command line.

use std::process::Command;

#[test]
fn a_leading_relay_argument_starts_the_relay() -> anyhow::Result<()> {
    // Port 0 is refused before the relay looks at anything else, so nothing is
    // started and it does not matter whether the test runs elevated. The
    // tracer's own command line would end with 2.
    let output = Command::new(env!("CARGO_BIN_EXE_rt-tracer"))
        .args(["relay", "--config-dir", ".", "--build", "b1", "--port", "0"])
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let code = output.status.code();
    anyhow::ensure!(code == Some(1), "it ended with {code:?}: {stderr}");
    anyhow::ensure!(stderr.contains("--port"), "{stderr}");
    Ok(())
}
