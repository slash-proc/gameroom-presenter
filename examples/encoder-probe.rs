//! Encode synthetic frames through the production capture environment; no desktop or audio capture.
use anyhow::{Result, ensure};
use std::{io::Write, time::Duration};

#[tokio::main]
async fn main() -> Result<()> {
    let output = tokio::time::timeout(
        Duration::from_secs(30),
        gameroom::local_capture::command()?
            .arg("--probe-encoder")
            .args(std::env::args_os().skip(1))
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    std::io::stdout().write_all(&output.stdout)?;
    std::io::stderr().write_all(&output.stderr)?;
    ensure!(output.status.success(), "Encoder probe failed");
    Ok(())
}
