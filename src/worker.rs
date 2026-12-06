use crate::{
    connection::{ServerSession, server_origin},
    model::{Config, Settings},
    sunshine::Sunshine,
};
use anyhow::{Context, Result, ensure};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{path::PathBuf, process::Stdio, sync::mpsc as stdmpsc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::Instant,
};
use tokio_tungstenite::{
    connect_async_tls_with_config,
    tungstenite::{Error as WebSocketError, Message, client::IntoClientRequest},
};

#[derive(Clone, Debug)]
pub enum Command {
    Connect(Config),
    Disconnect,
    CheckPairing(String),
    Enroll {
        config: Config,
        enrollment_token: String,
    },
    Pair {
        config: Config,
        pin: String,
    },
    Action {
        action: String,
        settings: Settings,
        save_settings: bool,
        stream_password: String,
    },
    Sync(Config),
}
#[derive(Clone, Debug)]
pub enum Event {
    Connection(ConnectionState),
    Config(Config),
    Status(String),
    Log(String),
    State(Value),
    Pin(String),
    Paired(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
}
type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
struct Stream {
    request: String,
    cancel: oneshot::Sender<()>,
    task: JoinHandle<()>,
}
struct Finished {
    request: String,
    result: Result<()>,
}

pub fn spawn() -> (stdmpsc::Sender<Command>, stdmpsc::Receiver<Event>) {
    spawn_worker(false)
}

#[cfg(bundled_capture)]
pub fn spawn_with_bundled_capture() -> (stdmpsc::Sender<Command>, stdmpsc::Receiver<Event>) {
    spawn_worker(true)
}

fn spawn_worker(bundled_capture: bool) -> (stdmpsc::Sender<Command>, stdmpsc::Receiver<Event>) {
    let (commands, receive) = stdmpsc::channel();
    let (events, event_rx) = stdmpsc::channel();
    let (async_tx, async_rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        while let Ok(c) = receive.recv() {
            if async_tx.send(c).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime.block_on(run(async_rx, events.clone(), bundled_capture)),
        Err(error) => {
            let _ = events.send(Event::Log(format!("Cannot start runtime: {error}")));
        }
    });
    (commands, event_rx)
}
fn emit(tx: &stdmpsc::Sender<Event>, event: Event) {
    let _ = tx.send(event);
}
fn hello(config: &Config, session: &ServerSession) -> Value {
    json!({"type":"hello","device_id":session.device_id,"name":config.device_name,
    "settings":config.settings,"saved":config.save_settings,"presets":config.presets,"allow_discord":config.allow_discord,
    "stream_password":config.stream_password})
}
async fn send(socket: &mut Socket, value: Value) -> Result<()> {
    tokio::time::timeout(
        SEND_TIMEOUT,
        socket.send(Message::Text(value.to_string().into())),
    )
    .await??;
    Ok(())
}
const SEND_TIMEOUT: Duration = Duration::from_secs(2);
const RECONNECT_DELAY: Duration = Duration::from_secs(3);
const RECONNECT_ATTEMPTS: u8 = 3;
const STABLE_CONNECTION: Duration = Duration::from_secs(30);

fn credentials_rejected(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<WebSocketError>(),
        Some(WebSocketError::Http(response)) if matches!(response.status().as_u16(), 401 | 403)
    )
}

fn connection_failed(events: &stdmpsc::Sender<Event>, message: String) {
    emit(events, Event::Log(format!("Server: {message}")));
    emit(events, Event::Connection(ConnectionState::Disconnected));
}

async fn connect(session: &ServerSession, path: &str) -> Result<Socket> {
    let mut request = session.ws_url(path)?.as_str().into_client_request()?;
    request.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", session.token).parse()?,
    );
    let connector = tokio_tungstenite::Connector::NativeTls(session.tls.clone());
    let (socket, _) = tokio::time::timeout(
        Duration::from_secs(20),
        connect_async_tls_with_config(request, None, true, Some(connector)),
    )
    .await??;
    Ok(socket)
}
async fn stop(stream: &mut Option<Stream>) {
    if let Some(mut current) = stream.take() {
        let _ = current.cancel.send(());
        if tokio::time::timeout(Duration::from_secs(12), &mut current.task)
            .await
            .is_err()
        {
            current.task.abort();
            let _ = current.task.await;
        }
    }
}
async fn run(
    mut rx: mpsc::UnboundedReceiver<Command>,
    events: stdmpsc::Sender<Event>,
    bundled_capture: bool,
) {
    let mut config = Config::default();
    let mut socket: Option<Socket> = None;
    let mut session: Option<ServerSession> = None;
    let mut stream = None;
    let mut reconnect = tokio::time::interval(RECONNECT_DELAY);
    let mut retries_left = 0;
    let mut connected_at = None;
    let mut pairing: Option<JoinHandle<()>> = None;
    let (finished_tx, mut finished_rx) = mpsc::unbounded_channel::<Finished>();
    loop {
        tokio::select! {
            command=rx.recv()=>{
                let Some(command)=command else {break};
                match command {
                    Command::Connect(next_config) => {
                        let next_session = match ServerSession::new(&next_config) {
                            Ok(session) => session,
                            Err(error) => {
                                emit(&events, Event::Log(format!("Server: {error:#}")));
                                if session.is_none() {
                                    emit(&events, Event::Connection(ConnectionState::Disconnected));
                                }
                                continue;
                            }
                        };
                        stop(&mut stream).await;
                        close_control(&mut socket).await;
                        config = next_config;
                        connected_at = None;
                        retries_left = RECONNECT_ATTEMPTS;
                        emit(&events, Event::Connection(ConnectionState::Connecting));
                        match open_control(&config, &next_session).await {
                            Ok(ws) => {
                                socket = Some(ws);
                                connected_at = Some(Instant::now());
                                emit(&events, Event::Connection(ConnectionState::Connected));
                            }
                            Err(error) if credentials_rejected(&error) => {
                                session = None;
                                connection_failed(&events, "Credentials rejected. Enter a new token.".into());
                                continue;
                            }
                            Err(_) => {
                                reconnect.reset();
                                emit(&events, Event::Connection(ConnectionState::Reconnecting));
                            }
                        }
                        session = Some(next_session);
                    }
                    Command::Disconnect => {
                        session = None;
                        stop(&mut stream).await;
                        close_control(&mut socket).await;
                        emit(&events, Event::Connection(ConnectionState::Disconnected));
                    }
                    Command::Sync(next_config) => {
                        if let Some(active) = &session {
                            if server_origin(&next_config.server).ok().as_deref() != Some(active.origin.as_str()) {
                                emit(&events, Event::Log("Server: Disconnect before switching servers".into()));
                                continue;
                            }
                            if let Some(ws) = socket.as_mut() {
                                if let Err(error) = send(ws, hello(&next_config, active)).await {
                                    emit(&events, Event::Log(format!("Server: {error:#}")));
                                    close_control(&mut socket).await;
                                    stop(&mut stream).await;
                                }
                            }
                        }
                        config = next_config;
                        if let Err(error) = config.save() {
                            emit(&events, Event::Log(format!("Profile: {error:#}")));
                        }
                    }
                    Command::Enroll{config:c,enrollment_token}=>{
                        if session.is_some() {
                            emit(&events, Event::Log("Registration: Disconnect before enrolling".into()));
                            continue;
                        }
                        let result:Result<Config>=async {
                            let origin = server_origin(&c.server)?;
                            let response=c.http()?.post(format!("{origin}/api/devices"))
                                .json(&json!({"enrollment_token":enrollment_token})).send().await?;
                            let status=response.status();let value:Value=response.json().await?;
                            ensure!(status.is_success(),"{}",value.get("error").and_then(Value::as_str).unwrap_or("Enrollment failed"));
                            let mut c=c;c.device_id=value["device_id"].as_str().context("Missing device ID")?.into();
                            c.device_token=value["device_token"].as_str().context("Missing device token")?.into();
                            c.enrollment_origin = Some(origin);
                            Ok(c)
                        }.await;
                        match result {
                            Ok(enrolled) => {
                                config = enrolled.clone();
                                emit(&events, Event::Config(enrolled));
                                emit(&events, Event::Status("Enrolled".into()));
                                if let Err(error) = config.save() {
                                    emit(&events, Event::Log(format!("Profile: Enrollment saved in memory only. {error:#}")));
                                }
                            }
                            Err(error) => emit(&events, Event::Log(format!("Registration: {error:#}"))),
                        }
                    }
                    Command::CheckPairing(host)=>{
                        let events=events.clone();tokio::spawn(async move {
                            let result=async {Sunshine::new(&host)?.is_paired().await}.await;
                            match result {
                                Ok(true)=>emit(&events,Event::Paired(host)),
                                Ok(false)=>{},
                                Err(error)=>emit(&events,Event::Log(format!("Sunshine pairing check: {error:#}"))),
                            }
                        });
                    }
                    Command::Pair{config:c,pin}=>{
                        if pairing.as_ref().is_some_and(|task|!task.is_finished()){
                            emit(&events,Event::Log("Pairing is already in progress. Enter the PIN in Sunshine or wait for it to finish.".into()));continue
                        }
                        let events=events.clone();pairing=Some(tokio::spawn(async move {
                            emit(&events,Event::Pin(pin.clone()));emit(&events,Event::Status("Pairing · Enter the PIN in Sunshine".into()));
                            let result=async {let mut sunshine=Sunshine::new(&c.settings.host)?;sunshine.pair(&pin).await}.await;
                            match result {Ok(())=>{emit(&events,Event::Status("Sunshine paired".into()));emit(&events,Event::Paired(c.settings.host));emit(&events,Event::Log("Sunshine identity verified and saved".into()));},Err(e)=>{emit(&events,Event::Status("Pairing failed".into()));emit(&events,Event::Log(format!("Pairing: {e:#}")));}}
                        }));
                    }
                    Command::Action{action,settings,save_settings,stream_password}=>{
                        if let Err(e)=settings.validate(){emit(&events,Event::Log(e.to_string()));continue}
                        if matches!(action.as_str(), "start" | "settings") && !(1..=256).contains(&stream_password.len()) {
                            emit(&events,Event::Log("Set a stream password of 1 to 256 UTF-8 bytes".into()));continue
                        }
                        config.settings=settings.clone();config.save_settings=save_settings;config.stream_password=stream_password.clone();
                        if let Err(e)=config.save(){emit(&events,Event::Log(e.to_string()));}
                        if let Some(ws)=socket.as_mut(){
                            if let Err(e)=send(ws,json!({"type":"action","request_id":uuid::Uuid::new_v4().to_string(),"action":action,"settings":settings,"save_settings":save_settings,"stream_password":stream_password})).await {emit(&events,Event::Log(e.to_string()));}
                        } else {emit(&events,Event::Log("Connect this relay before sending controls".into()));}
                    }
                }
            }
            message=async {match socket.as_mut(){Some(ws)=>ws.next().await,None=>std::future::pending().await}}=>{
                match message {
                    Some(Ok(Message::Text(text)))=>{
                        let Ok(value)=serde_json::from_str::<Value>(&text) else {continue};
                        if value["type"]=="command" {
                            let request=value["request_id"].as_str().unwrap_or("").to_string();let action=value["action"].as_str().unwrap_or("");
                            match action {
                                "start"|"settings"=>{
                                    let result:Result<(Settings,String)>=async {
                                        let settings:Settings=serde_json::from_value(value["settings"].clone())?;settings.validate()?;
                                        let room=value["room_id"].as_str().context("Missing stream room")?.to_string();Ok((settings,room))
                                    }.await;
                                    match result {
                                        Ok((settings,room))=>{
                                            stop(&mut stream).await;config.settings=settings.clone();
                                            if let Some(save)=value["save_settings"].as_bool(){config.save_settings=save;}
                                            let _=config.save();emit(&events,Event::Config(config.clone()));emit(&events,Event::Status("Starting stream".into()));
                                            let Some(active) = session.clone() else { continue };
                                            let (cancel,receive)=oneshot::channel();let events=events.clone();let tx=finished_tx.clone();
                                            let stream_request=request.clone();
                                            let task=tokio::spawn(async move {let result=publish(active,settings,room,receive,events,request.clone(),tx.clone(),bundled_capture).await;
                                                let _=tx.send(Finished{request,result});});stream=Some(Stream{request:stream_request,cancel,task});
                                        }
                                        Err(e)=>{if let Some(ws)=socket.as_mut(){let _=send(ws,json!({"type":"result","request_id":request,"ok":false,"error":e.to_string()})).await;}}
                                    }
                                }
                                "stop"=>{stop(&mut stream).await;if let Some(ws)=socket.as_mut(){let _=send(ws,json!({"type":"result","request_id":request,"ok":true})).await;}emit(&events,Event::Status("Ready".into()));}
                                _=>emit(&events,Event::Log(format!("Unknown command: {action}"))),
                            }
                        } else {
                            if let Some(status)=value["status"].as_str(){emit(&events,Event::Status(match status {"live"=>"Live".into(),"starting"=>"Starting stream".into(),"stopped"=>"Ready".into(),other=>other.into()}));}
                            if value["ok"]==false || value["type"]=="error" {emit(&events,Event::Log(value["error"].as_str().unwrap_or("Server rejected the request").into()));}
                            emit(&events,Event::State(value));
                        }
                    }
                    Some(Ok(Message::Ping(_))) => {
                        // tungstenite queues the automatic Pong when reading Ping.
                        if let Some(ws) = socket.as_mut() {
                            if !matches!(tokio::time::timeout(SEND_TIMEOUT, ws.flush()).await, Ok(Ok(()))) {
                                socket = None;
                                stop(&mut stream).await;
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => {
                        socket = None;
                        stop(&mut stream).await;
                    }
                    _=>{}
                }
            }
            Some(finished)=finished_rx.recv()=>{
                if !stream.as_ref().is_some_and(|current|current.request==finished.request){continue}
                if let Err(ref error)=finished.result {emit(&events,Event::Log(format!("Stream: {error:#}")));emit(&events,Event::Status("Stream error".into()));}
                if let Some(ws)=socket.as_mut(){let _=send(ws,json!({"type":"result","request_id":finished.request,"ok":finished.result.is_ok(),"error":finished.result.err().map(|e|e.to_string())})).await;}
            }
            _=reconnect.tick(),if session.is_some() && socket.is_none()=>{
                if let Some(active) = &session {
                    retries_left -= 1;
                    match open_control(&config, active).await {
                        Ok(ws) => {
                            socket = Some(ws);
                            connected_at = Some(Instant::now());
                            emit(&events, Event::Connection(ConnectionState::Connected));
                        }
                        Err(error) if credentials_rejected(&error) => {
                            session = None;
                            connection_failed(&events, "Credentials rejected. Enter a new token.".into());
                        }
                        Err(error) if retries_left == 0 => {
                            session = None;
                            connection_failed(&events, format!("Connection failed. {error:#}"));
                        }
                        Err(_) => reconnect.reset(),
                    }
                }
            }
        }
        if socket.is_none()
            && let Some(since) = connected_at.take()
            && session.is_some()
        {
            // A short-lived connection still counts against the retry limit.
            if since.elapsed() >= STABLE_CONNECTION {
                retries_left = RECONNECT_ATTEMPTS;
            }
            if retries_left == 0 {
                session = None;
                connection_failed(&events, "Connection lost. Select Connect to retry.".into());
            } else {
                reconnect.reset();
                emit(&events, Event::Connection(ConnectionState::Reconnecting));
            }
        }
    }
    stop(&mut stream).await;
    if let Some(task) = pairing {
        task.abort();
    }
}

async fn open_control(config: &Config, session: &ServerSession) -> Result<Socket> {
    let mut socket = connect(session, "/control").await?;
    send(&mut socket, hello(config, session)).await?;
    Ok(socket)
}

async fn close_control(socket: &mut Option<Socket>) {
    if let Some(mut current) = socket.take() {
        let _ = tokio::time::timeout(SEND_TIMEOUT, current.close(None)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn relay_stops_retrying_an_unreachable_server() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("https://{}", listener.local_addr().unwrap());
        let config = Config {
            enrollment_origin: Some(server.clone()),
            device_id: "presenter".into(),
            device_token: "test-device-token".into(),
            server,
            ..Config::default()
        };
        let (commands, rx) = mpsc::unbounded_channel();
        let (events, received) = stdmpsc::channel();
        let worker = tokio::spawn(run(rx, events, false));
        commands.send(Command::Connect(config)).unwrap();
        // Close each TCP connection to force a fast TLS failure.
        for _ in 0..=RECONNECT_ATTEMPTS {
            let (socket, _) = tokio::time::timeout(RECONNECT_DELAY * 2, listener.accept())
                .await
                .unwrap()
                .unwrap();
            drop(socket);
        }
        assert!(
            tokio::time::timeout(RECONNECT_DELAY * 2, listener.accept())
                .await
                .is_err()
        );
        drop(commands);
        worker.await.unwrap();
        let events: Vec<_> = received.try_iter().collect();
        let connections: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Connection(state) => Some(*state),
                _ => None,
            })
            .collect();
        assert_eq!(
            connections,
            [
                ConnectionState::Connecting,
                ConnectionState::Reconnecting,
                ConnectionState::Disconnected,
            ]
        );
        let errors = events.iter().filter(|event| matches!(event, Event::Log(_)));
        assert_eq!(errors.count(), 1);
    }
}

pub fn native_path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("GAMESTREAM_CLIENT") {
        return Ok(path.into());
    }
    let directory = std::env::current_exe()?
        .parent()
        .context("Application has no directory")?
        .to_path_buf();
    Ok(directory.join(if cfg!(windows) {
        "gamestream-client.exe"
    } else {
        "gamestream-client"
    }))
}
fn capture_command(bundled_capture: bool) -> Result<tokio::process::Command> {
    let self_capture = bundled_capture && std::env::var_os("GAMESTREAM_CLIENT").is_none();
    let path = if self_capture {
        std::env::current_exe()?
    } else {
        native_path()?
    };
    ensure!(path.exists(), "Native relay is missing: {}", path.display());
    let mut command = tokio::process::Command::new(path);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    if self_capture {
        command.arg("--capture");
    }
    Ok(command)
}
async fn publish(
    session: ServerSession,
    settings: Settings,
    room: String,
    mut cancel: oneshot::Receiver<()>,
    events: stdmpsc::Sender<Event>,
    request: String,
    finished: mpsc::UnboundedSender<Finished>,
    bundled_capture: bool,
) -> Result<()> {
    let mut params = capture_command(bundled_capture)?;
    let output = tokio::select! {
        result = tokio::time::timeout(SEND_TIMEOUT, params.kill_on_drop(true).arg("--launch-params").output()) => result??,
        _ = &mut cancel => return Ok(()),
    };
    ensure!(
        output.status.success(),
        "Cannot read native launch parameters"
    );
    let mut sunshine = Sunshine::new(&settings.host)?;
    let launch_params = String::from_utf8_lossy(&output.stdout);
    let launch = tokio::select! {
        result=sunshine.launch(&settings,&launch_params)=>result?,
        _=&mut cancel=>return Ok(()),
    };
    let ingest_path = format!("/ingest/{room}");
    let mut ws = tokio::select! {
        result = connect(&session, &ingest_path) => result?,
        _ = &mut cancel => return Ok(()),
    };
    send(
        &mut ws,
        json!({"type":"source","width":settings.width,"height":settings.height,"fps":settings.fps,
        "bitrate":settings.bitrate,"codec":settings.codec}),
    )
    .await?;
    let mut child = capture_command(bundled_capture)?
        .args([
            settings.host.clone(),
            launch.version,
            launch.rtsp,
            settings.width.to_string(),
            settings.height.to_string(),
            settings.fps.to_string(),
            settings.bitrate.to_string(),
            launch.codec_mask,
            settings.codec,
        ])
        .env("GS_RIKEY", launch.key)
        .env("GS_RIIV", launch.iv)
        .env("GS_CONTROL_STDIN", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("Cannot start native relay")?;
    let mut stdin = child.stdin.take().context("Missing native control pipe")?;
    let mut output = child.stdout.take().context("Missing native media pipe")?;
    let stderr = child.stderr.take().context("Missing native log pipe")?;
    let log = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            emit(&events, Event::Log(line));
        }
    });
    // Keep an incomplete record future alive while keyframe and ping messages arrive.
    let (mut sink, mut input) = ws.split();
    let result:Result<()>=async {
        let _=finished.send(Finished{request,result:Ok(())});
        let mut header=[0u8;32];
        loop {
            let record=async {
                output.read_exact(&mut header).await?;
                ensure!(&header[..4]==b"GSW1","Native relay returned an invalid media header");
                let length=u32::from_le_bytes(header[12..16].try_into()?) as usize;
                ensure!((1..=4*1024*1024).contains(&length),"Native media packet too large");
                let mut packet=Vec::with_capacity(32+length);packet.extend_from_slice(&header);packet.resize(32+length,0);
                output.read_exact(&mut packet[32..]).await?;Ok::<_,anyhow::Error>(packet)
            };
            tokio::pin!(record);
            loop {
                tokio::select! {
                    _=&mut cancel=>return Ok(()),
                    packet = &mut record => {
                        let packet = Message::Binary(packet?.into());
                        tokio::select! {
                            result = tokio::time::timeout(SEND_TIMEOUT, sink.send(packet)) => {
                                result.context("Publishing stalled")??;
                            }
                            _ = &mut cancel => return Ok(()),
                        }
                        break;
                    },
                    message=input.next()=>match message {
                        Some(Ok(Message::Text(text))) => {
                            if serde_json::from_str::<Value>(&text).ok().is_some_and(|v| v["type"] == "request_idr") {
                                tokio::time::timeout(SEND_TIMEOUT, stdin.write_all(b"keyframe\n")).await??;
                            }
                        }
                        Some(Ok(Message::Ping(_))) => tokio::time::timeout(SEND_TIMEOUT, sink.flush()).await??,
                        Some(Ok(Message::Close(_)))|None=>anyhow::bail!("Server closed the media connection"),
                        Some(Err(e))=>return Err(e.into()),_=>{}
                    }
                }
            }
        }
    }.await;
    let _ = tokio::time::timeout(SEND_TIMEOUT, stdin.write_all(b"stop\n")).await;
    drop(stdin);
    drop(output);
    if tokio::time::timeout(Duration::from_secs(8), child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
    let _ = tokio::time::timeout(SEND_TIMEOUT, sink.close()).await;
    log.abort();
    result
}
