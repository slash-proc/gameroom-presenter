//! Cross-project pairing check against an isolated server fixture, never production.
use anyhow::{Context, Result, ensure};
use gameroom::{
    model::{AnnouncementDestination, Config},
    worker::{self, Command, ConnectionState, Event},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

async fn wait(rx: &Receiver<Event>, predicate: impl Fn(&Event) -> bool) -> Result<Event> {
    let deadline = Instant::now()
        + Duration::from_secs(
            if std::env::var_os("GAMEROOM_PAIRING_WAIT_TERMINAL").is_some() {
                180
            } else {
                30
            },
        );
    loop {
        while let Ok(event) = rx.try_recv() {
            if predicate(&event) {
                return Ok(event);
            }
            if let Event::Log(message) = event
                && (message.starts_with("Registration:")
                    || message.starts_with("Server:")
                    || message.starts_with("Stream:"))
            {
                anyhow::bail!("{message}");
            }
        }
        ensure!(
            Instant::now() < deadline,
            "Timed out waiting for fixture response"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
async fn destination_result(rx: &Receiver<Event>, action: &str) -> Result<Value> {
    let Event::State(state) = wait(
        rx,
        |e| matches!(e, Event::State(s) if s["action"] == action),
    )
    .await?
    else {
        unreachable!()
    };
    ensure!(
        state["ok"] != false,
        "Destination operation failed: {}",
        state["error"]
    );
    Ok(state)
}

#[tokio::main]
async fn main() -> Result<()> {
    let fixture = PathBuf::from(
        std::env::var("GAMEROOM_PAIRING_FIXTURE")
            .context("Set GAMEROOM_PAIRING_FIXTURE to the isolated fixture directory")?,
    );
    let server =
        std::env::var("GAMEROOM_PAIRING_SERVER").unwrap_or("https://localhost:28443".into());
    let mut config = Config {
        server,
        certificate: fixture.join("tls/localhost.crt").to_string_lossy().into(),
        ..Default::default()
    };
    if std::env::var("GAMEROOM_PAIRING_WAIT_TERMINAL").as_deref() == Ok("credential_expired") {
        config.pairing_lifetime = gameroom::pairing::PairingLifetime {
            value: 1,
            unit: gameroom::pairing::LifetimeUnit::Minutes,
        };
    }
    let (commands, events) = worker::spawn();
    let config = if std::env::var_os("GAMEROOM_PAIRING_REUSE").is_some() {
        Config::load()?
    } else {
        let token = std::fs::read_to_string(fixture.join("token"))?
            .trim()
            .to_owned();
        commands.send(Command::Enroll {
            config,
            enrollment_token: token,
        })?;
        let Event::Config(config) = wait(&events, |e| matches!(e, Event::Config(_))).await? else {
            unreachable!()
        };
        config
    };
    ensure!(
        config.identity.is_some() && config.device_token.is_empty(),
        "Certificate enrollment required"
    );
    ensure!(
        config
            .identity
            .as_ref()
            .unwrap()
            .issuer_certificate_pem
            .is_some(),
        "Enrollment must include the issuer chain"
    );
    let expires_at = config.identity.as_ref().unwrap().expires_at;
    commands.send(Command::Connect(config))?;
    wait(&events, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await?;
    commands.send(Command::ListAnnouncementChannels)?;
    let listed = destination_result(&events, "list_announcement_channels").await?;
    let guild = listed["guilds"]
        .as_array()
        .and_then(|g| g.first())
        .context("Fixture must expose an eligible guild")?;
    let channel = guild["channels"]
        .as_array()
        .and_then(|c| c.first())
        .context("Fixture must expose an eligible channel")?;
    let destination = AnnouncementDestination {
        guild_id: guild["id"].as_str().context("Guild ID")?.into(),
        channel_id: channel["id"].as_str().context("Channel ID")?.into(),
    };
    ensure!(
        listed["destination"] == serde_json::to_value(&destination)?,
        "Pairing channel should be preselected"
    );
    commands.send(Command::SetAnnouncementChannel(None))?;
    ensure!(
        destination_result(&events, "set_announcement_channel").await?["destination"].is_null(),
        "None was not saved"
    );
    commands.send(Command::SetAnnouncementChannel(Some(destination.clone())))?;
    ensure!(
        destination_result(&events, "set_announcement_channel").await?["destination"]
            == serde_json::to_value(&destination)?,
        "Channel was not saved"
    );
    commands.send(Command::Disconnect)?;
    wait(&events, |e| {
        matches!(e, Event::Connection(ConnectionState::Disconnected))
    })
    .await?;
    let reloaded = Config::load()?;
    ensure!(
        reloaded.identity.is_some() && reloaded.servers.len() == 1,
        "Pairing did not persist"
    );
    commands.send(Command::Connect(reloaded))?;
    wait(&events, |e| {
        matches!(e, Event::Connection(ConnectionState::Connected))
    })
    .await?;
    commands.send(Command::ListAnnouncementChannels)?;
    ensure!(
        destination_result(&events, "list_announcement_channels").await?["destination"]
            == serde_json::to_value(destination)?,
        "Destination did not survive reconnect"
    );
    let publish = std::env::var_os("GAMEROOM_PAIRING_PUBLISH").is_some();
    if publish {
        let mut settings = gameroom::model::Settings::default();
        settings.width = 640;
        settings.height = 360;
        settings.fps = 30;
        settings.bitrate = 3000;
        settings.codec = "h264".into();
        commands.send(Command::Action {
            action: "start".into(),
            settings: settings.clone(),
            save_settings: false,
            stream_password: "fixture-only-password".into(),
        })?;
        wait(
            &events,
            |e| matches!(e, Event::State(state) if state["status"] == "live"),
        )
        .await?;
        settings.bitrate = 4000;
        commands.send(Command::Action {
            action: "settings".into(),
            settings: settings.clone(),
            save_settings: false,
            stream_password: "fixture-only-password".into(),
        })?;
        wait(
            &events,
            |e| matches!(e, Event::State(state) if state["status"] == "live"),
        )
        .await?;
        commands.send(Command::Action {
            action: "stop".into(),
            settings,
            save_settings: false,
            stream_password: "fixture-only-password".into(),
        })?;
        wait(
            &events,
            |e| matches!(e, Event::State(state) if state["status"] == "stopped"),
        )
        .await?;
    }
    let terminal = std::env::var("GAMEROOM_PAIRING_WAIT_TERMINAL").ok();
    if let Some(reason) = &terminal {
        std::fs::write(gameroom::model::directory().join("listener-ready"), reason)?;
        let expected = match reason.as_str() {
            "credential_expired" => "Pairing expired",
            _ => "Pairing revoked",
        };
        wait(
            &events,
            |e| matches!(e, Event::Log(message) if message.contains(expected)),
        )
        .await?;
        wait(&events, |e| {
            matches!(e, Event::Connection(ConnectionState::Disconnected))
        })
        .await?;
        tokio::time::sleep(Duration::from_secs(4)).await;
        ensure!(
            !events.try_iter().any(|e| matches!(
                e,
                Event::Connection(
                    ConnectionState::Connecting
                        | ConnectionState::Reconnecting
                        | ConnectionState::Connected
                )
            )),
            "Terminal pairing failure retried automatically"
        );
        commands.send(Command::Connect(Config::load()?))?;
        wait(
            &events,
            |e| matches!(e, Event::Log(message) if message.contains(expected)),
        )
        .await?;
        wait(&events, |e| {
            matches!(e, Event::Connection(ConnectionState::Disconnected))
        })
        .await?;
    } else {
        commands.send(Command::Disconnect)?;
        wait(&events, |e| {
            matches!(e, Event::Connection(ConnectionState::Disconnected))
        })
        .await?;
    }
    let result = json!({"ok":true,"certificate":"ML-DSA-87","expires_at":expires_at,"enrollment":true,"control_auth":true,"announcement_preselection":true,"none_saved":true,"destination_saved":true,"reconnect":true,"pairing_persisted":true,"local_publish_reconfigure_stop":publish,"terminal_failure":terminal});
    std::fs::write(
        gameroom::model::directory().join("pairing-result.json"),
        serde_json::to_vec_pretty(&result)?,
    )?;
    println!("{result}");
    Ok(())
}
