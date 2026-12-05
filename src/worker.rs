use crate::{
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
};
use tokio_tungstenite::{
    connect_async_tls_with_config,
    tungstenite::{Message, client::IntoClientRequest},
};

#[derive(Clone, Debug)]
pub enum Command {
    Connect(Config),
    Disconnect,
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
    Config(Config),
    Status(String),
    Log(String),
    State(Value),
    Pin(String),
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
        Ok(runtime) => runtime.block_on(run(async_rx, events.clone())),
        Err(error) => {
            let _ = events.send(Event::Log(format!("Cannot start runtime: {error}")));
        }
    });
    (commands, event_rx)
}
fn emit(tx: &stdmpsc::Sender<Event>, event: Event) {
    let _ = tx.send(event);
}
fn hello(config: &Config) -> Value {
    json!({"type":"hello","device_id":config.device_id,"name":config.device_name,
    "settings":config.settings,"saved":config.save_settings,"presets":config.presets,"allow_discord":config.allow_discord,
    "stream_password":config.stream_password})
}
async fn send(socket: &mut Socket, value: Value) -> Result<()> {
    socket.send(Message::Text(value.to_string().into())).await?;
    Ok(())
}
async fn connect(config: &Config, path: &str) -> Result<Socket> {
    ensure!(
        !config.device_token.is_empty(),
        "Enroll this presenter with a token from the server admin page first"
    );
    let mut request = config.ws_url(path)?.into_client_request()?;
    request.headers_mut().insert(
        "Authorization",
        format!("Bearer {}", config.device_token).parse()?,
    );
    let connector = tokio_tungstenite::Connector::NativeTls(config.tls()?);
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
async fn run(mut rx: mpsc::UnboundedReceiver<Command>, events: stdmpsc::Sender<Event>) {
    let mut config = Config::load();
    let mut socket: Option<Socket> = None;
    let mut desired = false;
    let mut stream = None;
    let mut reconnect = tokio::time::interval(Duration::from_secs(3));
    let mut pairing: Option<JoinHandle<()>> = None;
    let (finished_tx, mut finished_rx) = mpsc::unbounded_channel::<Finished>();
    loop {
        tokio::select! {
            command=rx.recv()=>{
                let Some(command)=command else {break};
                match command {
                    Command::Connect(c)=>{stop(&mut stream).await;if let Some(mut old)=socket.take(){let _=old.close(None).await;}
                        config=c;desired=true;emit(&events,Event::Status("Connecting".into()));
                        match connect(&config,"/control").await {
                            Ok(mut ws)=>match send(&mut ws,hello(&config)).await {Ok(())=>{socket=Some(ws);emit(&events,Event::Status("Connected · Ready".into()));},Err(e)=>emit(&events,Event::Log(e.to_string()))},
                            Err(e)=>{emit(&events,Event::Status("Reconnecting".into()));emit(&events,Event::Log(format!("Server: {e:#}")));}
                        }
                    }
                    Command::Disconnect=>{desired=false;stop(&mut stream).await;if let Some(mut ws)=socket.take(){let _=ws.close(None).await;}emit(&events,Event::Status("Disconnected".into()));}
                    Command::Sync(c)=>{config=c;if let Err(e)=config.save(){emit(&events,Event::Log(e.to_string()));}
                        if let Some(ws)=socket.as_mut(){if let Err(e)=send(ws,hello(&config)).await{emit(&events,Event::Log(e.to_string()));}}
                    }
                    Command::Enroll{config:c,enrollment_token}=>{
                        let result:Result<Config>=async {
                            ensure!(url::Url::parse(&c.server)?.scheme()=="https","Use an https:// server URL");
                            let response=c.http()?.post(format!("{}/api/devices",c.server.trim_end_matches('/')))
                                .json(&json!({"enrollment_token":enrollment_token})).send().await?;
                            let status=response.status();let value:Value=response.json().await?;
                            ensure!(status.is_success(),"{}",value.get("error").and_then(Value::as_str).unwrap_or("Enrollment failed"));
                            let mut c=c;c.device_id=value["device_id"].as_str().context("Missing device ID")?.into();
                            c.device_token=value["device_token"].as_str().context("Missing device token")?.into();c.save()?;Ok(c)
                        }.await;
                        match result {Ok(c)=>{config=c.clone();emit(&events,Event::Config(c));emit(&events,Event::Status("Registered · Connect to go online".into()));},Err(e)=>emit(&events,Event::Log(format!("Registration: {e:#}")))}
                    }
                    Command::Pair{config:c,pin}=>{
                        if pairing.as_ref().is_some_and(|task|!task.is_finished()){
                            emit(&events,Event::Log("Pairing is already in progress. Enter the PIN in Sunshine or wait for it to finish.".into()));continue
                        }
                        let events=events.clone();pairing=Some(tokio::spawn(async move {
                            emit(&events,Event::Pin(pin.clone()));emit(&events,Event::Status("Pairing · Enter the PIN in Sunshine".into()));
                            let result=async {let mut sunshine=Sunshine::new(&c.settings.host)?;sunshine.pair(&pin).await}.await;
                            match result {Ok(())=>{emit(&events,Event::Status("Sunshine paired".into()));emit(&events,Event::Log("Sunshine identity verified and saved".into()));},Err(e)=>{emit(&events,Event::Status("Pairing failed".into()));emit(&events,Event::Log(format!("Pairing: {e:#}")));}}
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
                                            let (cancel,receive)=oneshot::channel();let c=config.clone();let events=events.clone();let tx=finished_tx.clone();
                                            let stream_request=request.clone();
                                            let task=tokio::spawn(async move {let result=publish(c,settings,room,receive,events,request.clone(),tx.clone()).await;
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
                    Some(Ok(Message::Ping(data)))=>{if let Some(ws)=socket.as_mut(){let _=ws.send(Message::Pong(data)).await;}},
                    Some(Ok(Message::Close(_)))|Some(Err(_))|None=>{socket=None;stop(&mut stream).await;emit(&events,Event::Status(if desired {"Reconnecting"}else{"Disconnected"}.into()));}
                    _=>{}
                }
            }
            Some(finished)=finished_rx.recv()=>{
                if !stream.as_ref().is_some_and(|current|current.request==finished.request){continue}
                if let Err(ref error)=finished.result {emit(&events,Event::Log(format!("Stream: {error:#}")));emit(&events,Event::Status("Stream error".into()));}
                if let Some(ws)=socket.as_mut(){let _=send(ws,json!({"type":"result","request_id":finished.request,"ok":finished.result.is_ok(),"error":finished.result.err().map(|e|e.to_string())})).await;}
            }
            _=reconnect.tick(),if desired && socket.is_none()=>{
                match connect(&config,"/control").await {Ok(mut ws)=>{if send(&mut ws,hello(&config)).await.is_ok(){socket=Some(ws);emit(&events,Event::Status("Connected · Ready".into()));}},Err(e)=>emit(&events,Event::Log(format!("Reconnect: {e:#}")))}
            }
        }
    }
    stop(&mut stream).await;
    if let Some(task) = pairing {
        task.abort();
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
fn process(path: &std::path::Path) -> tokio::process::Command {
    #[cfg(windows)]
    {
        let mut command = tokio::process::Command::new(path);
        command.creation_flags(0x08000000);
        command
    }
    #[cfg(not(windows))]
    {
        tokio::process::Command::new(path)
    }
}
async fn publish(
    config: Config,
    settings: Settings,
    room: String,
    mut cancel: oneshot::Receiver<()>,
    events: stdmpsc::Sender<Event>,
    request: String,
    finished: mpsc::UnboundedSender<Finished>,
) -> Result<()> {
    let path = native_path()?;
    ensure!(path.exists(), "Native relay is missing: {}", path.display());
    let output = process(&path).arg("--launch-params").output().await?;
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
    let mut ws = connect(&config, &format!("/ingest/{room}")).await?;
    send(
        &mut ws,
        json!({"type":"source","width":settings.width,"height":settings.height,"fps":settings.fps,
        "bitrate":settings.bitrate,"codec":settings.codec}),
    )
    .await?;
    let mut child = process(&path)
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
                ensure!((1..=4*1024*1024-32).contains(&length),"Native media packet too large");
                let mut packet=Vec::with_capacity(32+length);packet.extend_from_slice(&header);packet.resize(32+length,0);
                output.read_exact(&mut packet[32..]).await?;Ok::<_,anyhow::Error>(packet)
            };
            tokio::pin!(record);
            loop {
                tokio::select! {
                    _=&mut cancel=>return Ok(()),
                    packet=&mut record=>{sink.send(Message::Binary(packet?.into())).await?;break},
                    message=input.next()=>match message {
                        Some(Ok(Message::Text(text)))=>{if serde_json::from_str::<Value>(&text).ok().is_some_and(|v|v["type"]=="request_idr"){stdin.write_all(b"keyframe\n").await?;}},
                        Some(Ok(Message::Ping(data)))=>sink.send(Message::Pong(data)).await?,
                        Some(Ok(Message::Close(_)))|None=>anyhow::bail!("Server closed the media connection"),
                        Some(Err(e))=>return Err(e.into()),_=>{}
                    }
                }
            }
        }
    }.await;
    let _ = stdin.write_all(b"stop\n").await;
    drop(stdin);
    if tokio::time::timeout(Duration::from_secs(8), child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
    let _ = sink.close().await;
    log.abort();
    result
}
