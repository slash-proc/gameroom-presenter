//! Captures three short local sessions; run in a disposable desktop test session.
use anyhow::{Context, Result, ensure};
use std::{io::Write, process::Stdio, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[tokio::main]
async fn main() -> Result<()> {
    let directory = std::env::var_os("GAMEROOM_LOCAL_SMOKE_OUTPUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "build/local-capture-smoke".into());
    std::fs::create_dir_all(&directory)?;
    let window = if std::env::var_os("GAMEROOM_CAPTURE_WINDOW").is_some() {
        let list = gameroom::local_capture::windows().await?;
        Some(
            list.windows
                .into_iter()
                .find(|window| window.title == "Gameroom capture test window")
                .context("Capture test window was not listed")?
                .id,
        )
    } else {
        None
    };
    if let Some(window) = &window {
        std::fs::write(directory.join("window-target"), window)?;
    }
    for (index, (width, height)) in [(640, 360), (1280, 720), (640, 360)]
        .into_iter()
        .enumerate()
    {
        let mut command = gameroom::local_capture::command()?;
        let prepared = window.is_some() && std::env::var_os("GAMEROOM_PREPARE_WINDOW").is_some();
        if prepared {
            command.args(["--prepare-window", window.as_ref().unwrap()]);
        } else {
            command.args([
                width.to_string(),
                height.to_string(),
                "30".into(),
                "3000".into(),
                "h264".into(),
            ]);
            if std::env::var_os("GAMEROOM_TEST_PATTERN").is_some() {
                command.arg("--test-pattern");
            }
            if let Some(window) = &window {
                command.args(["--window", window]);
            }
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()?;
        let mut control = child.stdin.take().context("Helper control pipe")?;
        let mut reader = BufReader::new(child.stdout.take().context("Helper media pipe")?);
        if prepared {
            let mut selected = String::new();
            tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut selected))
                .await??;
            let selected: serde_json::Value = serde_json::from_str(&selected)?;
            ensure!(
                selected["protocol"] == 1 && selected["selected"] == "window",
                "Window was not preselected"
            );
            ensure!(
                tokio::time::timeout(Duration::from_millis(200), reader.read_u8())
                    .await
                    .is_err(),
                "Prepared source produced media before Start stream"
            );
            control
                .write_all(format!("start {width} {height} 30 3000 h264\n").as_bytes())
                .await?;
        }
        let mut format = String::new();
        tokio::time::timeout(Duration::from_secs(150), reader.read_line(&mut format)).await??;
        let format: serde_json::Value = serde_json::from_str(&format)?;
        ensure!(format["protocol"] == 1, "Unsupported helper protocol");
        ensure!(
            format["codec"] == "h264",
            "Capture changed the requested H.264 codec"
        );
        let mut capture = std::fs::File::create(directory.join(format!("capture-{index}.gsw")))?;
        let mut video = 0;
        let mut audio = 0;
        let mut requested_at = None;
        let mut requested_idr = false;
        let mut last_pts = [0; 3];
        let mut sequence = 0;
        while video < 60 {
            let mut header = [0u8; 32];
            tokio::time::timeout(Duration::from_secs(10), reader.read_exact(&mut header)).await??;
            ensure!(
                &header[..4] == b"GSW1" && header[4] == 1,
                "Invalid media header"
            );
            let kind = header[5] as usize;
            ensure!(kind == 1 || kind == 2, "Unknown track");
            let length = u32::from_le_bytes(header[12..16].try_into()?) as usize;
            ensure!(
                (1..=4 * 1024 * 1024).contains(&length),
                "Invalid media length"
            );
            let mut payload = vec![0; length];
            reader.read_exact(&mut payload).await?;
            let pts = u64::from_le_bytes(header[16..24].try_into()?);
            ensure!(pts >= last_pts[kind], "Media timestamp went backwards");
            last_pts[kind] = pts;
            ensure!(
                u32::from_le_bytes(header[8..12].try_into()?) == sequence,
                "Media sequence skipped"
            );
            sequence += 1;
            if kind == 1 {
                ensure!(header[7] == 1, "Fallback header must identify H.264");
                if video == 0 {
                    ensure!(header[6] & 1 == 1, "Stream must start with an IDR");
                }
                video += 1;
                if let Some(after) = requested_at {
                    if video > after && header[6] & 1 == 1 {
                        requested_idr = true;
                    }
                }
                if video == 20 {
                    control.write_all(b"keyframe\n").await?;
                    requested_at = Some(video);
                }
            } else {
                audio += 1;
            }
            capture.write_all(&header)?;
            capture.write_all(&payload)?;
        }
        ensure!(
            requested_idr,
            "Viewer join did not produce the requested IDR"
        );
        if std::env::var_os("GAMEROOM_REQUIRE_AUDIO").is_some() {
            ensure!(audio > 20, "Expected system audio packets");
        }
        control.write_all(b"stop\n").await?;
        drop(control);
        ensure!(
            tokio::time::timeout(Duration::from_secs(3), child.wait())
                .await??
                .success(),
            "Helper did not shut down cleanly"
        );
        std::fs::write(
            directory.join(format!("capture-{index}.json")),
            serde_json::to_vec_pretty(&serde_json::json!({
                "format":format, "width":width,"height":height,"video":video,"audio":audio,"requested_idr":requested_idr,"clean_stop":true
            }))?,
        )?;
        println!(
            "Local capture {index}: {video} frames, {audio} audio packets, requested IDR and clean stop"
        );
    }
    Ok(())
}
