use crate::{
    connection::{AuthFailure, ServerSession, response_json, server_origin},
    model::{Config, Settings},
    sunshine::Sunshine,
};
use anyhow::{Context, Result, ensure};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::HashMap, path::PathBuf, process::Stdio, sync::mpsc as stdmpsc, time::Duration,
};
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
    ListApplications(String),
    ListWindows,
    SelectSource,
    DiscardSource,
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
    ListAnnouncementChannels,
    SetAnnouncementChannel(Option<crate::model::AnnouncementDestination>),
}
#[derive(Clone, Debug)]
pub enum Event {
    Applications {
        host: String,
        result: std::result::Result<Vec<crate::sunshine::Application>, String>,
    },
    Windows(std::result::Result<crate::local_capture::WindowList, String>),
    SourceSelected(std::result::Result<crate::local_capture::Selection, String>),
    SourceConsumed,
    Connection(ConnectionState),
    Config(Config),
    Status(String),
    Log(String),
    State(Value),
    Pin(String),
    Paired(String),
    SunshinePairingChecked {
        host: String,
        result: std::result::Result<bool, String>,
    },
    CaptureCodec(String),
    ActiveSettings(Settings),
    PairingRequired {
        origin: String,
        message: String,
    },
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

struct PreparedCapture {
    selection: Option<crate::local_capture::Selection>,
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    output: BufReader<tokio::process::ChildStdout>,
    log: JoinHandle<()>,
}

fn spawn_capture(
    mut command: tokio::process::Command,
    events: stdmpsc::Sender<Event>,
) -> Result<PreparedCapture> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("Cannot start native capture")?;
    let stdin = child.stdin.take().context("Missing native control pipe")?;
    let output = BufReader::new(child.stdout.take().context("Missing native media pipe")?);
    let stderr = child.stderr.take().context("Missing native log pipe")?;
    let log = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            emit(&events, Event::Log(line));
        }
    });
    Ok(PreparedCapture {
        selection: None,
        child,
        stdin,
        output,
        log,
    })
}

async fn select_source(target: &str, events: stdmpsc::Sender<Event>) -> Result<PreparedCapture> {
    let mut command = crate::local_capture::command()?;
    if target == "picker" {
        command.arg("--prepare-source");
    } else {
        command.args(["--prepare-window", target]);
    }
    command.env("GAMEROOM_PORTAL_FRESH_SELECTION", "1");
    let mut prepared = spawn_capture(command, events)?;
    let mut line = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(150),
        (&mut prepared.output)
            .take(4097)
            .read_until(b'\n', &mut line),
    )
    .await??;
    ensure!(line.len() <= 4096, "Invalid window selection response");
    let response: Value =
        serde_json::from_slice(&line).context("Window selection ended; see Diagnostics")?;
    ensure!(
        response["protocol"] == 1
            && matches!(
                response["selected"].as_str(),
                Some("desktop" | "window" | "source")
            ),
        "Invalid source selection response"
    );
    prepared.selection = Some(serde_json::from_value(response)?);
    Ok(prepared)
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
    let mut message = json!({
        "type": "hello",
        "protocol_version": 2,
        "device_id": session.device_id,
        "stream_password": config.stream_password,
    });
    if let Some(name) = crate::model::normalized_device_name(&config.device_name) {
        message["name"] = Value::String(name);
    }
    message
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
    if error
        .downcast_ref::<AuthFailure>()
        .is_some_and(AuthFailure::terminal)
    {
        return true;
    }
    matches!(
        error.downcast_ref::<WebSocketError>(),
        Some(WebSocketError::Http(response)) if matches!(response.status().as_u16(), 401 | 403)
    )
}

fn connection_failed(events: &stdmpsc::Sender<Event>, message: String) {
    emit(events, Event::Log(format!("Server: {message}")));
    emit(events, Event::Connection(ConnectionState::Disconnected));
}
fn pairing_required(events: &stdmpsc::Sender<Event>, origin: String, error: &anyhow::Error) {
    let message = if error.downcast_ref::<AuthFailure>().is_some() {
        error.to_string()
    } else {
        "The server no longer accepts this pairing. Run /gameroom in Discord and pair again.".into()
    };
    connection_failed(events, message.clone());
    emit(events, Event::PairingRequired { origin, message });
}

async fn connect(session: &ServerSession, path: &str) -> Result<Socket> {
    for attempt in 0..2 {
        let authorization = match session.authorization(path).await {
            Err(error)
                if attempt == 0
                    && error
                        .downcast_ref::<AuthFailure>()
                        .is_some_and(|e| !e.terminal()) =>
            {
                continue;
            }
            result => result?,
        };
        let mut request = session.ws_url(path)?.as_str().into_client_request()?;
        request
            .headers_mut()
            .insert("Authorization", authorization.parse()?);
        let connector = tokio_tungstenite::Connector::NativeTls(session.tls.clone());
        let result = tokio::time::timeout(
            Duration::from_secs(20),
            connect_async_tls_with_config(request, None, true, Some(connector)),
        )
        .await?;
        match result {
            Ok((socket, _)) => return Ok(socket),
            Err(WebSocketError::Http(response))
                if attempt == 0
                    && session.identity.is_some()
                    && response.status().as_u16() == 401 =>
            {
                continue;
            }
            Err(error) => return Err(error.into()),
        }
    }
    anyhow::bail!("Connection authentication failed")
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
    let (selected_tx, mut selected_rx) =
        mpsc::unbounded_channel::<(u64, Result<PreparedCapture>)>();
    let mut selection_generation = 0u64;
    let mut selecting: Option<JoinHandle<()>> = None;
    let mut prepared_source: Option<PreparedCapture> = None;
    let mut pending_actions: HashMap<String, (String, Settings)> = HashMap::new();
    let mut announcement_requests: HashMap<String, &'static str> = HashMap::new();
    loop {
        tokio::select! {
            Some((generation, result)) = selected_rx.recv() => {
                if generation == selection_generation {
                    selecting = None;
                    match result {
                        Ok(prepared) => { let selection = prepared.selection.clone().unwrap(); prepared_source = Some(prepared); emit(&events, Event::SourceSelected(Ok(selection))); }
                        Err(error) => emit(&events, Event::SourceSelected(Err(format!("{error:#}")))),
                    }
                }
            }
            command=rx.recv()=>{
                let Some(command)=command else {break};
                match command {
                    Command::SelectSource | Command::DiscardSource => {
                        selection_generation += 1;
                        if let Some(task) = selecting.take() { task.abort(); }
                        prepared_source = None;
                        if matches!(command, Command::SelectSource) {
                            let generation = selection_generation;
                            let tx = selected_tx.clone(); let events = events.clone();
                            selecting = Some(tokio::spawn(async move {
                                let result = select_source("picker", events).await;
                                let _ = tx.send((generation, result));
                            }));
                        }
                    }
                    Command::ListApplications(host) => {
                        let events = events.clone();
                        tokio::spawn(async move {
                            let result = tokio::time::timeout(Duration::from_secs(15), async {
                                let mut source = Sunshine::new(&host)?;
                                if !source.is_paired().await? {return Err(crate::sunshine::PairingRequired.into());}
                                source.applications().await
                            }).await;
                            let result = match result { Ok(result) => result, Err(error) => Err(error.into()) };
                            if result.as_ref().err().is_some_and(|error| error.is::<crate::sunshine::PairingRequired>()) {
                                emit(&events,Event::SunshinePairingChecked {host:host.clone(),result:Ok(false)});
                            }
                            emit(&events, Event::Applications { host, result: result.map_err(|error: anyhow::Error| format!("{error:#}")) });
                        });
                    }
                    Command::ListWindows => {
                        let events = events.clone();
                        tokio::spawn(async move {
                            emit(&events, Event::Windows(crate::local_capture::windows().await.map_err(|error| format!("{error:#}"))));
                        });
                    }
                    Command::Connect(next_config) => {
                        pending_actions.clear(); announcement_requests.clear();
                        let next_session = match ServerSession::new(&next_config) {
                            Ok(session) => session,
                            Err(error) => {
                                if credentials_rejected(&error) { pairing_required(&events, server_origin(&next_config.server).unwrap_or_else(|_| next_config.server.clone()), &error); continue; }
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
                                pairing_required(&events, next_session.origin.clone(), &error);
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
                        pending_actions.clear(); announcement_requests.clear();
                        session = None;
                        stop(&mut stream).await;
                        close_control(&mut socket).await;
                        emit(&events, Event::Connection(ConnectionState::Disconnected));
                    }
                    Command::Sync(next_config) => {
                        if prepared_source.as_ref().and_then(|capture| capture.selection.as_ref()).is_some_and(|selection| selection.host() != next_config.settings.host) {
                            prepared_source = None;
                            emit(&events, Event::SourceConsumed);
                        }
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
                        let result:Result<(Config,Value)>=async {
                            let origin = server_origin(&c.server)?;
                            let (private_key_pem, csr_pem) = crate::pairing::new_request()?;
                            let pc_name = crate::model::normalized_device_name(&c.device_name)
                                .unwrap_or_else(crate::model::default_device_name);
                            let body = json!({
                                "enrollment_token": enrollment_token,
                                "csr_pem": csr_pem,
                                "validity": c.pairing_lifetime,
                                "name": pc_name,
                            });
                            let response = c.http()?.post(format!("{origin}/api/devices"))
                                .json(&body).send().await?;
                            let value = response_json(response).await?;
                            let mut c=c;c.device_id=value["device_id"].as_str().context("Missing device ID")?.into();
                            if c.enrollment_origin.as_deref() != Some(origin.as_str()) {c.announcement_selection=None;}
                            let identity = crate::pairing::CertificateIdentity { private_key_pem, certificate_pem:value["certificate_pem"].as_str().context("Server does not support certificate pairing")?.into(), issuer_certificate_pem:Some(value["issuer_certificate_pem"].as_str().context("Missing pairing issuer certificate")?.into()), expires_at:value["expires_at"].as_i64().context("Missing certificate expiration")? };
                            identity.key()?;
                            ensure!(!identity.expired(), "Server issued an expired certificate");
                            c.identity = Some(identity); c.device_token.clear();
                            c.server = origin.clone(); c.enrollment_origin = Some(origin);
                            if value["name_locked"] == true
                                && let Some(name) = value["name"].as_str().filter(|name| !name.trim().is_empty()) {
                                c.device_name = name.into();
                            }
                            Ok((c,value))
                        }.await;
                        match result {
                            Ok((enrolled,identity)) => {
                                config = enrolled.clone();
                                if identity["name_locked"].is_boolean() {
                                    emit(&events,Event::State(json!({"type":"presenter_name","name":identity["name"],"name_locked":identity["name_locked"]})));
                                }
                                emit(&events, Event::Config(enrolled));
                                emit(&events, Event::Status("Paired".into()));
                                if let Err(error) = config.save() {
                                    emit(&events, Event::Log(format!("Profile: Enrollment saved in memory only. {error:#}")));
                                }
                            }
                            Err(error) => emit(&events, Event::Log(format!("Registration: {error:#}"))),
                        }
                    }
                    Command::CheckPairing(host)=>{
                        let events=events.clone();tokio::spawn(async move {
                            let result=tokio::time::timeout(Duration::from_secs(15), async {Sunshine::new(&host)?.is_paired().await}).await;
                            let result=match result {Ok(result)=>result,Err(error)=>Err(error.into())};
                            emit(&events,Event::SunshinePairingChecked {host,result:result.map_err(|error: anyhow::Error|format!("{error:#}"))});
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
                        if action == "start" && settings.window_target() == Some("picker") && prepared_source.is_none() {
                            emit(&events, Event::SourceSelected(Err("Choose a window in Capture before starting the stream".into())));continue
                        }
                        if let Err(e)=settings.validate(){emit(&events,Event::Log(e.to_string()));continue}
                        if matches!(action.as_str(), "start" | "settings") && !(1..=256).contains(&stream_password.len()) {
                            emit(&events,Event::Log("Set a stream password of 1 to 256 UTF-8 bytes".into()));continue
                        }
                        config.settings=settings.clone();config.save_settings=save_settings;config.stream_password=stream_password.clone();
                        if let Err(e)=config.save(){emit(&events,Event::Log(e.to_string()));}
                        if let Some(ws)=socket.as_mut(){
                            let request_id = uuid::Uuid::new_v4().to_string();
                            pending_actions.insert(request_id.clone(), (action.clone(), settings));
                            if let Err(e)=send(ws,json!({"type":"action","request_id":request_id,"action":action,"stream_password":stream_password})).await {pending_actions.remove(&request_id);emit(&events,Event::Log(format!("Server: {e}")));}
                        } else {emit(&events,Event::Log("Connect this relay before sending controls".into()));}
                    }
                    Command::ListAnnouncementChannels | Command::SetAnnouncementChannel(_) => {
                        let (action, destination) = match command { Command::SetAnnouncementChannel(destination) => ("set_announcement_channel", serde_json::to_value(destination).unwrap()), _ => ("list_announcement_channels", Value::Null) };
                        if let Some(ws) = socket.as_mut() {
                            let id = uuid::Uuid::new_v4().to_string();
                            announcement_requests.insert(id.clone(), action);
                            let mut request = json!({"type":"action","request_id":id,"action":action});
                            if action == "set_announcement_channel" { request["destination"] = destination; }
                            if let Err(error) = send(ws, request).await { announcement_requests.remove(&id);emit(&events, Event::Log(format!("Server: {error}"))); }
                        }
                    }
                }
            }
            message=async {match socket.as_mut(){Some(ws)=>ws.next().await,None=>std::future::pending().await}}=>{
                match message {
                    Some(Ok(Message::Text(text)))=>{
                        let Ok(mut value)=serde_json::from_str::<Value>(&text) else {continue};
                        if value["type"]=="command" {
                            let request=value["request_id"].as_str().unwrap_or("").to_string();let action=value["action"].as_str().unwrap_or("");
                            let Some((expected, settings)) = pending_actions.get(&request).cloned() else { emit(&events, Event::Log("Server: Ignored unsolicited capture command".into())); continue; };
                            if expected != action { emit(&events, Event::Log("Server: Ignored mismatched capture response".into())); continue; }
                            pending_actions.remove(&request);
                            match action {
                                "start"|"settings"=>{
                                    let result:Result<(Settings,String)>=async {
                                        settings.validate()?;
                                        let room=value["room_id"].as_str().context("Missing stream room")?.to_string();Ok((settings,room))
                                    }.await;
                                    match result {
                                        Ok((settings,room))=>{
                                            let allow_restore = action == "settings" && stream.is_some() && config.settings.window_target() == Some("picker");
                                            stop(&mut stream).await;
                                            emit(&events,Event::ActiveSettings(settings.clone()));emit(&events,Event::Status("Starting stream".into()));
                                            let Some(active) = session.clone() else { continue };
                                            let (cancel,receive)=oneshot::channel();let events=events.clone();let tx=finished_tx.clone();
                                            let stream_request=request.clone();
                                            let prepared = if settings.is_local() && prepared_source.as_ref().and_then(|capture| capture.selection.as_ref()).is_some_and(|selection| selection.host() == settings.host) { prepared_source.take() } else { None };
                                            if prepared.is_some() { emit(&events, Event::SourceConsumed); }
                                            let task=tokio::spawn(async move {let result=publish(active,settings,room,receive,events,request.clone(),tx.clone(),bundled_capture,prepared,allow_restore).await;
                                                let _=tx.send(Finished{request,result});});stream=Some(Stream{request:stream_request,cancel,task});
                                        }
                                        Err(e)=>{if let Some(ws)=socket.as_mut(){let _=send(ws,json!({"type":"result","request_id":request,"ok":false,"error":e.to_string()})).await;}}
                                    }
                                }
                                "stop"=>{stop(&mut stream).await;if let Some(ws)=socket.as_mut(){let _=send(ws,json!({"type":"result","request_id":request,"ok":true})).await;}emit(&events,Event::Status("Ready".into()));}
                                _=>emit(&events,Event::Log(format!("Unknown command: {action}"))),
                            }
                        } else {
                            if value["type"] == "result" && let Some(id) = value["request_id"].as_str().map(str::to_owned) {
                                pending_actions.remove(&id);
                                if let Some(action) = announcement_requests.remove(&id) { value["action"] = action.into(); }
                            }
                            if value["name_locked"] == true
                                && let Some(name) = value["name"].as_str().filter(|name| !name.trim().is_empty())
                                && config.device_name != name {
                                config.device_name = name.into();
                                if let Err(error) = config.save() {emit(&events,Event::Log(format!("Profile: {error:#}")));}
                            }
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
                    Some(Ok(Message::Close(frame))) => {
                        if let Some(frame) = frame && u16::from(frame.code) == 1008 && matches!(frame.reason.as_str(), "credential_expired" | "credential_revoked" | "pairing_required") {
                            let origin = session.as_ref().map(|s| s.origin.clone()).unwrap_or_else(|| config.server.clone());
                            session = None;
                            pairing_required(&events, origin, &AuthFailure(frame.reason.to_string()).into());
                        }
                        socket = None; pending_actions.clear(); announcement_requests.clear(); stop(&mut stream).await;
                    }
                    Some(Err(_)) | None => {
                        socket = None;
                        pending_actions.clear(); announcement_requests.clear();
                        stop(&mut stream).await;
                    }
                    _=>{}
                }
            }
            Some(finished)=finished_rx.recv()=>{
                if !stream.as_ref().is_some_and(|current|current.request==finished.request){continue}
                if let Err(error) = &finished.result && credentials_rejected(error) {
                    let origin = session.as_ref().map(|s| s.origin.clone()).unwrap_or_else(|| config.server.clone());
                    session = None; stop(&mut stream).await; close_control(&mut socket).await;
                    pending_actions.clear(); announcement_requests.clear(); pairing_required(&events, origin, error); continue;
                }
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
                            let origin = active.origin.clone();
                            session = None;
                            pairing_required(&events, origin, &error);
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
    if let Some(task) = selecting {
        task.abort();
    }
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
    #[tokio::test]
    async fn revoked_server_identity_requests_pairing_but_network_failures_do_not() {
        let response = tokio_tungstenite::tungstenite::http::Response::builder()
            .status(401)
            .body(r#"{"error":"credential_revoked","message":"Pair this presenter again"}"#)
            .unwrap();
        let error = response_json(response.into()).await.unwrap_err();
        assert!(credentials_rejected(&error));
        let (events, receiver) = stdmpsc::channel();
        pairing_required(&events, "https://watch.test".into(), &error);
        assert!(receiver.try_iter().any(|event| matches!(event, Event::PairingRequired { origin, message } if origin == "https://watch.test" && message.contains("Pairing revoked"))));
        assert!(!credentials_rejected(
            &std::io::Error::from(std::io::ErrorKind::ConnectionRefused).into()
        ));
    }
    #[test]
    fn control_hello_keeps_capture_settings_and_presets_local() {
        let config = Config {
            server: "https://example.test".into(),
            enrollment_origin: Some("https://example.test".into()),
            device_token: "legacy-admin-test".into(),
            identity: Some(crate::pairing::test_identity()),
            ..Config::default()
        };
        let value = hello(&config, &ServerSession::new(&config).unwrap());
        assert_eq!(value["protocol_version"], 2);
        for field in [
            "settings",
            "presets",
            "saved",
            "allow_discord",
            "host",
            "app_id",
        ] {
            assert!(
                value.get(field).is_none(),
                "Control hello disclosed {field}"
            );
        }
    }
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "captures a disposable desktop; run through scripts/test-local-capture.sh"]
    async fn local_media_publishes_to_tls_ingest_and_handles_viewer_keyframes() {
        use openssl::{
            asn1::Asn1Time,
            hash::MessageDigest,
            pkey::PKey,
            rsa::Rsa,
            x509::{
                X509, X509NameBuilder,
                extension::{BasicConstraints, SubjectAlternativeName},
            },
        };
        let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
        let mut name = X509NameBuilder::new().unwrap();
        name.append_entry_by_text("CN", "localhost").unwrap();
        let name = name.build();
        let mut cert = X509::builder().unwrap();
        cert.set_version(2).unwrap();
        let serial = openssl::bn::BigNum::from_u32(1)
            .unwrap()
            .to_asn1_integer()
            .unwrap();
        cert.set_serial_number(&serial).unwrap();
        cert.set_subject_name(&name).unwrap();
        cert.set_issuer_name(&name).unwrap();
        cert.set_pubkey(&key).unwrap();
        cert.set_not_before(Asn1Time::days_from_now(0).unwrap().as_ref())
            .unwrap();
        cert.set_not_after(Asn1Time::days_from_now(1).unwrap().as_ref())
            .unwrap();
        cert.append_extension(BasicConstraints::new().critical().ca().build().unwrap())
            .unwrap();
        let san = SubjectAlternativeName::new()
            .dns("localhost")
            .ip("127.0.0.1")
            .build(&cert.x509v3_context(None, None))
            .unwrap();
        cert.append_extension(san).unwrap();
        cert.sign(&key, MessageDigest::sha256()).unwrap();
        let cert = cert.build();
        let mut bundle = openssl::pkcs12::Pkcs12::builder();
        bundle.name("test").pkey(&key).cert(&cert);
        let identity =
            native_tls::Identity::from_pkcs12(&bundle.build2("").unwrap().to_der().unwrap(), "")
                .unwrap();
        let acceptor = native_tls::TlsAcceptor::new(identity).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (tested, received) = oneshot::channel();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let socket = acceptor.accept(socket).unwrap();
            let mut socket = tokio_tungstenite::tungstenite::accept(socket).unwrap();
            let source: Value =
                serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(source["codec"], "h264");
            assert_eq!(source["width"], 640);
            let mut frames = 0;
            let mut requested_idr = false;
            loop {
                let message = socket.read().unwrap();
                if let Message::Binary(packet) = message {
                    assert_eq!(&packet[..4], b"GSW1");
                    if packet[5] == 1 {
                        frames += 1;
                        if frames == 1 {
                            assert_eq!(packet[6] & 1, 1);
                        }
                        if frames == 15 {
                            socket
                                .send(Message::Text("{\"type\":\"request_idr\"}".into()))
                                .unwrap();
                        }
                        if frames > 15 && packet[6] & 1 == 1 {
                            requested_idr = true;
                        }
                        if frames >= 30 && requested_idr {
                            break;
                        }
                    }
                }
            }
            tested.send(()).unwrap();
            loop {
                if matches!(socket.read().unwrap(), Message::Close(_)) {
                    break;
                }
            }
            let _ = socket.flush();
        });
        let mut tls = native_tls::TlsConnector::builder();
        tls.add_root_certificate(
            native_tls::Certificate::from_pem(&cert.to_pem().unwrap()).unwrap(),
        );
        let session = ServerSession {
            origin: format!("https://{address}"),
            device_id: "test".into(),
            token: "test".into(),
            identity: None,
            http: reqwest::Client::new(),
            tls: tls.build().unwrap(),
        };
        let mut settings = Settings {
            width: 640,
            height: 360,
            fps: 30,
            bitrate: 3000,
            codec: "h264".into(),
            ..Settings::default()
        };
        let (cancel, receive) = oneshot::channel();
        let (events, logs) = stdmpsc::channel();
        let prepared = if std::env::var_os("GAMEROOM_CAPTURE_WINDOW").is_some() {
            let window = crate::local_capture::windows()
                .await
                .unwrap()
                .windows
                .into_iter()
                .find(|window| window.title == "Gameroom capture test window")
                .unwrap();
            settings.host = format!("{}picker", crate::model::LOCAL_WINDOW_PREFIX);
            let mut prepared = select_source(&window.id, events.clone()).await.unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(200), prepared.output.read_u8())
                    .await
                    .is_err()
            );
            Some(prepared)
        } else {
            None
        };
        let (finished, mut results) = mpsc::unbounded_channel();
        let task = tokio::spawn(publish(
            session,
            settings,
            "fixture".into(),
            receive,
            events,
            "test".into(),
            finished,
            false,
            prepared,
            false,
        ));
        tokio::time::timeout(Duration::from_secs(20), received)
            .await
            .unwrap()
            .unwrap();
        assert!(results.recv().await.unwrap().result.is_ok());
        cancel.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        server.join().unwrap();
        assert!(
            logs.try_iter()
                .any(|event| matches!(event, Event::CaptureCodec(codec) if codec == "h264"))
        );
    }

    #[tokio::test]
    async fn local_handshake_preserves_buffered_media_and_reports_encoder() {
        let mut reader = BufReader::new(
            &b"{\"protocol\":1,\"codec\":\"h264\",\"encoder\":\"libx264\"}\nGSW1"[..],
        );
        assert_eq!(
            local_format(&mut reader).await.unwrap(),
            ("h264".into(), "libx264".into())
        );
        let mut media = [0; 4];
        reader.read_exact(&mut media).await.unwrap();
        assert_eq!(&media, b"GSW1");
    }

    #[tokio::test]
    async fn local_handshake_rejects_bad_formats_and_unbounded_output() {
        for preamble in [
            b"{\"protocol\":2,\"codec\":\"h264\"}\n".to_vec(),
            b"{\"protocol\":1,\"codec\":\"invalid\"}\n".to_vec(),
            vec![b'x'; 4097],
        ] {
            assert!(local_format(&mut preamble.as_slice()).await.is_err());
        }
    }

    #[tokio::test]
    async fn relay_stops_retrying_an_unreachable_server() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("https://{}", listener.local_addr().unwrap());
        let config = Config {
            enrollment_origin: Some(server.clone()),
            device_id: "presenter".into(),
            device_token: "test-device-token".into(),
            identity: Some(crate::pairing::test_identity()),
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
    prepared: Option<PreparedCapture>,
    allow_restore: bool,
) -> Result<()> {
    ensure!(
        settings.window_target() != Some("picker") || prepared.is_some() || allow_restore,
        "Choose a window in Capture before starting the stream"
    );
    let capture = if let Some(mut prepared) = prepared {
        let start = format!(
            "start {} {} {} {} {} {}\n",
            settings.width,
            settings.height,
            settings.fps,
            settings.bitrate,
            settings.codec,
            if settings.transmit_discord_audio {
                "include-discord"
            } else {
                "exclude-discord"
            }
        );
        prepared.stdin.write_all(start.as_bytes()).await?;
        prepared
    } else {
        let mut command;
        if settings.is_local() {
            command = crate::local_capture::command()?;
            command.args([
                settings.width.to_string(),
                settings.height.to_string(),
                settings.fps.to_string(),
                settings.bitrate.to_string(),
                settings.codec.clone(),
            ]);
            if let Some(window) = settings.window_target() {
                command.args(["--window", window]);
            }
            if !settings.transmit_discord_audio {
                command.arg("--exclude-discord-audio");
            }
        } else {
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
                result=sunshine.launch(&settings,&launch_params)=>match result {
                    Ok(launch)=>launch,
                    Err(error)=>{
                        if error.is::<crate::sunshine::PairingRequired>() {
                            emit(&events,Event::SunshinePairingChecked {host:settings.host.clone(),result:Ok(false)});
                        }
                        return Err(error);
                    }
                },
                _=&mut cancel=>return Ok(()),
            };
            command = capture_command(bundled_capture)?;
            command
                .args([
                    settings.host.clone(),
                    launch.version,
                    launch.rtsp,
                    settings.width.to_string(),
                    settings.height.to_string(),
                    settings.fps.to_string(),
                    settings.bitrate.to_string(),
                    launch.codec_mask,
                    settings.codec.clone(),
                ])
                .env("GS_RIKEY", launch.key)
                .env("GS_RIIV", launch.iv)
                .env("GS_CONTROL_STDIN", "1");
        }
        spawn_capture(command, events.clone())?
    };
    let PreparedCapture {
        selection: _,
        mut child,
        mut stdin,
        mut output,
        log,
    } = capture;
    let codec = if settings.is_local() {
        let format = tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(150), local_format(&mut output)) => result.context("Waiting for screen capture permission timed out")??,
            _ = &mut cancel => return Ok(()),
        };
        ensure!(
            format.0 == settings.codec,
            "Requested {} but local capture returned {}",
            settings.codec,
            format.0
        );
        emit(
            &events,
            Event::Log(format!("Local capture: {} ({})", format.0, format.1)),
        );
        format.0
    } else {
        settings.codec.clone()
    };
    emit(&events, Event::CaptureCodec(codec.clone()));
    let ingest_path = format!("/ingest/{room}");
    let mut ws = tokio::select! {
        result = connect(&session, &ingest_path) => result?,
        _ = &mut cancel => return Ok(()),
    };
    send(
        &mut ws,
        json!({"type":"source","width":settings.width,"height":settings.height,"fps":settings.fps,
        "bitrate":settings.bitrate,"codec":codec}),
    )
    .await?;
    // Keep an incomplete record future alive while keyframe and ping messages arrive.
    let (mut sink, mut input) = ws.split();
    let result:Result<()>=async {
        let mut started = false;
        let startup_deadline = Instant::now() + Duration::from_secs(15);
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
                    _=tokio::time::sleep_until(startup_deadline), if !started => anyhow::bail!("Capture did not produce video; see Diagnostics"),
                    packet = &mut record => {
                        let packet = packet?;
                        let video = packet[5] == 1;
                        let packet = Message::Binary(packet.into());
                        tokio::select! {
                            result = tokio::time::timeout(SEND_TIMEOUT, sink.send(packet)) => {
                                result.context("Publishing stalled")??;
                                if !started && video {
                                    let _=finished.send(Finished{request:request.clone(),result:Ok(())});
                                    started = true;
                                }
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

async fn local_format(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
) -> Result<(String, String)> {
    // Bound the text preamble without consuming binary data buffered after it.
    let mut bytes = Vec::new();
    loop {
        let byte = reader
            .read_u8()
            .await
            .context("Local capture stopped before producing video; see Diagnostics")?;
        if byte == b'\n' {
            break;
        }
        ensure!(
            bytes.len() < 4096,
            "Local capture returned an oversized format description"
        );
        bytes.push(byte);
    }
    let format: Value = serde_json::from_slice(&bytes).context("Invalid local capture format")?;
    ensure!(
        format["protocol"] == 1,
        "Unsupported local capture protocol"
    );
    let codec = format["codec"]
        .as_str()
        .context("Local capture omitted its codec")?;
    ensure!(
        ["h264", "hevc", "av1"].contains(&codec),
        "Unsupported local capture codec"
    );
    Ok((
        codec.into(),
        format["encoder"]
            .as_str()
            .unwrap_or("unknown encoder")
            .into(),
    ))
}
