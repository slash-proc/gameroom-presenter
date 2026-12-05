//! End-to-end smoke driver for the same worker used by the desktop GUI.
//! Requires an already paired Sunshine host; it never starts pairing or asks for a PIN.
use anyhow::{Context, Result, bail, ensure};
use gameroom::{
    model::{Config, Settings, directory},
    worker::{self, Command, Event},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender},
    time::{Duration, Instant},
};

fn configured_path(name: &str, fallback: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(fallback))
}

struct Session(Sender<Command>);
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.0.send(Command::Disconnect);
        std::thread::sleep(Duration::from_secs(2));
    }
}
fn private_write(path: &Path, value: &Value) -> Result<()> {
    use std::io::Write;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options.open(path)?;
    output.write_all(&serde_json::to_vec_pretty(value)?)?;
    Ok(())
}
fn next(events: &Receiver<Event>, deadline: Instant) -> Result<Event> {
    ensure!(
        Instant::now() < deadline,
        "Timed out waiting for the Rust relay smoke test"
    );
    match events.recv_timeout(
        deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_secs(1)),
    ) {
        Ok(event) => Ok(event),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(Event::Status(String::new())),
        Err(error) => Err(error.into()),
    }
}
fn report(event: &Event) -> Result<()> {
    match event {
        Event::Status(text) if !text.is_empty() => println!("Rust relay: {text}"),
        Event::Log(text) => {
            // Do not dump State/Config events: they contain credentials and viewing links.
            println!("Rust relay diagnostic: {}", text.replace('\n', " "));
        }
        Event::State(state) if state["ok"] == false || state["status"] == "error" => {
            bail!(
                "The server reported a relay error: {}",
                state["error"].as_str().unwrap_or("unknown")
            );
        }
        _ => {}
    }
    Ok(())
}
fn prepare_pairing(host: &str) -> Result<()> {
    ensure!(
        std::env::var_os("GAMEROOM_DATA").is_some(),
        "Set GAMEROOM_DATA to a directory under build/"
    );
    let hash = hex::encode(openssl::sha::sha256(host.as_bytes()));
    let destination = directory().join("pairing").join(&hash[..16]);
    fs::create_dir_all(&destination)?;
    for file in ["client.crt", "client.key", "unique-id", "sunshine.crt"] {
        let source = configured_path("GAMEROOM_SMOKE_PAIRING", "data/pairing").join(file);
        ensure!(source.exists(), "Existing pairing file is missing: {file}");
        fs::copy(source, destination.join(file))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            destination.join("client.key"),
            fs::Permissions::from_mode(0o600),
        )?;
    }
    Ok(())
}
fn main() -> Result<()> {
    let output = configured_path("GAMEROOM_SMOKE_OUTPUT", "build/browser");
    fs::create_dir_all(&output)?;
    for file in [
        "native-room.json",
        "change-settings",
        "stop-request",
        "native-relay-result.json",
        "native-room-result.json",
        "native-quality-applied",
        "native-stopped",
    ] {
        let _ = fs::remove_file(output.join(file));
    }
    let mut config = Config::default();
    config.server =
        std::env::var("SMOKE_SERVER").unwrap_or_else(|_| "https://localhost:18443".into());
    config.certificate = configured_path("GAMEROOM_SMOKE_CA", "data/tls/localhost.crt")
        .to_string_lossy()
        .into_owned();
    config.device_name = "Rust relay integration smoke".into();
    config.settings = Settings {
        host: std::env::var("SMOKE_HOST").unwrap_or_else(|_| "10.2.3.4".into()),
        width: 3840,
        height: 2160,
        fps: 120,
        bitrate: 60000,
        codec: "av1".into(),
        app_id: None,
    };
    config.save_settings = true;
    prepare_pairing(&config.settings.host)?;
    let bootstrap = fs::read_to_string(configured_path(
        "GAMEROOM_SMOKE_BOOTSTRAP",
        "data/control/bootstrap.env",
    ))
    .context("Start the updated server first")?;
    let admin_token = bootstrap
        .lines()
        .find_map(|line| line.strip_prefix("ADMIN_TOKEN="))
        .context("No admin token for this operator-only integration check")?
        .to_string();
    let enrollment_token = tokio::runtime::Runtime::new()?.block_on(async {
        let response = config.http()?.post(format!("{}/api/admin/enrollments", config.server.trim_end_matches('/')))
            .bearer_auth(admin_token).header("X-Gameroom-Admin", "1")
            .json(&serde_json::json!({"name": config.device_name})).send().await?
            .error_for_status()?.json::<serde_json::Value>().await?;
        Ok::<String, anyhow::Error>(response["enrollment_token"].as_str().context("No generated enrollment token")?.to_string())
    })?;
    let deadline = Instant::now() + Duration::from_secs(150);
    let (commands, events) = worker::spawn();
    let session = Session(commands.clone());
    commands.send(Command::Enroll {
        config: config.clone(),
        enrollment_token,
    })?;
    loop {
        let event = next(&events, deadline)?;
        report(&event)?;
        if let Event::Config(enrolled) = event {
            config = enrolled;
            break;
        }
    }
    println!("Rust relay: enrollment accepted; connecting control channel");
    commands.send(Command::Connect(config.clone()))?;
    loop {
        let event = next(&events, deadline)?;
        report(&event)?;
        if let Event::State(ref state) = event {
            if state["type"] == "state" && state["status"] == "connected" {
                break;
            }
        }
    }
    commands.send(Command::Action {
        action: "start".into(),
        settings: config.settings.clone(),
        save_settings: true,
        stream_password: "smoke-viewer-password".into(),
    })?;
    let mut room = String::new();
    let mut watch_url = String::new();
    let mut changed = false;
    let mut change_complete = false;
    let mut stopping = false;
    loop {
        let event = next(&events, deadline)?;
        report(&event)?;
        if let Event::State(state) = event {
            if state["status"] == "live" {
                let current_room = state["room_id"].as_str().context("No live room ID")?;
                let current_url = state["watch_url"]
                    .as_str()
                    .context("No live viewing link")?;
                if room.is_empty() {
                    room = current_room.to_string();
                    watch_url = current_url.to_string();
                    private_write(
                        &output.join("native-room.json"),
                        &json!({"room_id":room,"watch_url":watch_url}),
                    )?;
                    println!("Rust relay: 4K AV1 source is live; private room fixture ready");
                } else {
                    ensure!(
                        room == current_room && watch_url == current_url,
                        "Quality change replaced the active room or watch link"
                    );
                    if changed {
                        change_complete = true;
                        fs::write(output.join("native-quality-applied"), "ready\n")?;
                        println!("Rust relay: quality change is live in the same room");
                    }
                }
            }
            if state["status"] == "stopped" && stopping {
                fs::write(output.join("native-stopped"), "stopped\n")?;
                private_write(
                    &output.join("native-relay-result.json"),
                    &json!({
                        "enrollment":true,"native_rust_worker":true,"paired_identity_reused":true,
                        "initial_source":{"width":3840,"height":2160,"fps":120,"bitrate":60000,"codec":"av1"},
                        "changed_source":{"width":1920,"height":1080,"fps":60,"bitrate":30000,"codec":"av1"},
                        "same_room":true,"same_watch_link":true,"quality_change":change_complete,"stop":true,
                    }),
                )?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(
                        output.join("native-relay-result.json"),
                        fs::Permissions::from_mode(0o644),
                    )?;
                }
                break;
            }
        }
        if !room.is_empty() && !changed && output.join("change-settings").exists() {
            changed = true;
            config.settings.width = 1920;
            config.settings.height = 1080;
            config.settings.fps = 60;
            config.settings.bitrate = 30000;
            commands.send(Command::Action {
                action: "settings".into(),
                settings: config.settings.clone(),
                save_settings: true,
                stream_password: "smoke-viewer-password".into(),
            })?;
            println!("Rust relay: applying 1080p60 AV1 / 30 Mbps");
        }
        if change_complete && !stopping && output.join("stop-request").exists() {
            stopping = true;
            commands.send(Command::Action {
                action: "stop".into(),
                settings: config.settings.clone(),
                save_settings: true,
                stream_password: "smoke-viewer-password".into(),
            })?;
        }
    }
    drop(session);
    println!("Rust relay integration passed (credentials omitted)");
    Ok(())
}
