#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use eframe::egui::{self, Color32, RichText, Vec2};
use gameroom::{
    model::{
        AnnouncementSelection, Config, LOCAL_CAPTURE_HOST, LOCAL_WINDOW_PREFIX,
        MAX_CAPTURE_DIMENSION, MAX_CAPTURE_FPS, Preset, Settings, generate_stream_password,
    },
    worker::{self, Command, ConnectionState, Event},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::mpsc::{Receiver, Sender},
    time::Duration,
};

#[cfg(target_os = "linux")]
mod desktop;
mod theme;

const APP_ID: &str = "gameroom";
const ICON_PNG: &[u8] = include_bytes!("../images/icon.png");
const MIN_HEIGHT: f32 = 190.0;
const WINDOW_MARGIN: i8 = 22;
const VERSION: &str = match option_env!("GAMEROOM_VERSION") {
    Some(version) if !version.is_empty() => version,
    _ => env!("CARGO_PKG_VERSION"),
};

fn main() -> eframe::Result {
    #[cfg(bundled_capture)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--capture")
    {
        gameroom::capture::run();
    }
    #[cfg(embedded_local_capture)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--local-capture")
    {
        gameroom::local_capture::run_embedded();
    }
    if std::env::args().any(|arg| arg == "--version") {
        println!("Gameroom {VERSION}");
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--smoke-test") {
        #[cfg(bundled_capture)]
        gameroom::capture::smoke_test().expect("Run bundled capture from the presenter executable");
        #[cfg(any(bundled_local_capture, embedded_local_capture))]
        gameroom::local_capture::smoke_test().expect("Run bundled local capture helper");
        let config = Config::load().expect("Read smoke-test profile");
        config
            .settings
            .validate()
            .expect("Default settings must be valid");
        std::fs::create_dir_all(gameroom::model::directory())
            .expect("Create application directory");
        std::fs::write(
            gameroom::model::directory().join("smoke-test.json"),
            serde_json::to_vec(&serde_json::json!({
                "ok": true, "application": "Gameroom", "ui": "egui",
                "version": VERSION,
            }))
            .expect("Serialize smoke-test result"),
        )
        .expect("Write smoke-test result");
        println!("Gameroom smoke test passed");
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if std::env::args().any(|arg| arg == "--install-desktop-entry") {
        if let Err(error) = desktop::install(true) {
            eprintln!("Cannot install Gameroom desktop entry: {error:#}");
            std::process::exit(1);
        }
        println!("Installed Gameroom desktop entry and icon.");
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    let desktop_error = desktop::install(false).err();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Gameroom")
            .with_app_id(APP_ID)
            .with_icon(
                eframe::icon_data::from_png_bytes(ICON_PNG).expect("Decode bundled Gameroom icon"),
            )
            .with_inner_size([900.0, 640.0])
            .with_min_inner_size([600.0, MIN_HEIGHT]),
        ..Default::default()
    };
    eframe::run_native(
        "Gameroom",
        options,
        Box::new(|cc| {
            let mut app = Gameroom::new();
            #[cfg(target_os = "linux")]
            if let Some(error) = desktop_error {
                app.logs.push_back(format!("Desktop icon: {error:#}"));
            }
            style(&cc.egui_ctx);
            app.appearance.update(&cc.egui_ctx, app.config.theme);
            Ok(Box::new(app))
        }),
    )
}

fn style(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(10.0, 9.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.interact_size.y = 32.0;
        s.spacing.slider_width = 180.0;
        s.text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
        s.text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
        s.text_styles
            .insert(egui::TextStyle::Heading, egui::FontId::proportional(22.0));
        s.text_styles
            .insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Stream,
    Capture,
    Settings,
    Diagnostics,
}

struct DisplayMode {
    width: u32,
    height: u32,
    refresh_millihertz: Option<u32>,
}

impl DisplayMode {
    fn apply(self, settings: &mut Settings) {
        if (1..=MAX_CAPTURE_DIMENSION).contains(&self.width)
            && (1..=MAX_CAPTURE_DIMENSION).contains(&self.height)
        {
            settings.width = self.width;
            settings.height = self.height;
        }
        if let Some(fps) = self
            .refresh_millihertz
            .map(|rate| rate.saturating_add(500) / 1000)
            .filter(|&fps| fps > 0)
        {
            settings.fps = fps.min(MAX_CAPTURE_FPS);
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum ApplicationSource {
    Local,
    Remote(String),
}

struct ApplicationPicker {
    source: ApplicationSource,
    anchor: egui::Rect,
    layer: egui::LayerId,
}

struct Gameroom {
    config: Config,
    appearance: theme::Appearance,
    commands: Sender<Command>,
    events: Receiver<Event>,
    tab: Tab,
    seed_display_settings: bool,
    connected: bool,
    connection_state: ConnectionState,
    live: bool,
    busy: bool,
    active_settings: Option<Settings>,
    capture_codec: Option<String>,
    room_id: Option<String>,
    viewers: Option<Vec<String>>,
    show_attendees: bool,
    managed_name: Option<String>,
    applications: Option<(String, Vec<gameroom::sunshine::Application>)>,
    applications_loading: Option<String>,
    windows: Option<gameroom::local_capture::WindowList>,
    windows_loading: bool,
    application_picker: Option<ApplicationPicker>,
    selection_ready: bool,
    selecting_source: bool,
    selection_title: String,
    watch_url: String,
    link_code: String,
    pin: String,
    paired_host: Option<String>,
    show_stream_password: bool,
    password_draft: Option<String>,
    stream_feedback: Option<(&'static str, f64)>,
    enrollment_token: String,
    enrolling: bool,
    sync_after_enrollment: bool,
    preset_name: String,
    app_id: String,
    logs: VecDeque<String>,
    notice: String,
    smoke_frames: Option<u32>,
    adding_server: bool,
    editing_server: Option<String>,
    pairing_server_url: String,
    pairing_certificate: String,
    announcement_guilds: Vec<gameroom::model::AnnouncementGuild>,
    announcement_destination: Option<gameroom::model::AnnouncementDestination>,
    announcement_guild: String,
    announcement_loading: bool,
    announcement_channels: HashMap<(String, String), Option<String>>,
    announcement_pending: Option<AnnouncementSelection>,
    discord_enabled: bool,
    adding_sunshine_host: bool,
    sunshine_address: String,
    sunshine_pairing_pending: Option<String>,
    sunshine_pairing_required: Option<String>,
    sunshine_check_error: Option<String>,
    adding_preset: bool,
}

impl Gameroom {
    fn new() -> Self {
        let (config, load_error) = match Config::load_saved() {
            Ok(config) => (config, None),
            Err(error) => (None, Some(format!("Profile: {error:#}"))),
        };
        let seed_display_settings = config.is_none();
        let config = config.unwrap_or_default();
        #[cfg(bundled_capture)]
        let (commands, events) = worker::spawn_with_bundled_capture();
        #[cfg(not(bundled_capture))]
        let (commands, events) = worker::spawn();
        if !config.settings.is_local() {
            let _ = commands.send(Command::CheckPairing(config.settings.host.clone()));
        } else {
            let _ = commands.send(Command::ListWindows);
        }
        let mut app = Self::with_channels(config, commands, events);
        app.seed_display_settings = seed_display_settings;
        if app.config.enrolled_for_selected_server() {
            app.connect();
        }
        if let Some(error) = load_error {
            app.notice = error;
        }
        app
    }

    fn with_channels(
        mut config: Config,
        commands: Sender<Command>,
        events: Receiver<Event>,
    ) -> Self {
        config.remember_server();
        config.discover_sunshine_hosts();
        let remote_host = if config.settings.is_local() {
            &config.sunshine_host
        } else {
            &config.settings.host
        };
        let adding_sunshine_host = !config.sunshine_hosts.contains(remote_host);
        let adding_server = !config.enrolled_for_selected_server() && config.servers.is_empty();
        let pairing_server_url = String::new();
        let pairing_certificate = config.certificate.clone();
        let app_id = config
            .settings
            .app_id
            .map(|n| n.to_string())
            .unwrap_or_default();
        let (pin, pin_error) = match gameroom::sunshine::generate_pairing_pin() {
            Ok(pin) => (pin, String::new()),
            Err(error) => (
                String::new(),
                format!("Pairing: Could not generate a PIN: {error}"),
            ),
        };
        Self {
            config,
            appearance: theme::Appearance::default(),
            adding_server,
            editing_server: None,
            pairing_server_url,
            pairing_certificate,
            announcement_guilds: vec![],
            announcement_destination: None,
            announcement_guild: String::new(),
            announcement_loading: false,
            announcement_channels: HashMap::new(),
            announcement_pending: None,
            discord_enabled: false,
            adding_sunshine_host,
            sunshine_address: String::new(),
            sunshine_pairing_pending: None,
            sunshine_pairing_required: None,
            sunshine_check_error: None,
            adding_preset: false,
            commands,
            events,
            tab: Tab::Stream,
            seed_display_settings: false,
            connected: false,
            connection_state: ConnectionState::Disconnected,
            live: false,
            busy: false,
            active_settings: None,
            capture_codec: None,
            room_id: None,
            viewers: None,
            show_attendees: true,
            managed_name: None,
            applications: None,
            applications_loading: None,
            windows: None,
            windows_loading: true,
            application_picker: None,
            selection_ready: false,
            selecting_source: false,
            selection_title: String::new(),
            watch_url: String::new(),
            link_code: String::new(),
            pin,
            paired_host: None,
            show_stream_password: false,
            password_draft: None,
            stream_feedback: None,
            enrollment_token: String::new(),
            enrolling: false,
            sync_after_enrollment: false,
            preset_name: String::new(),
            app_id,
            logs: VecDeque::new(),
            notice: pin_error,
            smoke_frames: std::env::args()
                .any(|arg| arg == "--ui-smoke-test")
                .then_some(0),
        }
    }

    fn send(&mut self, command: Command) -> bool {
        if self.commands.send(command).is_err() {
            self.notice = "The background worker has stopped. Restart Gameroom.".into();
            return false;
        }
        true
    }

    fn connect(&mut self) {
        if self.send(Command::Connect(self.config.clone())) {
            self.connection_state = ConnectionState::Connecting;
        }
    }

    fn generate_password(&mut self) -> bool {
        match generate_stream_password() {
            Ok(password) => {
                self.password_draft = Some(password.clone());
                self.config.stream_password = password;
                self.sync();
                true
            }
            Err(error) => {
                self.notice = format!("Could not generate a secure password: {error}");
                false
            }
        }
    }

    fn action(&mut self, action: &str) {
        if action == "start" || action == "settings" {
            if self.selecting_source {
                self.notice = "Finish choosing a source before starting.".into();
                return;
            }
            if self.config.settings.window_target() == Some("picker")
                && !self.selection_ready
                && !self.live
            {
                self.notice = "Choose a window in Capture before starting the stream.".into();
                self.tab = Tab::Capture;
                return;
            }
            if !(1..=256).contains(&self.config.stream_password.len()) {
                self.notice = "Set a stream password of 1 to 256 UTF-8 bytes".into();
                return;
            }
            if !self.app_id.trim().is_empty()
                && self.app_id.parse::<u32>().ok().filter(|n| *n > 0).is_none()
            {
                self.notice =
                    "Application ID must be a positive number, or leave it empty for Desktop."
                        .into();
                return;
            }
            if let Err(error) = self.config.settings.validate() {
                self.notice = error.to_string();
                return;
            }
        }
        self.notice.clear();
        let settings = if action == "stop" && self.config.settings.validate().is_err() {
            self.active_settings
                .as_ref()
                .unwrap_or(&self.config.settings)
        } else {
            &self.config.settings
        };
        self.send(Command::Action {
            action: action.into(),
            settings: settings.clone(),
            save_settings: self.config.save_settings,
            stream_password: self.config.stream_password.clone(),
        });
    }

    fn sync(&mut self) {
        if self.enrolling {
            self.sync_after_enrollment = true;
        } else {
            self.send(Command::Sync(self.config.clone()));
        }
    }

    fn finish_enrollment(&mut self) {
        self.enrolling = false;
        if std::mem::take(&mut self.sync_after_enrollment) {
            self.sync();
        }
    }

    fn poll(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::SourceSelected(result) => {
                    let waiting = std::mem::take(&mut self.selecting_source);
                    match result {
                        Ok(_) if !waiting => continue,
                        Ok(selection) => {
                            self.selection_ready = true;
                            self.config.settings.host = selection.host();
                            self.selection_title = selection.title;
                            self.application_picker = None;
                            self.notice.clear();
                            self.sync();
                        }
                        Err(error) => {
                            self.selection_ready = false;
                            self.notice = format!("Window selection: {error}");
                        }
                    }
                }
                Event::SourceConsumed => self.selection_ready = false,
                Event::Applications { host, result } => {
                    if self.applications_loading.as_deref() == Some(&host) {
                        self.applications_loading = None;
                    }
                    if host == self.config.settings.host {
                        match result {
                            Ok(apps) => self.applications = Some((host, apps)),
                            Err(error) => self.notice = format!("Applications: {error}"),
                        }
                    }
                }
                Event::Windows(result) => {
                    self.windows_loading = false;
                    match result {
                        Ok(windows) => {
                            let native = windows.picker;
                            self.windows = Some(windows);
                            if native
                                && self
                                    .application_picker
                                    .as_ref()
                                    .is_some_and(|picker| picker.source == ApplicationSource::Local)
                            {
                                self.application_picker = None;
                                self.begin_source_selection();
                            }
                        }
                        Err(error) => {
                            if self.config.settings.is_local() {
                                self.notice = format!("Windows: {error}");
                            }
                        }
                    }
                }
                Event::Config(config) if self.enrolling => {
                    // Keep edits made while the worker was redeeming the token.
                    if let Some(origin) = self.editing_server.take()
                        && config.enrollment_origin.as_deref() != Some(origin.as_str())
                    {
                        self.config.remove_server(&origin);
                    }
                    self.config.device_id = config.device_id;
                    self.config.device_token = config.device_token;
                    self.config.identity = config.identity;
                    self.config.certificate = config.certificate;
                    self.config.server = config.server;
                    self.config.enrollment_origin = config.enrollment_origin;
                    self.config.announcement_selection = config.announcement_selection;
                    self.config.remember_server();
                    self.adding_server = false;
                    self.enrollment_token.clear();
                    self.finish_enrollment();
                    self.connect();
                }
                Event::Config(mut config) => {
                    if let Some(name) = &self.managed_name {
                        config.device_name = name.clone();
                    }
                    config.theme = self.config.theme;
                    self.active_settings = Some(config.settings.clone());
                    self.app_id = config
                        .settings
                        .app_id
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    self.config = config;
                }
                Event::Connection(state) => {
                    if state == ConnectionState::Disconnected {
                        self.managed_name = None;
                    }
                    self.connection_state = state;
                    self.connected = state == ConnectionState::Connected;
                    if !self.connected {
                        self.discord_enabled = false;
                        self.announcement_guilds.clear();
                        self.announcement_destination = None;
                        self.announcement_guild.clear();
                        self.announcement_loading = false;
                        self.announcement_pending = None;
                        self.room_id = None;
                        self.viewers = None;
                        self.live = false;
                        self.busy = false;
                        self.active_settings = None;
                        self.watch_url.clear();
                        self.link_code.clear();
                    }
                }
                Event::PairingRequired { origin, message } => {
                    if !self.enrolling
                        && self.config.enrollment_origin.as_deref() == Some(origin.as_str())
                    {
                        if self.editing_server.as_deref() != Some(origin.as_str()) {
                            self.edit_server();
                        }
                        self.notice = message;
                    }
                }
                Event::Status(status) => match status.as_str() {
                    "Pairing failed" => {
                        self.sunshine_pairing_pending = None;
                        self.reset_sunshine_pin();
                    }
                    "Starting stream" => self.update_stream_status("starting"),
                    "Live" => self.update_stream_status("live"),
                    "Ready" => self.update_stream_status("stopped"),
                    "Stream error" => self.update_stream_status("error"),
                    _ => {}
                },
                Event::Log(message) => {
                    const AUDIO_NOTICE: &str = "System audio is unavailable. Capture will retry automatically; see Diagnostics.";
                    if message == "Local capture audio: ready" {
                        if self.notice == AUDIO_NOTICE {
                            self.notice.clear();
                        }
                    } else if message.starts_with("Local capture audio:") {
                        self.notice = AUDIO_NOTICE.into();
                    }
                    if message.starts_with("Registration:") {
                        self.finish_enrollment();
                    }
                    if [
                        "Registration:",
                        "Pairing:",
                        "Stream:",
                        "Server:",
                        "Profile:",
                    ]
                    .iter()
                    .any(|prefix| message.starts_with(prefix))
                    {
                        self.notice = message.clone();
                    }
                    if self.logs.len() >= 120 {
                        self.logs.pop_front();
                    }
                    self.logs.push_back(message);
                }
                Event::Pin(message) => {
                    self.notice = format!(
                        "Open Sunshine → PIN on {} and enter {}.",
                        self.sunshine_pairing_pending
                            .as_deref()
                            .unwrap_or(&self.config.settings.host),
                        message
                    )
                }
                Event::Paired(host) => {
                    // A check that finished after removal must not restore the entry.
                    if !self.config.sunshine_hosts.contains(&host)
                        && self.sunshine_pairing_pending.as_deref() != Some(host.as_str())
                    {
                        continue;
                    }
                    if self.sunshine_pairing_pending.as_deref() == Some(host.as_str()) {
                        self.sunshine_pairing_pending = None;
                        self.reset_sunshine_pin();
                    }
                    self.config.remember_sunshine_host(&host);
                    if host == self.config.settings.host
                        && (self.notice.starts_with("Open Sunshine → PIN")
                            || self.notice.starts_with("Pairing:"))
                    {
                        self.notice.clear();
                    }
                    if host == self.config.settings.host && !self.config.settings.is_local() {
                        self.sunshine_pairing_required = None;
                        self.sunshine_check_error = None;
                        if !self.adding_sunshine_host
                            || gameroom::sunshine::host_address(&self.sunshine_address)
                                .ok()
                                .as_deref()
                                == Some(host.as_str())
                        {
                            self.adding_sunshine_host = false;
                        }
                        self.config.sunshine_host = host.clone();
                        self.applications_loading = Some(host.clone());
                        self.send(Command::ListApplications(host.clone()));
                    }
                    if host == self.config.settings.host
                        || (self.config.settings.is_local() && host == self.config.sunshine_host)
                    {
                        self.paired_host = Some(host);
                    }
                }
                Event::SunshinePairingChecked { host, result } => {
                    if !self.config.sunshine_hosts.contains(&host)
                        || host != self.config.settings.host
                        || self.adding_sunshine_host
                    {
                        continue;
                    }
                    self.sunshine_check_error = None;
                    self.sunshine_pairing_required = None;
                    match result {
                        Ok(true) => {
                            self.sunshine_pairing_required = None;
                            self.paired_host = Some(host.clone());
                            self.applications_loading = Some(host.clone());
                            self.send(Command::ListApplications(host));
                        }
                        Ok(false) => {
                            self.paired_host = None;
                            self.applications = None;
                            self.sunshine_pairing_required = Some(host);
                            self.reset_sunshine_pin();
                        }
                        Err(error) => {
                            self.paired_host = None;
                            self.sunshine_check_error = Some(error);
                        }
                    }
                }
                Event::CaptureCodec(codec) => self.capture_codec = Some(codec),
                Event::ActiveSettings(settings) => self.active_settings = Some(settings),
                Event::State(state) => {
                    if state["type"] == "connected" && self.connected {
                        self.discord_enabled = state["discord_enabled"]
                            .as_bool()
                            .unwrap_or(state["name_locked"] == true);
                        if self.discord_enabled {
                            self.announcement_loading = true;
                            self.send(Command::ListAnnouncementChannels);
                        } else {
                            self.announcement_guilds.clear();
                            self.announcement_destination = None;
                            self.announcement_guild.clear();
                            self.announcement_loading = false;
                            self.announcement_pending = None;
                        }
                    }
                    if matches!(
                        state["action"].as_str(),
                        Some("list_announcement_channels" | "set_announcement_channel")
                    ) {
                        self.announcement_result(&state);
                        continue;
                    }
                    if self.discord_enabled
                        && state["type"] == "announcement"
                        && state["status"] == "unavailable"
                    {
                        self.notice = "Discord announcement unavailable. You can still copy the viewing link.".into();
                    }
                    if let Some(locked) = state["name_locked"].as_bool() {
                        if !locked {
                            self.managed_name = None;
                        } else if let Some(name) = state["name"]
                            .as_str()
                            .filter(|name| !name.trim().is_empty())
                        {
                            self.config.device_name = name.into();
                            self.managed_name = Some(name.into());
                        }
                    }
                    if state["type"] == "viewers" {
                        self.update_viewers(&state);
                        continue;
                    }
                    if matches!(
                        state["status"].as_str(),
                        Some("starting" | "restarting" | "live")
                    ) && let Some(room) =
                        state["room_id"].as_str().filter(|room| !room.is_empty())
                        && self.room_id.as_deref() != Some(room)
                    {
                        self.room_id = Some(room.into());
                        self.viewers = None;
                    }
                    if let Some(status) = state.get("status").and_then(|v| v.as_str()) {
                        self.update_stream_status(status);
                    }
                    if self.live
                        && let Some(url) = state.get("watch_url").and_then(|v| v.as_str())
                    {
                        self.watch_url = url.into();
                    }
                    if let Some(code) = state
                        .get("code")
                        .or_else(|| state.get("link_code"))
                        .and_then(|v| v.as_str())
                    {
                        self.link_code = code.into();
                    }
                    if let Some(error) = state.get("error").and_then(|v| v.as_str()) {
                        self.notice = error.into();
                        self.busy = false;
                    }
                    if let Some(settings) = state
                        .get("settings")
                        .cloned()
                        .and_then(|v| serde_json::from_value::<Settings>(v).ok())
                    {
                        self.app_id = settings.app_id.map(|n| n.to_string()).unwrap_or_default();
                        self.config.settings = settings;
                    }
                }
            }
        }
    }

    fn update_viewers(&mut self, state: &serde_json::Value) {
        if !self.connected || !(self.live || self.busy) {
            return;
        }
        let Some(room) = self.room_id.as_deref() else {
            return;
        };
        if state["room_id"].as_str() != Some(room) {
            return;
        }
        // Replace the whole snapshot. Duplicate names are separate connections;
        // a malformed message must not turn an unknown count into zero.
        if let Some(viewers) = state["viewers"].as_array().and_then(|names| {
            names
                .iter()
                .map(|name| name.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        }) {
            self.viewers = Some(viewers);
        }
    }

    fn update_stream_status(&mut self, status: &str) {
        match status {
            "starting" | "restarting" => {
                if !self.busy {
                    self.capture_codec = None;
                }
                self.live = false;
                self.busy = true;
            }
            "live" => {
                self.live = true;
                self.busy = false;
                self.active_settings
                    .get_or_insert_with(|| self.config.settings.clone());
            }
            "stopped" | "idle" | "error" => {
                self.room_id = None;
                self.viewers = None;
                self.capture_codec = None;
                self.live = false;
                self.busy = false;
                self.active_settings = None;
                self.watch_url.clear();
                self.stream_feedback = None;
            }
            _ => {}
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Gameroom").size(21.0).strong());
            ui.add_space(12.0);
            for (tab, title) in [
                (Tab::Stream, "Stream"),
                (Tab::Capture, "Capture"),
                (Tab::Settings, "Settings"),
                (Tab::Diagnostics, "Diagnostics"),
            ] {
                ui.selectable_value(&mut self.tab, tab, title);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let title = if self.show_attendees {
                    "Hide attendee list"
                } else {
                    "View attendee list"
                };
                let toggle = ui
                    .button(if self.show_attendees { "›" } else { "‹" })
                    .on_hover_text(title);
                toggle.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), title)
                });
                if toggle.clicked() {
                    self.show_attendees = !self.show_attendees;
                }
                if self.live || self.busy {
                    let count = self.viewers.as_ref().map_or_else(
                        || "— viewing".into(),
                        |names| format!("{} viewing", names.len()),
                    );
                    ui.label(RichText::new(count).weak());
                }
                self.stream_indicator(ui);
            });
        });
        ui.separator();
    }

    fn stream_indicator(&self, ui: &mut egui::Ui) {
        let status = if self.live {
            "Live"
        } else if self.busy {
            "Starting"
        } else if self.connected && (1..=256).contains(&self.config.stream_password.len()) {
            "Ready"
        } else {
            "Idle"
        };
        let color = if self.live {
            ui.visuals().text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        ui.label(RichText::new(status).color(color));
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
        let center = rect.center();
        let painter = ui.painter();
        if self.live {
            painter.circle_filled(
                center,
                7.0,
                Color32::from_rgba_unmultiplied(240, 40, 45, 28),
            );
        }
        painter.circle_filled(
            center,
            5.5,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        );
        painter.circle_filled(
            center,
            4.5,
            if self.live {
                Color32::from_rgb(240, 40, 45)
            } else {
                ui.visuals().weak_text_color().gamma_multiply(0.35)
            },
        );
        if self.live {
            painter.circle_filled(
                center + Vec2::new(-1.3, -1.5),
                1.3,
                Color32::from_rgb(255, 175, 175),
            );
        }
        response.on_hover_text(if self.live {
            "Stream is live"
        } else {
            "Not streaming"
        });
    }

    fn attendee_list(&self, ui: &mut egui::Ui) {
        ui.heading("Attendees");
        if let Some(viewers) = &self.viewers {
            ui.label(RichText::new(format!("{} watching", viewers.len())).weak());
            ui.separator();
            if viewers.is_empty() {
                ui.label(RichText::new("No one is watching yet.").weak());
            } else {
                let height = ui.text_style_height(&egui::TextStyle::Body);
                egui::ScrollArea::vertical()
                    .id_salt("attendee_names")
                    .auto_shrink([false, false])
                    .show_rows(ui, height, viewers.len(), |ui, rows| {
                        for row in rows {
                            ui.add(egui::Label::new(&viewers[row]).truncate())
                                .on_hover_text(&viewers[row]);
                        }
                    });
            }
        } else {
            let message = if !self.connected {
                "Connect to the relay to view attendees."
            } else if self.live || self.busy {
                "Viewer information unavailable."
            } else {
                "Start a stream to view attendees."
            };
            ui.label(RichText::new(message).weak());
        }
    }

    fn stream(&mut self, ui: &mut egui::Ui) {
        self.server_picker(ui);
        let password_ready = (1..=256).contains(&self.config.stream_password.len());
        let source_ready = !self.selecting_source
            && (self.config.settings.is_local() || !self.adding_sunshine_host)
            && (self.config.settings.window_target() != Some("picker") || self.selection_ready);
        let streaming = self.live || self.busy;
        ui.heading("Stream");
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::BOTTOM), |ui| {
                if streaming {
                    if ui.button("Stop stream").clicked() {
                        self.action("stop");
                    }
                } else if ui
                    .add_enabled(
                        self.connected && !self.adding_server && password_ready && source_ready,
                        self.appearance.primary("Start stream"),
                    )
                    .clicked()
                {
                    self.action("start");
                }
            });
        });
        if !self.connected {
            let message = match self.connection_state {
                ConnectionState::Connecting => "Connecting to the relay.",
                ConnectionState::Reconnecting => "Reconnecting to the relay.",
                _ => "Connect to the relay to start a stream.",
            };
            ui.label(RichText::new(message).weak());
        } else if !password_ready && !streaming {
            ui.label(RichText::new("Set a stream password to start.").weak());
        } else if !source_ready && !streaming {
            ui.label(
                RichText::new(if self.config.settings.is_local() {
                    "Choose a window in Capture before starting."
                } else {
                    "Choose a Sunshine host in Capture before starting."
                })
                .weak(),
            );
        }

        let settings = self
            .active_settings
            .as_ref()
            .filter(|_| streaming)
            .unwrap_or(&self.config.settings);
        ui.horizontal_wrapped(|ui| {
            let source = if settings.is_local() {
                if let Some(target) = settings.window_target() {
                    self.windows
                        .as_ref()
                        .and_then(|list| list.windows.iter().find(|window| window.id == target))
                        .map_or_else(
                            || "Application window".into(),
                            |window| window.title.clone(),
                        )
                } else {
                    "Desktop (this computer)".into()
                }
            } else {
                match settings.app_id {
                    Some(id) => self
                        .applications
                        .as_ref()
                        .filter(|(host, _)| host == &settings.host)
                        .and_then(|(_, apps)| apps.iter().find(|app| app.id == id))
                        .map_or_else(
                            || format!("App {id} ({})", settings.host),
                            |app| app.title.clone(),
                        ),
                    None => format!("Desktop ({})", settings.host),
                }
            };
            for (title, value) in [
                ("Source", source),
                (
                    "Resolution",
                    format!("{} × {}", settings.width, settings.height),
                ),
                ("Frame rate", format!("{} fps", settings.fps)),
                (
                    "Bitrate",
                    format!("{} Mbps", settings.bitrate as f64 / 1000.0),
                ),
                (
                    "Codec",
                    codec_name(if streaming {
                        self.capture_codec.as_deref().unwrap_or(&settings.codec)
                    } else {
                        &settings.codec
                    })
                    .into(),
                ),
            ] {
                ui.vertical(|ui| {
                    label(ui, title);
                    if title == "Source" {
                        ui.set_max_width((ui.available_width() * 0.45).clamp(140.0, 260.0));
                        ui.add(egui::Label::new(&value).truncate())
                            .on_hover_text(&value);
                    } else {
                        ui.label(value);
                    }
                });
                ui.add_space(12.0);
            }
        });
        ui.separator();

        if self.live && !self.watch_url.is_empty() {
            label(ui, "Viewing link");
            ui.horizontal_wrapped(|ui| {
                if ui.add(self.appearance.primary("Copy link")).clicked() {
                    self.copy(ui, self.watch_url.clone(), "Link copied.");
                }
            });
        }
        self.password(ui);
    }

    fn password(&mut self, ui: &mut egui::Ui) {
        let set = !self.config.stream_password.is_empty();
        ui.horizontal_wrapped(|ui| {
            ui.label("Stream password");
            ui.label(RichText::new(if set { "Set" } else { "Not set" }).weak());
            if set && ui.button("Copy password").clicked() {
                self.copy(ui, self.config.stream_password.clone(), "Password copied.");
            }
            if self.password_draft.is_none()
                && ui
                    .button(if set { "Change" } else { "Set password" })
                    .clicked()
            {
                self.password_draft = Some(String::new());
            }
            if let Some((message, until)) = self.stream_feedback
                && ui.input(|input| input.time) < until
            {
                ui.label(RichText::new(message).weak());
            }
        });
        let Some(draft) = &mut self.password_draft else {
            return;
        };
        let mut save = false;
        let mut generate = false;
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            let response = ui.add(
                egui::TextEdit::singleline(draft)
                    .password(!self.show_stream_password)
                    .hint_text("New password")
                    .desired_width(200.0),
            );
            let saved = draft == &self.config.stream_password && !draft.is_empty();
            let valid = (1..=256).contains(&draft.len());
            let enter =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            save = ui
                .add_enabled(valid && !saved, egui::Button::new("Save"))
                .clicked()
                || (valid && !saved && enter);
            if ui
                .button(if self.show_stream_password {
                    "Hide"
                } else {
                    "Show"
                })
                .clicked()
            {
                self.show_stream_password = !self.show_stream_password;
            }
            generate = ui.button("Generate").clicked();
            close = ui.button(if saved { "Done" } else { "Cancel" }).clicked() || (saved && enter);
        });
        if self.live {
            ui.label(RichText::new("Changing the password reconnects viewers.").weak());
        }
        if save {
            self.config.stream_password = std::mem::take(draft);
            self.sync();
        }
        if generate && self.generate_password() {
            self.stream_feedback =
                Some(("Password generated.", ui.input(|input| input.time) + 2.5));
        }
        if save || close {
            self.password_draft = None;
            self.show_stream_password = false;
        }
    }

    fn copy(&mut self, ui: &egui::Ui, value: String, feedback: &'static str) {
        ui.ctx().copy_text(value);
        self.stream_feedback = Some((feedback, ui.input(|input| input.time) + 2.5));
    }

    fn preset_for(&self, settings: &Settings) -> &str {
        let video = settings.video_settings();
        self.config
            .presets
            .iter()
            .find(|preset| {
                self.config.selected_video_preset.as_deref() == Some(preset.name.as_str())
                    && preset.settings == video
            })
            .or_else(|| {
                self.config
                    .presets
                    .iter()
                    .find(|preset| preset.settings == video)
            })
            .map_or("Custom settings", |preset| preset.name.as_str())
    }

    fn preset_picker(&mut self, ui: &mut egui::Ui) {
        let mut selected = None;
        let mut add = false;
        let mut delete = false;
        let current = self.preset_for(&self.config.settings).to_owned();
        egui::ComboBox::from_id_salt("preset")
            .selected_text(if self.adding_preset {
                "Add preset"
            } else {
                &current
            })
            .width((ui.available_width() - 150.0).clamp(200.0, 480.0))
            .show_ui(ui, |ui| {
                for (index, preset) in self.config.presets.iter().enumerate() {
                    if ui
                        .selectable_label(
                            !self.adding_preset && preset.name == current,
                            &preset.name,
                        )
                        .clicked()
                    {
                        selected = Some(index);
                    }
                }
                if !self.config.presets.is_empty() {
                    ui.separator();
                }
                add = ui
                    .selectable_label(self.adding_preset, "Add preset")
                    .clicked();
                if self
                    .config
                    .presets
                    .iter()
                    .any(|preset| preset.name == current)
                {
                    delete = ui.button("Delete current preset").clicked();
                }
            });
        if let Some(index) = selected {
            self.config.selected_video_preset = Some(self.config.presets[index].name.clone());
            self.config.presets[index]
                .settings
                .apply_to(&mut self.config.settings);
            self.adding_preset = false;
            self.sync();
        }
        if add {
            self.adding_preset = true;
            self.preset_name.clear();
        }
        if delete {
            self.config.presets.retain(|preset| preset.name != current);
            self.config.selected_video_preset = None;
            self.sync();
        }
    }

    fn capture(
        &mut self,
        ui: &mut egui::Ui,
        current_display: impl FnOnce() -> Option<DisplayMode>,
    ) {
        ui.heading("Source");
        let mut local = self.config.settings.is_local();
        let mut choose_local = None;
        ui.horizontal(|ui| {
            let response = ui.selectable_value(&mut local, true, "This computer");
            if response.clicked() {
                choose_local = Some(response);
            }
            ui.selectable_value(&mut local, false, "Remote Sunshine");
        });
        self.select_local_source(local);
        if let Some(response) = choose_local {
            self.open_application_picker(ApplicationSource::Local, &response);
        }
        if local {
            self.local_source_picker(ui);
        } else {
            self.sunshine_host_picker(ui);
        }

        ui.separator();
        ui.horizontal(|ui| {
            ui.heading("Video");
            if ui.button("Match display").clicked() {
                if let Some(mode) = current_display() {
                    mode.apply(&mut self.config.settings);
                } else {
                    self.notice = "Could not read the current display mode.".into();
                }
            }
        });
        self.video_presets(ui);
        self.quality(ui);
        if self.live && self.active_settings.as_ref() != Some(&self.config.settings) {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        self.config.settings.is_local() || !self.adding_sunshine_host,
                        self.appearance.primary("Apply changes"),
                    )
                    .clicked()
                {
                    self.action("settings");
                }
                ui.label(RichText::new("Capture restarts. The viewing link stays active.").weak());
            });
        }
    }

    fn select_local_source(&mut self, local: bool) {
        if local == self.config.settings.is_local() {
            return;
        }
        self.discard_window();
        if local {
            if !self.adding_sunshine_host && !self.config.settings.host.is_empty() {
                self.config.sunshine_host = self.config.settings.host.clone();
            }
            self.config.settings.host = LOCAL_CAPTURE_HOST.into();
        } else {
            self.config.settings.host = self.config.sunshine_host.clone();
            self.adding_sunshine_host = !self
                .config
                .sunshine_hosts
                .contains(&self.config.sunshine_host);
            if !self.adding_sunshine_host {
                self.send(Command::CheckPairing(self.config.settings.host.clone()));
            }
        }
        self.sync();
    }

    fn select_sunshine_host(&mut self, host: String) {
        if host != self.config.settings.host {
            self.config.settings.app_id = None;
            self.app_id.clear();
        }
        self.config.settings.host = host.clone();
        self.config.sunshine_host = host.clone();
        self.adding_sunshine_host = false;
        self.paired_host = None;
        self.applications = None;
        self.applications_loading = None;
        self.application_picker = None;
        self.notice.clear();
        self.sunshine_pairing_required = None;
        self.sunshine_check_error = None;
        self.reset_sunshine_pin();
        self.send(Command::CheckPairing(host));
        self.sync();
    }

    fn sunshine_host_picker(&mut self, ui: &mut egui::Ui) {
        let mut selected = None;
        let mut add = false;
        let mut remove = false;
        ui.add_enabled_ui(self.sunshine_pairing_pending.is_none(), |ui| {
            ui.horizontal(|ui| {
                ui.label("Host");
                egui::ComboBox::from_id_salt("saved_sunshine_hosts")
                    .width((ui.available_width() - 150.0).clamp(200.0, 480.0))
                    .selected_text(if self.adding_sunshine_host {
                        "Add host"
                    } else {
                        &self.config.settings.host
                    })
                    .show_ui(ui, |ui| {
                        for host in &self.config.sunshine_hosts {
                            if ui
                                .selectable_label(
                                    !self.adding_sunshine_host
                                        && host == &self.config.settings.host,
                                    host,
                                )
                                .clicked()
                            {
                                selected = Some(host.clone());
                            }
                        }
                        if !self.config.sunshine_hosts.is_empty() {
                            ui.separator();
                        }
                        if !self.adding_sunshine_host {
                            remove = ui.selectable_label(false, "Remove pairing").clicked();
                        }
                        if ui
                            .selectable_label(self.adding_sunshine_host, "Add host")
                            .clicked()
                        {
                            add = true;
                        }
                    });
            });
        });
        if add {
            self.adding_sunshine_host = true;
            self.sunshine_address.clear();
            self.application_picker = None;
            self.notice.clear();
            self.sunshine_pairing_required = None;
            self.sunshine_check_error = None;
            self.reset_sunshine_pin();
        }
        if let Some(host) = selected {
            self.select_sunshine_host(host);
        }
        if remove {
            let host = self.config.settings.host.clone();
            match gameroom::sunshine::remove_pairing(&host) {
                Ok(()) => {
                    self.config.sunshine_hosts.retain(|saved| saved != &host);
                    self.config.sunshine_host.clear();
                    self.config.settings.host.clear();
                    self.config.settings.app_id = None;
                    self.app_id.clear();
                    self.paired_host = None;
                    self.applications = None;
                    self.applications_loading = None;
                    self.application_picker = None;
                    self.adding_sunshine_host = true;
                    self.sunshine_address.clear();
                    self.sunshine_pairing_required = None;
                    self.sunshine_check_error = None;
                    self.notice.clear();
                    self.reset_sunshine_pin();
                    self.sync();
                }
                Err(error) => self.notice = format!("Pairing: Could not remove {host}: {error}"),
            }
        }
        if self.adding_sunshine_host {
            label(ui, "Host address");
            ui.add(
                egui::TextEdit::singleline(&mut self.sunshine_address)
                    .hint_text("Paste address")
                    .interactive(self.sunshine_pairing_pending.is_none())
                    .desired_width(f32::INFINITY),
            );
            self.pairing_controls(ui, "Pair with Sunshine");
            return;
        }
        let paired = self.paired_host.as_deref() == Some(self.config.settings.host.as_str());
        if paired {
            ui.label(RichText::new("Paired").color(ui.visuals().hyperlink_color));
        }
        if paired {
            self.remote_application_picker(ui);
        } else if self.sunshine_pairing_required.as_deref()
            == Some(self.config.settings.host.as_str())
        {
            ui.label("This host needs to be paired.");
            self.pairing_controls(ui, "Pair with Sunshine");
        } else if let Some(error) = &self.sunshine_check_error {
            ui.label("Could not connect to Sunshine.")
                .on_hover_text(error);
            if ui.button("Retry").clicked() {
                self.sunshine_check_error = None;
                self.send(Command::CheckPairing(self.config.settings.host.clone()));
            }
        } else {
            ui.label("Connecting to Sunshine…");
        }
    }

    fn local_source_picker(&mut self, ui: &mut egui::Ui) {
        let title = match self.config.settings.window_target() {
            None => "Desktop".to_owned(),
            Some("picker") if !self.selection_title.is_empty() => self.selection_title.clone(),
            Some("picker") if self.selection_ready || self.live => "Selected source".into(),
            Some(target) => self
                .windows
                .as_ref()
                .and_then(|list| list.windows.iter().find(|window| window.id == target))
                .map_or_else(|| "Choose a window".into(), |window| window.title.clone()),
        };
        ui.add(egui::Label::new(title).truncate());
        if self.config.settings.window_target() == Some("picker") {
            ui.label(if self.selection_ready {
                "Ready to stream."
            } else if self.live {
                "Sharing the selected source."
            } else {
                "Choose a window before starting the stream."
            });
        }
        if self.selecting_source {
            ui.horizontal(|ui| {
                ui.label("Choose a screen or window in the desktop dialog…");
                if ui.button("Cancel").clicked() {
                    self.discard_window();
                }
            });
        }
        if ui
            .checkbox(
                &mut self.config.settings.transmit_discord_audio,
                "Transmit Discord Audio",
            )
            .changed()
        {
            self.sync();
        }
        let audio_summary = match (
            self.config.settings.window_target().is_some(),
            self.config.settings.transmit_discord_audio,
        ) {
            (true, true) => "Audio: selected window + Discord",
            (true, false) => "Audio: selected window",
            (false, true) => "Audio: system output",
            (false, false) => "Audio: system output (excluding Discord)",
        };
        ui.label(RichText::new(audio_summary).weak());
    }

    fn remote_application_picker(&mut self, ui: &mut egui::Ui) {
        label(ui, "Application");
        let title = self
            .applications
            .as_ref()
            .filter(|(host, _)| host == &self.config.settings.host)
            .and_then(|(_, apps)| {
                apps.iter().find(|app| {
                    self.config.settings.app_id.map_or_else(
                        || app.title.eq_ignore_ascii_case("Desktop"),
                        |id| app.id == id,
                    )
                })
            })
            .map_or_else(|| "Choose an application".into(), |app| app.title.clone());
        self.application_button(
            ui,
            &title,
            ApplicationSource::Remote(self.config.settings.host.clone()),
        );
    }

    fn application_button(&mut self, ui: &mut egui::Ui, title: &str, source: ApplicationSource) {
        let response = ui
            .add_sized(
                [ui.available_width().min(360.0), 32.0],
                egui::Button::new(title).right_text("  ").truncate(),
            )
            .on_hover_text(title);
        let arrow = response.rect.right_center() - egui::vec2(15.0, 0.0);
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                arrow + egui::vec2(-4.0, -2.0),
                arrow + egui::vec2(4.0, -2.0),
                arrow + egui::vec2(0.0, 3.0),
            ],
            ui.visuals().text_color(),
            egui::Stroke::NONE,
        ));
        if response.clicked() {
            self.open_application_picker(source, &response);
        }
    }

    fn open_application_picker(&mut self, source: ApplicationSource, response: &egui::Response) {
        if source == ApplicationSource::Local
            && self.windows.as_ref().is_some_and(|list| list.picker)
        {
            self.begin_source_selection();
            return;
        }
        self.refresh_applications(&source);
        self.application_picker = Some(ApplicationPicker {
            source,
            anchor: response.rect,
            layer: response.layer_id,
        });
    }

    fn begin_source_selection(&mut self) {
        self.discard_window();
        self.selecting_source = self.send(Command::SelectSource);
        self.notice.clear();
    }

    fn discard_window(&mut self) {
        if self.selection_ready || self.selecting_source {
            self.send(Command::DiscardSource);
        }
        self.selection_ready = false;
        self.selecting_source = false;
    }

    fn refresh_applications(&mut self, source: &ApplicationSource) {
        match source {
            ApplicationSource::Local => {
                self.windows_loading = true;
                self.send(Command::ListWindows);
            }
            ApplicationSource::Remote(host) => {
                self.applications_loading = Some(host.clone());
                self.send(Command::ListApplications(host.clone()));
            }
        }
    }

    fn application_dialog(&mut self, ctx: &egui::Context) {
        let Some(picker) = self.application_picker.take() else {
            return;
        };
        if matches!(&picker.source, ApplicationSource::Remote(host) if host != &self.config.settings.host)
            || (picker.source == ApplicationSource::Local && !self.config.settings.is_local())
        {
            return;
        }
        if picker.source == ApplicationSource::Local && self.windows.is_none() {
            self.application_picker = Some(picker);
            return;
        }
        let mut choices: Vec<(String, String)> = match &picker.source {
            ApplicationSource::Local => {
                let mut choices = vec![(LOCAL_CAPTURE_HOST.into(), "Desktop".into())];
                if let Some(list) = &self.windows {
                    if list.picker {
                        choices.push((
                            format!("{LOCAL_WINDOW_PREFIX}picker"),
                            "Application window".into(),
                        ));
                    } else {
                        choices.extend(list.windows.iter().map(|window| {
                            (
                                format!("{LOCAL_WINDOW_PREFIX}{}", window.id),
                                window.title.clone(),
                            )
                        }));
                    }
                }
                choices
            }
            ApplicationSource::Remote(host) => self
                .applications
                .as_ref()
                .filter(|(loaded, _)| loaded == host)
                .map(|(_, apps)| {
                    apps.iter()
                        .map(|app| {
                            (
                                if app.title.eq_ignore_ascii_case("Desktop") {
                                    String::new()
                                } else {
                                    app.id.to_string()
                                },
                                app.title.clone(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };
        choices.sort_by_cached_key(|(_, title)| (title != "Desktop", title.to_lowercase()));
        let selected = match &picker.source {
            ApplicationSource::Local => self.config.settings.host.clone(),
            ApplicationSource::Remote(_) => self.app_id.clone(),
        };
        let loading = match &picker.source {
            ApplicationSource::Local => self.windows_loading,
            ApplicationSource::Remote(host) => self.applications_loading.as_ref() == Some(host),
        };
        let mut chosen = None;
        let mut refresh = false;
        let mut open = true;
        let width = ctx.content_rect().width().min(440.0) - 32.0;
        egui::Popup::new(
            egui::Id::unique("application_picker"),
            ctx.clone(),
            picker.anchor,
            picker.layer,
        )
        .open_bool(&mut open)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(width)
        .show(|ui| {
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .id_salt("application_rows")
                .max_height(300.0)
                .show_rows(ui, 32.0, choices.len(), |ui, rows| {
                    for row in rows {
                        let (id, title) = &choices[row];
                        if ui
                            .add(
                                egui::Button::new(())
                                    .left_text(title)
                                    .selected(*id == selected)
                                    .truncate()
                                    .min_size(Vec2::new(ui.available_width(), 32.0)),
                            )
                            .on_hover_text(title)
                            .clicked()
                        {
                            chosen = Some(id.clone());
                        }
                    }
                    if choices.is_empty() {
                        ui.label(if loading {
                            "Loading applications…"
                        } else {
                            "No applications found."
                        });
                    }
                });
            ui.separator();
            refresh = ui
                .add_enabled(
                    !loading,
                    egui::Button::new(if loading { "Refreshing…" } else { "Refresh" }),
                )
                .clicked();
        });
        if refresh {
            self.refresh_applications(&picker.source);
        }
        if !open {
            return;
        }
        if let Some(id) = chosen {
            match picker.source {
                ApplicationSource::Local if id == format!("{LOCAL_WINDOW_PREFIX}picker") => {
                    self.begin_source_selection();
                    return;
                }
                ApplicationSource::Local => {
                    self.discard_window();
                    self.config.settings.host = id;
                    self.sync();
                    return;
                }
                ApplicationSource::Remote(_) => {
                    self.config.settings.app_id = id.parse().ok();
                    self.app_id = id;
                    self.sync();
                    return;
                }
            }
        }
        self.application_picker = Some(picker);
    }

    fn reset_sunshine_pin(&mut self) {
        if self.sunshine_pairing_pending.is_some() {
            return;
        }
        loop {
            match gameroom::sunshine::generate_pairing_pin() {
                Ok(pin) if pin == self.pin => continue,
                Ok(pin) => {
                    self.pin = pin;
                    break;
                }
                Err(error) => {
                    self.pin.clear();
                    self.notice = format!("Pairing: Could not generate a PIN: {error}");
                    break;
                }
            }
        }
    }

    fn pairing_controls(&mut self, ui: &mut egui::Ui, title: &str) {
        ui.add_enabled_ui(self.sunshine_pairing_pending.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Pairing PIN");
                ui.add(
                    egui::TextEdit::singleline(&mut self.pin)
                        .desired_width(55.0)
                        .char_limit(4),
                );
                let valid = self.pin.len() == 4
                    && self.pin.bytes().all(|b| b.is_ascii_digit())
                    && (!self.adding_sunshine_host
                        || gameroom::sunshine::host_address(&self.sunshine_address).is_ok());
                if ui.add_enabled(valid, egui::Button::new(title)).clicked() {
                    if self.adding_sunshine_host {
                        let host =
                            gameroom::sunshine::host_address(&self.sunshine_address).unwrap();
                        if self.config.settings.host != host {
                            self.config.settings.app_id = None;
                            self.app_id.clear();
                        }
                        self.config.settings.host = host.clone();
                        self.config.sunshine_host = host;
                        self.paired_host = None;
                        self.applications = None;
                        self.applications_loading = None;
                        self.application_picker = None;
                        self.sync();
                    }
                    self.notice = format!(
                        "Open Sunshine → PIN on {} and enter {}.",
                        self.config.settings.host, self.pin
                    );
                    if self.send(Command::Pair {
                        config: self.config.clone(),
                        pin: self.pin.clone(),
                    }) {
                        self.sunshine_pairing_pending = Some(self.config.settings.host.clone());
                    }
                }
            });
        });
    }

    fn quality(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.config.settings;
        ui.horizontal_wrapped(|ui| {
            ui.vertical(|ui| {
                label(ui, "Resolution");
                egui::ComboBox::from_id_salt("resolution")
                    .selected_text(format!("{} × {}", settings.width, settings.height))
                    .width(140.0)
                    .show_ui(ui, |ui| {
                        for (width, height) in
                            [(3840, 2160), (2560, 1440), (1920, 1080), (1280, 720)]
                        {
                            if ui
                                .selectable_label(
                                    (settings.width, settings.height) == (width, height),
                                    format!("{width} × {height}"),
                                )
                                .clicked()
                            {
                                settings.width = width;
                                settings.height = height;
                            }
                        }
                    });
            });
            ui.vertical(|ui| {
                label(ui, "Frame rate");
                egui::ComboBox::from_id_salt("fps")
                    .selected_text(format!("{} fps", settings.fps))
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for fps in [24, 30, 60, 90, 120, 144, 165, 240] {
                            ui.selectable_value(&mut settings.fps, fps, format!("{fps} fps"));
                        }
                    });
            });
            ui.vertical(|ui| {
                label(ui, "Bitrate (Mbps)");
                let mut mbps = settings.bitrate as f64 / 1000.0;
                if ui
                    .add(
                        egui::DragValue::new(&mut mbps)
                            .range(1.0..=300.0)
                            .speed(1.0),
                    )
                    .changed()
                {
                    settings.bitrate = (mbps * 1000.0).round() as u32;
                }
            });
            ui.vertical(|ui| {
                label(ui, "Codec");
                egui::ComboBox::from_id_salt("codec")
                    .selected_text(codec_name(&settings.codec))
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for codec in ["av1", "hevc", "h264"] {
                            ui.selectable_value(
                                &mut settings.codec,
                                codec.into(),
                                codec_name(codec),
                            );
                        }
                    });
            });
        });
        egui::CollapsingHeader::new("Custom dimensions").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Width");
                ui.add(
                    egui::DragValue::new(&mut settings.width)
                        .range(1..=MAX_CAPTURE_DIMENSION)
                        .suffix(" px"),
                );
                ui.label("Height");
                ui.add(
                    egui::DragValue::new(&mut settings.height)
                        .range(1..=MAX_CAPTURE_DIMENSION)
                        .suffix(" px"),
                );
            });
        });
    }

    fn save_video_preset(&mut self) {
        let name = self.preset_name.trim().to_owned();
        if name.is_empty() {
            return;
        }
        let settings = self.config.settings.video_settings();
        if let Err(error) = settings.validate() {
            self.notice = error.to_string();
            return;
        }
        self.config.presets.retain(|preset| preset.name != name);
        self.config.selected_video_preset = Some(name.clone());
        self.config.presets.push(Preset { name, settings });
        self.preset_name.clear();
        self.adding_preset = false;
        self.sync();
    }

    fn video_presets(&mut self, ui: &mut egui::Ui) {
        let was_adding = self.adding_preset;
        let mut save = false;
        ui.horizontal(|ui| {
            ui.label("Preset");
            self.preset_picker(ui);
            let valid = self.config.settings.video_settings().validate().is_ok()
                && (!self.adding_preset || !self.preset_name.trim().is_empty());
            save = ui.add_enabled(valid, egui::Button::new("Save")).clicked();
        });
        if self.adding_preset {
            label(ui, "Preset name");
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.preset_name)
                        .id(egui::Id::unique("video_profile_name"))
                        .hint_text("Enter name")
                        .desired_width((ui.available_width() - 85.0).max(100.0)),
                );
                if !was_adding {
                    response.request_focus();
                }
                save |=
                    response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if ui.button("Cancel").clicked() {
                    self.adding_preset = false;
                    self.preset_name.clear();
                    save = false;
                }
            });
        }
        if save {
            if self.adding_preset {
                self.save_video_preset();
            } else {
                let settings = &self.config.settings;
                self.preset_name = format!(
                    "{} × {} · {} fps · {} Mbps · {}",
                    settings.width,
                    settings.height,
                    settings.fps,
                    settings.bitrate as f64 / 1000.0,
                    codec_name(&settings.codec)
                );
                self.adding_preset = true;
                ui.ctx().memory_mut(|memory| {
                    memory.request_focus(egui::Id::unique("video_profile_name"))
                });
            }
        }
    }

    fn disconnect_server(&mut self) {
        self.send(Command::Disconnect);
        self.connection_state = ConnectionState::Disconnected;
        self.connected = false;
        self.live = false;
        self.busy = false;
        self.active_settings = None;
        self.capture_codec = None;
        self.room_id = None;
        self.viewers = None;
        self.watch_url.clear();
        self.managed_name = None;
        self.discord_enabled = false;
        self.announcement_guilds.clear();
        self.announcement_destination = None;
        self.announcement_guild.clear();
        self.announcement_loading = false;
        self.announcement_pending = None;
    }

    fn edit_server(&mut self) {
        let Some(origin) = self.config.enrollment_origin.clone() else {
            return;
        };
        self.disconnect_server();
        self.config.remember_server();
        self.adding_server = true;
        self.editing_server = Some(origin.clone());
        self.pairing_server_url = origin;
        self.pairing_certificate = self.config.certificate.clone();
        self.enrollment_token.clear();
        self.notice.clear();
    }

    fn delete_server(&mut self) {
        let Some(origin) = self.config.enrollment_origin.clone() else {
            return;
        };
        self.disconnect_server();
        self.config.remove_server(&origin);
        self.editing_server = None;
        self.adding_server = self.config.servers.is_empty();
        self.pairing_server_url.clear();
        self.pairing_certificate.clear();
        self.enrollment_token.clear();
        self.notice.clear();
        self.sync();
    }

    fn server_picker(&mut self, ui: &mut egui::Ui) {
        let mut selected = None;
        let mut add = false;
        let mut edit = false;
        let mut delete = false;
        let can_manage = self.config.enrolled_for_selected_server()
            && (!self.adding_server || self.editing_server.is_some());
        ui.horizontal(|ui| {
            ui.label("Server");
            ui.add_enabled_ui(!self.enrolling, |ui| {
                let title = if self.adding_server {
                    if self.editing_server.is_some() {
                        "Edit server"
                    } else {
                        "Add server"
                    }
                } else if !self.config.enrolled_for_selected_server() {
                    "Select server"
                } else {
                    self.config.server.as_str()
                };
                egui::ComboBox::from_id_salt("saved_servers")
                    .width((ui.available_width() - 150.0).clamp(100.0, 480.0))
                    .truncate()
                    .selected_text(title)
                    .show_ui(ui, |ui| {
                        for server in &self.config.servers {
                            if ui
                                .selectable_label(
                                    (!self.adding_server || self.editing_server.is_some())
                                        && server.origin == self.config.server,
                                    &server.origin,
                                )
                                .clicked()
                            {
                                selected = Some(server.origin.clone());
                            }
                        }
                        if !self.config.servers.is_empty() {
                            ui.separator();
                        }
                        if ui
                            .selectable_label(
                                self.adding_server && self.editing_server.is_none(),
                                "Add server",
                            )
                            .clicked()
                        {
                            add = true;
                        }
                        if can_manage {
                            edit = ui.selectable_label(false, "Edit / re-pair").clicked();
                            delete = ui.selectable_label(false, "Delete server").clicked();
                        }
                    });
            });
            if !self.adding_server && self.config.enrolled_for_selected_server() {
                match self.connection_state {
                    ConnectionState::Connecting | ConnectionState::Reconnecting => {
                        ui.spinner();
                    }
                    ConnectionState::Connected => {
                        if ui.button("Disconnect").clicked() {
                            self.send(Command::Disconnect);
                        }
                    }
                    ConnectionState::Disconnected => {
                        if ui.button("Connect").clicked() {
                            self.connect();
                        }
                    }
                }
            }
        });
        if add {
            self.disconnect_server();
            self.config.remember_server();
            self.adding_server = true;
            self.editing_server = None;
            self.pairing_server_url.clear();
            self.pairing_certificate.clear();
            self.enrollment_token.clear();
            self.notice.clear();
        }
        if edit {
            self.edit_server();
        }
        if delete {
            self.delete_server();
        }
        if let Some(origin) = selected
            && (self.adding_server || origin != self.config.server || !self.connected)
        {
            self.disconnect_server();
            if let Err(error) = self.config.select_server(&origin) {
                self.notice = error.to_string();
            } else {
                self.adding_server = false;
                self.editing_server = None;
                self.enrollment_token.clear();
                self.notice.clear();
                self.managed_name = None;
                self.announcement_guilds.clear();
                self.announcement_destination = None;
                self.connect();
            }
        }
        if self.adding_server {
            self.relay(ui);
        }
        if self.tab == Tab::Stream && self.connected && self.discord_enabled && !self.adding_server
        {
            self.announcement_settings(ui);
        }
        if let Some(name) = &self.managed_name {
            ui.horizontal(|ui| {
                ui.label(name);
                label(ui, "From Discord");
            });
        }
        ui.separator();
    }

    fn relay(&mut self, ui: &mut egui::Ui) {
        let disconnected = self.connection_state == ConnectionState::Disconnected;
        let editable = disconnected && !self.enrolling;
        ui.add_enabled_ui(editable, |ui| {
            ui.columns_const(|[server, token]| {
                label(server, "Server URL");
                server.add(
                    egui::TextEdit::singleline(&mut self.pairing_server_url)
                        .hint_text("Paste URL")
                        .desired_width(f32::INFINITY),
                );
                label(token, "Token");
                token.add(
                    egui::TextEdit::singleline(&mut self.enrollment_token)
                        .password(true)
                        .hint_text("Paste token")
                        .desired_width(f32::INFINITY),
                );
            });
            label(ui, "Computer name");
            ui.add(
                egui::TextEdit::singleline(&mut self.config.device_name)
                    .char_limit(80)
                    .hint_text("My PC")
                    .desired_width(240.0),
            );
            label(ui, "Pairing lifetime");
            ui.horizontal(|ui| {
                ui.add(
                    egui::DragValue::new(&mut self.config.pairing_lifetime.value)
                        .range(1..=u32::MAX)
                        .speed(1),
                );
                use gameroom::pairing::LifetimeUnit::*;
                let unit = &mut self.config.pairing_lifetime.unit;
                egui::ComboBox::from_id_salt("pairing_lifetime_unit")
                    .width(110.0)
                    .selected_text(format!("{unit:?}"))
                    .show_ui(ui, |ui| {
                        for value in [Minutes, Hours, Days, Weeks, Months, Years] {
                            ui.selectable_value(unit, value, format!("{value:?}"));
                        }
                    });
            });
            self.config.pairing_lifetime.clamp();
        });
        ui.horizontal_wrapped(|ui| {
            let enrollment_token = self.enrollment_token.trim();
            let has_token = !enrollment_token.is_empty();
            let has_name = !self.config.device_name.trim().is_empty();
            if ui
                .add_enabled(
                    editable
                        && has_token
                        && has_name
                        && !self.pairing_server_url.trim().is_empty(),
                    self.appearance.primary(if self.editing_server.is_some() {
                        "Pair again"
                    } else {
                        "Pair"
                    }),
                )
                .clicked()
            {
                self.notice.clear();
                let mut config = self.config.clone();
                config.remember_server();
                config.server = self.pairing_server_url.trim().into();
                if let Some(origin) = &self.editing_server
                    && url::Url::parse(&config.server)
                        .ok()
                        .map(|url| url.origin().ascii_serialization())
                        .as_deref()
                        != Some(origin.as_str())
                {
                    config.remove_server(origin);
                    config.server = self.pairing_server_url.trim().into();
                }
                config.certificate = self.pairing_certificate.clone();
                config.identity = None;
                config.device_token.clear();
                config.device_id.clear();
                config.enrollment_origin = None;
                self.enrolling = self.send(Command::Enroll {
                    config,
                    enrollment_token: enrollment_token.into(),
                });
            }
            if self.enrolling {
                ui.spinner();
            }
            if editable && !self.config.servers.is_empty() && ui.button("Cancel").clicked() {
                self.adding_server = false;
                self.editing_server = None;
                self.enrollment_token.clear();
            }
            ui.label(RichText::new("Get a pairing token with /gameroom in Discord.").weak());
        });
    }

    fn valid_announcement_selection(
        &self,
        mut selection: AnnouncementSelection,
    ) -> Option<AnnouncementSelection> {
        let guild = self
            .announcement_guilds
            .iter()
            .find(|guild| guild.id == selection.guild_id)?;
        selection.channel_id = selection
            .channel_id
            .filter(|id| guild.channels.iter().any(|channel| channel.id == *id));
        Some(selection)
    }

    fn remember_announcement_selection(&mut self, selection: AnnouncementSelection) {
        self.announcement_channels.insert(
            (self.config.server.clone(), selection.guild_id.clone()),
            selection.channel_id.clone(),
        );
        if self.config.announcement_selection.as_ref() != Some(&selection) {
            self.config.announcement_selection = Some(selection);
            self.sync();
        }
    }

    fn request_announcement_selection(&mut self, selection: AnnouncementSelection) {
        if self.send(Command::SetAnnouncementChannel(selection.destination())) {
            self.announcement_pending = Some(selection);
            self.announcement_loading = true;
        }
    }

    fn announcement_result(&mut self, state: &serde_json::Value) {
        if !self.connected || !self.discord_enabled {
            return;
        }
        self.announcement_loading = false;
        let pending = self.announcement_pending.take();
        if state["ok"] == false {
            self.announcement_guild = self
                .config
                .announcement_selection
                .as_ref()
                .map(|selection| selection.guild_id.clone())
                .unwrap_or_default();
            self.notice = state["message"]
                .as_str()
                .or_else(|| state["error"].as_str())
                .unwrap_or("Could not update Discord announcement settings")
                .into();
            return;
        }
        if let Some(guilds) = state.get("guilds") {
            match serde_json::from_value(guilds.clone()) {
                Ok(guilds) => self.announcement_guilds = guilds,
                Err(_) => {
                    self.notice = "Server: Invalid announcement channel list".into();
                    return;
                }
            }
        }
        self.announcement_destination = serde_json::from_value(state["destination"].clone())
            .ok()
            .flatten();
        let server_selection =
            self.announcement_destination
                .as_ref()
                .map(|destination| AnnouncementSelection {
                    guild_id: destination.guild_id.clone(),
                    channel_id: Some(destination.channel_id.clone()),
                });
        let selection = if state["action"] == "list_announcement_channels" {
            self.config
                .announcement_selection
                .clone()
                .and_then(|selection| self.valid_announcement_selection(selection))
                .or_else(|| {
                    server_selection
                        .and_then(|selection| self.valid_announcement_selection(selection))
                })
        } else {
            server_selection
                .or_else(|| {
                    pending.map(|selection| AnnouncementSelection {
                        channel_id: None,
                        ..selection
                    })
                })
                .or_else(|| {
                    (!self.announcement_guild.is_empty()).then(|| AnnouncementSelection {
                        guild_id: self.announcement_guild.clone(),
                        channel_id: None,
                    })
                })
                .and_then(|selection| self.valid_announcement_selection(selection))
        };
        self.announcement_guild = selection
            .as_ref()
            .map(|selection| selection.guild_id.clone())
            .unwrap_or_default();
        if let Some(selection) = selection {
            if selection.destination() != self.announcement_destination {
                self.request_announcement_selection(selection);
            } else {
                self.remember_announcement_selection(selection);
            }
        } else if self.config.announcement_selection.take().is_some() {
            self.sync();
        }
    }

    fn announcement_settings(&mut self, ui: &mut egui::Ui) {
        let previous_guild = self.announcement_guild.clone();
        let previous_selection =
            self.announcement_pending
                .clone()
                .unwrap_or_else(|| AnnouncementSelection {
                    guild_id: previous_guild.clone(),
                    channel_id: self
                        .announcement_destination
                        .as_ref()
                        .filter(|destination| destination.guild_id == previous_guild)
                        .map(|destination| destination.channel_id.clone()),
                });
        let mut selected = previous_selection.destination();
        ui.add_enabled_ui(!self.announcement_loading, |ui| {
            ui.columns_const(|[server, channel]| {
                label(server, "Discord server");
                let name = self
                    .announcement_guilds
                    .iter()
                    .find(|g| g.id == self.announcement_guild)
                    .map_or("Choose server", |g| g.name.as_str());
                egui::ComboBox::from_id_salt("announcement_guild")
                    .width(server.available_width())
                    .selected_text(name)
                    .show_ui(server, |ui| {
                        for guild in &self.announcement_guilds {
                            ui.selectable_value(
                                &mut self.announcement_guild,
                                guild.id.clone(),
                                &guild.name,
                            );
                        }
                        ui.separator();
                        if ui.selectable_label(false, "Refresh channels").clicked() {
                            self.announcement_loading = true;
                            self.send(Command::ListAnnouncementChannels);
                        }
                    });
                if self.announcement_guild != previous_guild {
                    selected = self
                        .valid_announcement_selection(AnnouncementSelection {
                            guild_id: self.announcement_guild.clone(),
                            channel_id: self
                                .announcement_channels
                                .get(&(self.config.server.clone(), self.announcement_guild.clone()))
                                .cloned()
                                .flatten(),
                        })
                        .and_then(|selection| selection.destination());
                }
                label(channel, "Announcement Channel");
                let name = selected
                    .as_ref()
                    .and_then(|d| self.announcement_guilds.iter().find(|g| g.id == d.guild_id))
                    .and_then(|g| {
                        g.channels
                            .iter()
                            .find(|c| selected.as_ref().is_some_and(|d| d.channel_id == c.id))
                    })
                    .map_or("None".into(), |c| format!("#{}", c.name));
                egui::ComboBox::from_id_salt("announcement_channel")
                    .width(channel.available_width())
                    .selected_text(name)
                    .show_ui(channel, |ui| {
                        ui.selectable_value(&mut selected, None, "None");
                        if let Some(guild) = self
                            .announcement_guilds
                            .iter()
                            .find(|g| g.id == self.announcement_guild)
                        {
                            for item in &guild.channels {
                                ui.selectable_value(
                                    &mut selected,
                                    Some(gameroom::model::AnnouncementDestination {
                                        guild_id: guild.id.clone(),
                                        channel_id: item.id.clone(),
                                    }),
                                    format!("#{}", item.name),
                                );
                            }
                        }
                    });
            });
        });
        let selection = AnnouncementSelection {
            guild_id: self.announcement_guild.clone(),
            channel_id: selected
                .as_ref()
                .map(|destination| destination.channel_id.clone()),
        };
        if selection != previous_selection {
            if selected != self.announcement_destination {
                self.request_announcement_selection(selection);
            } else {
                self.remember_announcement_selection(selection);
            }
        }
        if self.announcement_loading {
            ui.spinner();
        }
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Appearance");
        let previous = self.config.theme;
        label(ui, "Theme");
        let selected = theme::CHOICES
            .iter()
            .find(|(value, _)| *value == previous)
            .map_or("System", |(_, name)| *name);
        egui::ComboBox::from_id_salt("theme")
            .selected_text(selected)
            .show_ui(ui, |ui| {
                for (value, name) in theme::CHOICES {
                    ui.selectable_value(&mut self.config.theme, value, name);
                }
            });
        if self.config.theme != previous {
            self.appearance.update(ui.ctx(), self.config.theme);
        }
        ui.separator();
        ui.heading("Relay");
        if let Some(identity) = &self.config.identity {
            if let Ok(expiration) = openssl::asn1::Asn1Time::from_unix(identity.expires_at) {
                ui.label(format!("Pairing expires {}", expiration.as_ref()));
            }
        }
        egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
            ui.add_enabled_ui(
                self.connection_state == ConnectionState::Disconnected && !self.enrolling,
                |ui| {
                    field(
                        ui,
                        "Trusted CA certificate (.pem)",
                        if self.adding_server {
                            &mut self.pairing_certificate
                        } else {
                            &mut self.config.certificate
                        },
                        "Certificate path",
                    );
                },
            );
            if self.config.enrolled_for_selected_server() {
                label(ui, "Device ID");
                ui.monospace(&self.config.device_id);
            }
        });
    }

    fn diagnostics(&self, ui: &mut egui::Ui) {
        section_heading(
            ui,
            "Activity",
            &format!("Version {VERSION}"),
            ui.visuals().weak_text_color(),
        );
        if self.logs.is_empty() {
            ui.label(RichText::new("No events").weak());
        } else {
            if ui.button("Copy diagnostics").clicked() {
                ui.ctx()
                    .copy_text(self.logs.iter().cloned().collect::<Vec<_>>().join("\n"));
            }
            for line in &self.logs {
                ui.label(RichText::new(line).monospace().weak());
            }
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui, current_display: impl Fn() -> Option<DisplayMode>) {
        if std::mem::take(&mut self.seed_display_settings)
            && let Some(mode) = current_display()
        {
            mode.apply(&mut self.config.settings);
        }
        let frame = egui::Frame::central_panel(ui.style()).inner_margin(WINDOW_MARGIN);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            self.header(ui);
            let mut expanded = self.show_attendees;
            egui::Panel::right("attendee_drawer")
                .default_size(200.0)
                .size_range(140.0..=240.0)
                .resizable(false)
                .frame(
                    egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin {
                        left: 16,
                        right: 0,
                        top: 0,
                        bottom: 0,
                    }),
                )
                .show_collapsible(ui, &mut expanded, |ui| self.attendee_list(ui));
            self.show_attendees = expanded;
            egui::Frame::NONE
                .inner_margin(egui::Margin {
                    left: 0,
                    right: if expanded { 12 } else { 0 },
                    top: 0,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(self.tab as u8)
                        .auto_shrink([false, false])
                        .min_scrolled_height(0.0)
                        .stick_to_bottom(self.tab == Tab::Diagnostics)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            match self.tab {
                                Tab::Stream => self.stream(ui),
                                Tab::Capture => self.capture(ui, &current_display),
                                Tab::Settings => self.settings(ui),
                                Tab::Diagnostics => self.diagnostics(ui),
                            }
                            if !self.notice.is_empty() {
                                ui.separator();
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(&self.notice)
                                            .color(ui.visuals().warn_fg_color),
                                    );
                                    if ui.small_button("Dismiss").clicked() {
                                        self.notice.clear();
                                    }
                                });
                            }
                        });
                });
        });
        self.application_dialog(ui.ctx());
    }
}

impl eframe::App for Gameroom {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.poll();
        self.appearance.update(ui.ctx(), self.config.theme);
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        self.draw(ui, || {
            let window = frame.winit_window()?;
            let monitor = window
                .current_monitor()
                .or_else(|| window.primary_monitor())?;
            let size = monitor.size();
            Some(DisplayMode {
                width: size.width,
                height: size.height,
                refresh_millihertz: monitor.refresh_rate_millihertz(),
            })
        });
        if let Some(frames) = &mut self.smoke_frames {
            *frames += 1;
            if *frames == 10 {
                let result = (|| -> std::io::Result<()> {
                    std::fs::create_dir_all(gameroom::model::directory())?;
                    std::fs::write(
                        gameroom::model::directory().join("ui-smoke-test.json"),
                        br#"{"ok":true,"application":"Gameroom","rendered_frames":10}"#,
                    )
                })();
                if let Err(error) = result {
                    eprintln!("UI smoke test output failed: {error}");
                }
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Err(error) = self.config.save() {
            eprintln!("Could not save Gameroom configuration: {error}");
        }
        self.send(Command::Disconnect);
    }
}

fn label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).weak());
}

fn field(ui: &mut egui::Ui, title: &str, value: &mut String, hint: &str) {
    label(ui, title);
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(300.0),
    );
}

fn section_heading(ui: &mut egui::Ui, title: &str, status: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.heading(title);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(status).color(color).strong());
        });
    });
}

fn codec_name(codec: &str) -> &str {
    match codec {
        "av1" => "AV1",
        "hevc" => "HEVC",
        "h264" => "H.264",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> (Gameroom, Sender<Event>) {
        let (commands, _) = std::sync::mpsc::channel();
        let (events, receive) = std::sync::mpsc::channel();
        (
            Gameroom::with_channels(Config::default(), commands, receive),
            events,
        )
    }

    fn stream_frame(
        ctx: &egui::Context,
        client: &mut Gameroom,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(900.0, 640.0),
                )),
                events,
                ..Default::default()
            },
            |ui| client.draw(ui, || None),
        );
        output.textures_delta.clear();
        output
    }

    fn text_position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
        output
            .shapes
            .iter()
            .rev()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {label:?} in Stream"))
    }

    fn click(ctx: &egui::Context, client: &mut Gameroom, label: &str) -> egui::FullOutput {
        let pos = text_position(&stream_frame(ctx, client, vec![]), label);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        stream_frame(
            ctx,
            client,
            vec![egui::Event::PointerMoved(pos), button(true)],
        );
        stream_frame(ctx, client, vec![button(false)])
    }

    #[test]
    fn new_capture_settings_use_display_mode_once_and_saved_settings_stay_selected() {
        let ctx = egui::Context::default();
        let (mut client, _) = client();
        let refresh = |client: &mut Gameroom, width, height, refresh_millihertz| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                client.draw(ui, || {
                    Some(DisplayMode {
                        width,
                        height,
                        refresh_millihertz,
                    })
                });
            });
            output.textures_delta.clear();
        };
        client.seed_display_settings = true;
        refresh(&mut client, 2560, 1600, Some(119_980));
        let actual = &client.config.settings;
        assert_eq!((actual.width, actual.height, actual.fps), (2560, 1600, 120));

        let saved = Settings {
            width: 1280,
            height: 720,
            fps: 30,
            ..Settings::default()
        };
        client.config.settings = saved.clone();
        refresh(&mut client, 3840, 2400, Some(60_000));
        assert_eq!(client.config.settings, saved);
    }

    #[test]
    fn generate_keeps_the_saved_password_in_the_editor_and_available_to_copy() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, receive_commands) = std::sync::mpsc::channel();
        let (_events, receive_events) = std::sync::mpsc::channel();
        let mut client = Gameroom::with_channels(Config::default(), commands, receive_events);
        assert_eq!(client.config.stream_password.len(), 32);
        click(&ctx, &mut client, "Change");
        click(&ctx, &mut client, "Generate");
        assert_eq!(client.config.stream_password.len(), 32);
        assert_eq!(
            client.password_draft.as_deref(),
            Some(client.config.stream_password.as_str())
        );
        assert!(!client.show_stream_password);
        let Command::Sync(config) = receive_commands.try_recv().unwrap() else {
            panic!("Generated password must be saved and synced");
        };
        assert_eq!(config.stream_password, client.config.stream_password);
        let output = click(&ctx, &mut client, "Copy password");
        assert!(
            output
                .platform_output
                .commands
                .contains(&egui::OutputCommand::CopyText(config.stream_password))
        );
        click(&ctx, &mut client, "Done");
        assert!(client.password_draft.is_none());
    }

    #[test]
    fn connect_reenrolls_at_the_same_url_and_uses_the_new_credentials() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, receive_commands) = std::sync::mpsc::channel();
        let (events, receive_events) = std::sync::mpsc::channel();
        let config = Config {
            device_id: "old-device".into(),
            device_token: "old-credential".into(),
            enrollment_origin: Some(Config::default().server),
            ..Config::default()
        };
        let mut client = Gameroom::with_channels(config, commands, receive_events);
        assert!(client.config.enrolled_for_selected_server());
        click(&ctx, &mut client, "https://localhost:18443");
        click(&ctx, &mut client, "Edit / re-pair");
        assert!(matches!(
            receive_commands.try_recv().unwrap(),
            Command::Disconnect
        ));
        assert_eq!(client.pairing_server_url, "https://localhost:18443");
        let output = stream_frame(&ctx, &mut client, vec![]);
        let server = text_position(&output, "Server URL");
        let token = text_position(&output, "Token");
        assert_eq!(server.y, token.y);
        assert!(server.x < token.x);

        click(&ctx, &mut client, "Paste token");
        stream_frame(
            &ctx,
            &mut client,
            vec![egui::Event::Paste(" new-token ".into())],
        );
        click(&ctx, &mut client, "Pair again");
        let Command::Enroll {
            mut config,
            enrollment_token,
        } = receive_commands.try_recv().unwrap()
        else {
            panic!("Enrollment must be available for a previously enrolled server");
        };
        assert_eq!(enrollment_token, "new-token");

        assert!(client.generate_password());
        assert!(receive_commands.try_recv().is_err());
        config.device_id = "new-device".into();
        config.device_token = "new-credential".into();
        config.enrollment_origin = Some(config.server.clone());
        events.send(Event::Config(config)).unwrap();
        client.poll();
        assert!(client.enrollment_token.is_empty());
        let Command::Sync(config) = receive_commands.try_recv().unwrap() else {
            panic!("Changes made during enrollment must sync after enrollment finishes");
        };
        assert_eq!(config.device_token, "new-credential");
        assert_eq!(config.stream_password, client.config.stream_password);
        assert_eq!(config.stream_password.len(), 32);

        let Command::Connect(config) = receive_commands.try_recv().unwrap() else {
            panic!("Connection must start as soon as enrollment succeeds");
        };
        assert_eq!(config.device_id, "new-device");
        assert_eq!(config.device_token, "new-credential");
        assert_eq!(client.connection_state, ConnectionState::Connecting);
        assert_eq!(client.config.servers.len(), 1);
        assert_eq!(client.config.servers[0].device_token, "new-credential");
    }

    #[test]
    fn deleting_server_entries_forgets_credentials_and_ignores_stale_pairing_errors() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let mut config = Config {
            server: "https://first.test".into(),
            enrollment_origin: Some("https://first.test".into()),
            device_id: "first".into(),
            device_token: "first-secret".into(),
            ..Config::default()
        };
        config.remember_server();
        config.server = "https://second.test".into();
        config.enrollment_origin = Some(config.server.clone());
        config.device_id = "second".into();
        config.device_token = "second-secret".into();
        config.select_server("https://first.test").unwrap();
        let mut client = Gameroom::with_channels(config, commands, receiver);
        click(&ctx, &mut client, "https://first.test");
        click(&ctx, &mut client, "Delete server");
        assert!(!client.config.has_credentials());
        assert_eq!(client.config.servers.len(), 1);
        assert!(matches!(requests.try_recv().unwrap(), Command::Disconnect));
        assert!(
            matches!(requests.try_recv().unwrap(), Command::Sync(config) if !config.has_credentials())
        );
        events
            .send(Event::PairingRequired {
                origin: "https://first.test".into(),
                message: "Old failure".into(),
            })
            .unwrap();
        client.poll();
        assert!(!client.adding_server);
        click(&ctx, &mut client, "Select server");
        click(&ctx, &mut client, "https://second.test");
        assert!(matches!(requests.try_recv().unwrap(), Command::Disconnect));
        assert!(
            matches!(requests.try_recv().unwrap(), Command::Connect(config) if config.device_id == "second")
        );
        click(&ctx, &mut client, "https://second.test");
        click(&ctx, &mut client, "Delete server");
        assert!(client.config.servers.is_empty());
        assert!(client.adding_server);
        assert!(!client.config.has_credentials());
        assert!(client.pairing_server_url.is_empty());
    }

    #[test]
    fn editing_server_url_replaces_the_old_entry_only_after_pairing_succeeds() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let config = Config {
            server: "https://old.test".into(),
            enrollment_origin: Some("https://old.test".into()),
            device_id: "old".into(),
            device_token: "old-secret".into(),
            ..Config::default()
        };
        let mut client = Gameroom::with_channels(config, commands, receiver);
        click(&ctx, &mut client, "https://old.test");
        click(&ctx, &mut client, "Edit / re-pair");
        assert!(matches!(requests.try_recv().unwrap(), Command::Disconnect));
        client.pairing_server_url = "https://new.test".into();
        client.enrollment_token = "new-token".into();
        click(&ctx, &mut client, "Pair again");
        let Command::Enroll { mut config, .. } = requests.try_recv().unwrap() else {
            panic!("Expected enrollment")
        };
        assert!(config.servers.is_empty());
        assert_eq!(client.config.servers[0].origin, "https://old.test");
        events
            .send(Event::Log("Registration: Invalid token".into()))
            .unwrap();
        client.poll();
        assert_eq!(client.config.device_token, "old-secret");
        assert_eq!(client.pairing_server_url, "https://new.test");
        click(&ctx, &mut client, "Pair again");
        assert!(matches!(
            requests.try_recv().unwrap(),
            Command::Enroll { .. }
        ));
        config.device_id = "new".into();
        config.device_token = "new-secret".into();
        config.enrollment_origin = Some(config.server.clone());
        events.send(Event::Config(config)).unwrap();
        client.poll();
        assert_eq!(client.config.servers.len(), 1);
        assert_eq!(client.config.servers[0].origin, "https://new.test");
        assert_eq!(client.config.device_token, "new-secret");
    }

    #[test]
    fn rejected_pairing_opens_prefilled_editor_and_keeps_retry_input() {
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let config = Config {
            server: "https://watch.test".into(),
            enrollment_origin: Some("https://watch.test".into()),
            device_id: "old".into(),
            device_token: "old-secret".into(),
            ..Config::default()
        };
        let mut client = Gameroom::with_channels(config, commands, receiver);
        events
            .send(Event::PairingRequired {
                origin: "https://watch.test".into(),
                message: "Pairing revoked. Run /gameroom and pair again.".into(),
            })
            .unwrap();
        client.poll();
        assert!(client.adding_server);
        assert_eq!(client.pairing_server_url, "https://watch.test");
        assert_eq!(client.editing_server.as_deref(), Some("https://watch.test"));
        assert!(client.notice.contains("Pairing revoked"));
        assert!(matches!(requests.try_recv().unwrap(), Command::Disconnect));
        client.enrollment_token = "fresh-token".into();
        events
            .send(Event::PairingRequired {
                origin: "https://watch.test".into(),
                message: "Pairing revoked".into(),
            })
            .unwrap();
        client.poll();
        assert_eq!(client.enrollment_token, "fresh-token");
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn connect_with_a_token_enrolls_a_new_presenter_and_allows_retry() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, receive_commands) = std::sync::mpsc::channel();
        let (events, receive_events) = std::sync::mpsc::channel();
        let config = Config {
            server: "https://watch.test".into(),
            device_name: "Test presenter".into(),
            ..Config::default()
        };
        let mut client = Gameroom::with_channels(config, commands, receive_events);
        assert!(!client.config.enrolled_for_selected_server());
        client.enrollment_token = "first-token".into();
        client.pairing_server_url = "https://watch.test".into();
        click(&ctx, &mut client, "Pair");
        let Command::Enroll {
            enrollment_token, ..
        } = receive_commands.try_recv().unwrap()
        else {
            panic!("A new presenter must enroll on Connect");
        };
        assert_eq!(enrollment_token, "first-token");
        events
            .send(Event::Log("Registration: Invalid token".into()))
            .unwrap();
        client.poll();
        assert_eq!(client.enrollment_token, "first-token");
        assert_eq!(client.connection_state, ConnectionState::Disconnected);
        assert!(receive_commands.try_recv().is_err());

        client.enrollment_token = "fresh-token".into();
        click(&ctx, &mut client, "Pair");
        let Command::Enroll {
            mut config,
            enrollment_token,
        } = receive_commands.try_recv().unwrap()
        else {
            panic!("Connect must allow another attempt after an enrollment failure");
        };
        assert_eq!(enrollment_token, "fresh-token");
        config.device_id = "new-device".into();
        config.device_token = "new-credential".into();
        config.enrollment_origin = Some(config.server.clone());
        events.send(Event::Config(config)).unwrap();
        client.poll();
        let Command::Connect(config) = receive_commands.try_recv().unwrap() else {
            panic!("Successful enrollment must open the connection");
        };
        assert_eq!(config.server, "https://watch.test");
        assert_eq!(config.device_name, "Test presenter");
        assert!(config.enrolled_for_selected_server());
    }

    #[test]
    fn successful_pairing_replaces_pin_instructions_without_connecting_the_relay() {
        let (commands, _requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let mut client = Gameroom::with_channels(Config::default(), commands, receiver);
        client.config.settings.host = "gaming-pc".into();
        client.sunshine_pairing_pending = Some("gaming-pc".into());
        events.send(Event::Pin("1234".into())).unwrap();
        client.poll();
        assert!(client.notice.contains("1234"));
        events
            .send(Event::Status("Sunshine paired".into()))
            .unwrap();
        events
            .send(Event::Paired(client.config.settings.host.clone()))
            .unwrap();
        client.poll();
        assert!(client.notice.is_empty());
        assert_eq!(
            client.paired_host.as_deref(),
            Some(client.config.settings.host.as_str())
        );
        assert!(!client.connected);
    }

    #[test]
    fn recognizing_saved_pairing_keeps_enrollment_errors_visible() {
        let (commands, _requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let mut client = Gameroom::with_channels(Config::default(), commands, receiver);
        client.config.settings.host = "gaming-pc".into();
        client.config.remember_sunshine_host("gaming-pc");
        client.notice = "Registration: Enrollment failed".into();
        events
            .send(Event::Paired(client.config.settings.host.clone()))
            .unwrap();
        client.poll();
        assert_eq!(client.notice, "Registration: Enrollment failed");
    }

    #[test]
    fn pairing_completion_for_another_host_does_not_clear_current_notices() {
        let (mut client, events) = client();
        client.notice = "Current host needs attention".into();
        events.send(Event::Paired("other-host".into())).unwrap();
        client.poll();
        assert_eq!(client.notice, "Current host needs attention");
        assert_ne!(
            client.paired_host.as_deref(),
            Some(client.config.settings.host.as_str())
        );
    }

    #[test]
    fn editing_capture_does_not_replace_active_settings_or_clear_the_link() {
        let (mut client, events) = client();
        let active = client.config.settings.clone();
        events.send(Event::ActiveSettings(active.clone())).unwrap();
        events
            .send(Event::State(serde_json::json!({
                "status": "live",
                "watch_url": "https://example.test/r/demo",
            })))
            .unwrap();
        client.poll();
        client.config.settings.fps = 60;
        events.send(Event::ActiveSettings(active.clone())).unwrap();
        events
            .send(Event::State(serde_json::json!({"status": "connected"})))
            .unwrap();
        client.poll();
        assert!(client.live);
        assert_eq!(client.active_settings, Some(active));
        assert_eq!(client.config.settings.fps, 60);
        assert_eq!(client.watch_url, "https://example.test/r/demo");
    }

    #[test]
    fn announcement_picker_uses_server_ids_and_saves_explicit_none() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let mut client = Gameroom::with_channels(Config::default(), commands, receiver);
        client.tab = Tab::Stream;
        client.adding_server = false;
        events
            .send(Event::Connection(ConnectionState::Connected))
            .unwrap();
        events
            .send(Event::State(
                serde_json::json!({"type":"connected","discord_enabled":true}),
            ))
            .unwrap();
        events.send(Event::State(serde_json::json!({"type":"result","ok":true,"action":"list_announcement_channels","guilds":[{"id":"guild-id","name":"Our server","channels":[{"id":"channel-id","name":"games"}]}],"destination":{"guild_id":"guild-id","channel_id":"channel-id"}}))).unwrap();
        client.poll();
        assert!(matches!(
            requests.try_recv().unwrap(),
            Command::ListAnnouncementChannels
        ));
        assert!(matches!(requests.try_recv().unwrap(), Command::Sync(_)));
        let output = stream_frame(&ctx, &mut client, vec![]);
        text_position(&output, "Our server");
        text_position(&output, "#games");
        click(&ctx, &mut client, "#games");
        click(&ctx, &mut client, "None");
        assert!(matches!(
            requests.try_recv().unwrap(),
            Command::SetAnnouncementChannel(None)
        ));
        events.send(Event::State(serde_json::json!({"type":"result","ok":true,"action":"set_announcement_channel","destination":null}))).unwrap();
        client.poll();
        assert!(client.announcement_destination.is_none());
        events
            .send(Event::Connection(ConnectionState::Disconnected))
            .unwrap();
        client.poll();
        assert!(client.announcement_guilds.is_empty());
    }

    #[test]
    fn discord_channels_restore_per_guild_in_memory_and_only_the_last_pair_survives_restart() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let mut client = Gameroom::with_channels(Config::default(), commands, receiver);
        client.connected = true;
        client.discord_enabled = true;
        client.adding_server = false;
        let guilds = serde_json::json!([
            {"id":"a","name":"Server A","channels":[{"id":"123","name":"123"}]},
            {"id":"b","name":"Server B","channels":[{"id":"321","name":"321"}]}
        ]);
        let reply = |client: &mut Gameroom, destination: serde_json::Value| {
            events.send(Event::State(serde_json::json!({"type":"result","ok":true,"action":"set_announcement_channel","destination":destination}))).unwrap();
            client.poll();
        };
        events.send(Event::State(serde_json::json!({"type":"result","ok":true,"action":"list_announcement_channels","guilds":guilds,"destination":{"guild_id":"a","channel_id":"123"}}))).unwrap();
        client.poll();
        assert!(matches!(requests.try_recv().unwrap(), Command::Sync(_)));
        click(&ctx, &mut client, "Server A");
        click(&ctx, &mut client, "Server B");
        assert!(matches!(
            requests.try_recv().unwrap(),
            Command::SetAnnouncementChannel(None)
        ));
        reply(&mut client, serde_json::Value::Null);
        assert!(matches!(requests.try_recv().unwrap(), Command::Sync(_)));
        click(&ctx, &mut client, "None");
        click(&ctx, &mut client, "#321");
        assert!(
            matches!(requests.try_recv().unwrap(), Command::SetAnnouncementChannel(Some(destination)) if destination.guild_id == "b" && destination.channel_id == "321")
        );
        reply(
            &mut client,
            serde_json::json!({"guild_id":"b","channel_id":"321"}),
        );
        assert!(matches!(requests.try_recv().unwrap(), Command::Sync(_)));
        click(&ctx, &mut client, "Server B");
        click(&ctx, &mut client, "Server A");
        assert!(
            matches!(requests.try_recv().unwrap(), Command::SetAnnouncementChannel(Some(destination)) if destination.guild_id == "a" && destination.channel_id == "123")
        );
        let output = stream_frame(&ctx, &mut client, vec![]);
        text_position(&output, "#123");
        assert!(
            requests.try_recv().is_err(),
            "A pending restore must not send duplicate requests"
        );
        reply(
            &mut client,
            serde_json::json!({"guild_id":"a","channel_id":"123"}),
        );
        assert!(matches!(requests.try_recv().unwrap(), Command::Sync(_)));
        assert_eq!(client.announcement_channels.len(), 2);

        // A server-side rejection must retain the last confirmed choice.
        click(&ctx, &mut client, "Server A");
        click(&ctx, &mut client, "Server B");
        assert!(
            matches!(requests.try_recv().unwrap(), Command::SetAnnouncementChannel(Some(destination)) if destination.guild_id == "b" && destination.channel_id == "321")
        );
        events.send(Event::State(serde_json::json!({"type":"result","ok":false,"action":"set_announcement_channel","error":"Channel unavailable"}))).unwrap();
        client.poll();
        assert_eq!(client.announcement_guild, "a");
        assert_eq!(
            client
                .config
                .announcement_selection
                .as_ref()
                .unwrap()
                .channel_id
                .as_deref(),
            Some("123")
        );
        assert!(requests.try_recv().is_err());

        // Restart through the actual serialized configuration, with no session history.
        let config: Config =
            serde_json::from_slice(&serde_json::to_vec(&client.config).unwrap()).unwrap();
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let mut restarted = Gameroom::with_channels(config, commands, receiver);
        restarted.connected = true;
        restarted.discord_enabled = true;
        restarted.adding_server = false;
        assert!(restarted.announcement_channels.is_empty());
        events.send(Event::State(serde_json::json!({"type":"result","ok":true,"action":"list_announcement_channels","guilds":guilds,"destination":null}))).unwrap();
        restarted.poll();
        assert_eq!(restarted.announcement_guild, "a");
        assert!(
            matches!(requests.try_recv().unwrap(), Command::SetAnnouncementChannel(Some(destination)) if destination.guild_id == "a" && destination.channel_id == "123")
        );
        events.send(Event::State(serde_json::json!({"type":"result","ok":true,"action":"set_announcement_channel","destination":{"guild_id":"a","channel_id":"123"}}))).unwrap();
        restarted.poll();
        assert!(requests.try_recv().is_err());
        click(&ctx, &mut restarted, "Server A");
        click(&ctx, &mut restarted, "Server B");
        assert!(
            matches!(
                requests.try_recv().unwrap(),
                Command::SetAnnouncementChannel(None)
            ),
            "Server B's channel history must remain memory-only"
        );
        events.send(Event::State(serde_json::json!({"type":"result","ok":true,"action":"set_announcement_channel","destination":null}))).unwrap();
        restarted.poll();
        assert_eq!(
            restarted.config.announcement_selection,
            Some(AnnouncementSelection {
                guild_id: "b".into(),
                channel_id: None
            })
        );
    }

    #[test]
    fn discord_restore_validates_channels_and_retains_the_guild_when_none_is_selected() {
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let config = Config {
            announcement_selection: Some(AnnouncementSelection {
                guild_id: "a".into(),
                channel_id: Some("removed".into()),
            }),
            ..Config::default()
        };
        let mut client = Gameroom::with_channels(config, commands, receiver);
        client.connected = true;
        client.discord_enabled = true;
        events.send(Event::State(serde_json::json!({"type":"result","ok":true,"action":"list_announcement_channels","guilds":[{"id":"a","name":"Server A","channels":[]}],"destination":null}))).unwrap();
        client.poll();
        assert_eq!(client.announcement_guild, "a");
        assert!(client.announcement_destination.is_none());
        assert_eq!(
            client.config.announcement_selection,
            Some(AnnouncementSelection {
                guild_id: "a".into(),
                channel_id: None
            })
        );
        assert!(matches!(requests.try_recv().unwrap(), Command::Sync(_)));
        assert!(requests.try_recv().is_err());
        // A refresh/reconnect with None must preserve the selected Discord server.
        events.send(Event::State(serde_json::json!({"type":"result","ok":true,"action":"list_announcement_channels","guilds":[{"id":"a","name":"Server A","channels":[]}],"destination":null}))).unwrap();
        client.poll();
        assert_eq!(client.announcement_guild, "a");
        assert!(requests.try_recv().is_err());
        // Losing access to the whole guild clears the unusable preference.
        events.send(Event::State(serde_json::json!({"type":"result","ok":true,"action":"list_announcement_channels","guilds":[],"destination":null}))).unwrap();
        client.poll();
        assert!(client.announcement_guild.is_empty());
        assert!(client.config.announcement_selection.is_none());
        assert!(matches!(requests.try_recv().unwrap(), Command::Sync(_)));
    }

    #[test]
    fn discord_identity_supports_older_servers_and_explicit_disable_takes_precedence() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let mut client = Gameroom::with_channels(Config::default(), commands, receiver);
        client.adding_server = false;
        events
            .send(Event::Connection(ConnectionState::Connected))
            .unwrap();
        events
            .send(Event::State(
                serde_json::json!({"type":"connected","name_locked":true,"name":"discord_user"}),
            ))
            .unwrap();
        client.poll();
        assert!(client.discord_enabled);
        assert_eq!(client.managed_name.as_deref(), Some("discord_user"));
        assert!(matches!(
            requests.try_recv().unwrap(),
            Command::ListAnnouncementChannels
        ));
        let output = stream_frame(&ctx, &mut client, vec![]);
        text_position(&output, "Announcement Channel");
        events.send(Event::State(serde_json::json!({"type":"connected","name_locked":true,"name":"discord_user","discord_enabled":false}))).unwrap();
        client.poll();
        assert!(!client.discord_enabled);
        assert!(requests.try_recv().is_err());
        let output = stream_frame(&ctx, &mut client, vec![]);
        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Announcement Channel")));
    }

    #[test]
    fn discord_controls_require_server_capability_and_live_only_beneath_stream_server_selection() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let mut client = Gameroom::with_channels(Config::default(), commands, receiver);
        client.adding_server = false;
        let has_discord = |output: &egui::FullOutput| {
            output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Announcement Channel"))
        };
        events
            .send(Event::Connection(ConnectionState::Connected))
            .unwrap();
        events
            .send(Event::State(serde_json::json!({"type":"connected"})))
            .unwrap();
        client.poll();
        assert!(requests.try_recv().is_err());
        assert!(!has_discord(&stream_frame(&ctx, &mut client, vec![])));
        events
            .send(Event::State(
                serde_json::json!({"type":"connected","discord_enabled":false}),
            ))
            .unwrap();
        client.poll();
        assert!(requests.try_recv().is_err());
        assert!(!has_discord(&stream_frame(&ctx, &mut client, vec![])));
        events
            .send(Event::State(
                serde_json::json!({"type":"connected","discord_enabled":true}),
            ))
            .unwrap();
        client.poll();
        assert!(matches!(
            requests.try_recv().unwrap(),
            Command::ListAnnouncementChannels
        ));
        let output = stream_frame(&ctx, &mut client, vec![]);
        assert!(has_discord(&output));
        assert!(text_position(&output, "Capture").y < text_position(&output, "Server").y);
        assert!(text_position(&output, "Discord server").y > text_position(&output, "Server").y);
        assert!(
            text_position(&output, "Announcement Channel").y
                < text_position(&output, "Start stream").y
        );
        for tab in [Tab::Settings, Tab::Capture, Tab::Diagnostics] {
            client.tab = tab;
            let output = stream_frame(&ctx, &mut client, vec![]);
            assert!(!has_discord(&output));
            assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Server")));
        }
        client.tab = Tab::Stream;
        events
            .send(Event::Connection(ConnectionState::Disconnected))
            .unwrap();
        events
            .send(Event::Connection(ConnectionState::Connected))
            .unwrap();
        events
            .send(Event::State(
                serde_json::json!({"type":"connected","discord_enabled":false}),
            ))
            .unwrap();
        events.send(Event::State(serde_json::json!({"type":"result","ok":true,"action":"list_announcement_channels","guilds":[{"id":"stale","name":"Old server","channels":[]}],"destination":null}))).unwrap();
        client.poll();
        assert!(!client.discord_enabled);
        assert!(client.announcement_guilds.is_empty());
        assert!(!has_discord(&stream_frame(&ctx, &mut client, vec![])));
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn tab_and_form_changes_leave_the_native_window_size_alone() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (mut client, _) = client();
        client.config.sunshine_host = "gaming-pc".into();
        client.config.remember_sunshine_host("gaming-pc");
        let assert_stable = |output: &egui::FullOutput| {
            assert!(
                output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .iter()
                    .all(|command| !matches!(command, egui::ViewportCommand::InnerSize(_)))
            );
        };
        assert_stable(&stream_frame(&ctx, &mut client, vec![]));
        for control in ["Change", "Cancel", "Capture", "Remote Sunshine"] {
            assert_stable(&click(&ctx, &mut client, control));
            for _ in 0..15 {
                assert_stable(&stream_frame(&ctx, &mut client, vec![]));
            }
        }
        client.logs.extend((0..120).map(|i| format!("Event {i}")));
        assert_stable(&click(&ctx, &mut client, "Diagnostics"));
        let output = stream_frame(&ctx, &mut client, vec![]);
        assert_stable(&output);
        assert!(text_position(&output, "Event 119").y < 640.0);
    }

    #[test]
    fn switching_capture_sources_keeps_the_remote_host_and_pairing() {
        let (mut client, _) = client();
        assert!(client.config.settings.is_local());
        client.config.sunshine_host = "gaming-pc".into();
        client.select_local_source(false);
        assert_eq!(client.config.settings.host, "gaming-pc");
        client.paired_host = Some("gaming-pc".into());
        client.select_local_source(true);
        assert!(client.config.settings.is_local());
        client.select_local_source(false);
        assert_eq!(client.config.settings.host, "gaming-pc");
        assert_eq!(client.paired_host.as_deref(), Some("gaming-pc"));
    }

    #[test]
    fn pairing_pin_changes_between_attempts_and_stays_fixed_while_pending() {
        let (mut client, events) = client();
        assert_eq!(client.pin.len(), 4);
        assert!(client.pin.bytes().all(|b| b.is_ascii_digit()));
        let original = client.pin.clone();
        client.reset_sunshine_pin();
        assert_ne!(client.pin, original);
        let pending = client.pin.clone();
        client.sunshine_pairing_pending = Some("gaming-pc".into());
        client.reset_sunshine_pin();
        assert_eq!(client.pin, pending);
        events.send(Event::Status("Pairing failed".into())).unwrap();
        client.poll();
        assert!(client.sunshine_pairing_pending.is_none());
        assert_ne!(client.pin, pending);
    }

    #[test]
    fn video_menu_saves_profiles_and_applies_them_without_switching_sources() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, requests) = std::sync::mpsc::channel();
        let (_events, receiver) = std::sync::mpsc::channel();
        let mut client = Gameroom::with_channels(Config::default(), commands, receiver);
        client.tab = Tab::Capture;
        client.adding_server = false;
        client.config.settings.codec = "hevc".into();
        client.config.settings.fps = 120;
        click(&ctx, &mut client, "Save");
        assert!(client.adding_preset);
        client.preset_name = "Fast HEVC".into();
        click(&ctx, &mut client, "Save");
        assert!(!client.adding_preset);
        assert!(
            matches!(requests.try_recv().unwrap(), Command::Sync(config) if config.presets.len() == 1)
        );
        click(&ctx, &mut client, "Fast HEVC");
        click(&ctx, &mut client, "Add preset");
        client.preset_name = "Another HEVC profile".into();
        click(&ctx, &mut client, "Save");
        assert_eq!(
            client.preset_for(&client.config.settings),
            "Another HEVC profile"
        );
        assert!(
            matches!(requests.try_recv().unwrap(), Command::Sync(config) if config.presets.len() == 2)
        );
        client.config.settings.host = "other-pc".into();
        client.config.settings.app_id = Some(33);
        client.app_id = "33".into();
        client.config.settings.codec = "h264".into();
        client.config.settings.fps = 60;
        click(&ctx, &mut client, "Custom settings");
        click(&ctx, &mut client, "Fast HEVC");
        assert_eq!(client.config.settings.codec, "hevc");
        assert_eq!(client.config.settings.fps, 120);
        assert_eq!(client.config.settings.host, "other-pc");
        assert_eq!(client.config.settings.app_id, Some(33));
        assert_eq!(client.app_id, "33");
        assert_eq!(client.preset_for(&client.config.settings), "Fast HEVC");
        assert!(matches!(requests.try_recv().unwrap(), Command::Sync(_)));
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn saved_sunshine_hosts_hide_pins_until_pairing_is_required_and_can_be_removed() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let host = format!("sunshine-ui-test-{}", uuid::Uuid::new_v4());
        let mut config = Config::default();
        config.sunshine_hosts = vec![host.clone(), "another-pc".into()];
        config.settings.host = host.clone();
        config.sunshine_host = host.clone();
        let mut client = Gameroom::with_channels(config, commands, receiver);
        client.tab = Tab::Capture;
        client.adding_server = false;
        let has_text = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label))
        };
        let output = stream_frame(&ctx, &mut client, vec![]);
        assert!(!has_text(&output, "Pairing PIN"));
        events
            .send(Event::SunshinePairingChecked {
                host: host.clone(),
                result: Err("Connection refused".into()),
            })
            .unwrap();
        client.poll();
        let output = stream_frame(&ctx, &mut client, vec![]);
        assert!(!has_text(&output, "Pairing PIN"));
        click(&ctx, &mut client, "Retry");
        assert!(
            matches!(requests.try_recv().unwrap(), Command::CheckPairing(checked) if checked == host)
        );
        events
            .send(Event::SunshinePairingChecked {
                host: host.clone(),
                result: Ok(false),
            })
            .unwrap();
        client.poll();
        let output = stream_frame(&ctx, &mut client, vec![]);
        assert!(has_text(&output, "Pairing PIN"));
        events
            .send(Event::SunshinePairingChecked {
                host: host.clone(),
                result: Ok(true),
            })
            .unwrap();
        client.poll();
        assert!(
            matches!(requests.try_recv().unwrap(), Command::ListApplications(checked) if checked == host)
        );
        let output = stream_frame(&ctx, &mut client, vec![]);
        assert!(!has_text(&output, "Pairing PIN"));
        assert!(!has_text(&output, "Pair again"));
        click(&ctx, &mut client, &host);
        click(&ctx, &mut client, "Remove pairing");
        assert_eq!(client.config.sunshine_hosts, ["another-pc"]);
        assert!(client.config.sunshine_host.is_empty());
        assert!(client.config.settings.host.is_empty());
        assert!(client.adding_sunshine_host);
        assert!(client.paired_host.is_none());
        assert!(matches!(requests.try_recv().unwrap(), Command::Sync(_)));
        events.send(Event::Paired(host.clone())).unwrap();
        events
            .send(Event::SunshinePairingChecked {
                host: host.clone(),
                result: Ok(true),
            })
            .unwrap();
        client.poll();
        assert!(!client.config.sunshine_hosts.contains(&host));
        assert!(client.paired_host.is_none());
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn sunshine_host_list_switches_identity_and_adds_only_successful_pairings() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receiver) = std::sync::mpsc::channel();
        let mut config = Config::default();
        config.sunshine_hosts = vec!["first-pc".into(), "second-pc".into()];
        config.settings.host = "first-pc".into();
        config.settings.app_id = Some(22);
        let mut client = Gameroom::with_channels(config, commands, receiver);
        client.tab = Tab::Capture;
        client.adding_server = false;
        client.paired_host = Some("first-pc".into());
        client.applications = Some((
            "first-pc".into(),
            vec![gameroom::sunshine::Application {
                id: 22,
                title: "Old game".into(),
            }],
        ));
        click(&ctx, &mut client, "first-pc");
        click(&ctx, &mut client, "second-pc");
        assert_eq!(client.config.settings.host, "second-pc");
        assert_eq!(client.config.settings.app_id, None);
        assert!(client.paired_host.is_none());
        assert!(client.applications.is_none());
        assert!(
            matches!(requests.try_recv().unwrap(), Command::CheckPairing(host) if host == "second-pc")
        );
        assert!(matches!(requests.try_recv().unwrap(), Command::Sync(_)));
        events
            .send(Event::Applications {
                host: "first-pc".into(),
                result: Ok(vec![]),
            })
            .unwrap();
        client.poll();
        assert!(client.applications.is_none());
        click(&ctx, &mut client, "second-pc");
        click(&ctx, &mut client, "Add host");
        assert!(client.sunshine_address.is_empty());
        client.sunshine_address = " third-pc ".into();
        click(&ctx, &mut client, "Pair with Sunshine");
        assert!(matches!(requests.try_recv().unwrap(), Command::Sync(_)));
        assert!(
            matches!(requests.try_recv().unwrap(), Command::Pair { config, .. } if config.settings.host == "third-pc")
        );
        assert!(!client.config.sunshine_hosts.iter().any(|h| h == "third-pc"));
        events.send(Event::Paired("third-pc".into())).unwrap();
        client.poll();
        assert!(!client.adding_sunshine_host);
        assert_eq!(
            client.config.sunshine_hosts,
            ["first-pc", "second-pc", "third-pc"]
        );
        client.select_local_source(true);
        client.select_local_source(false);
        assert_eq!(client.config.settings.host, "third-pc");
        assert!(!client.adding_sunshine_host);
    }

    #[test]
    fn local_picker_selects_a_running_window_and_can_return_to_desktop() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (mut client, events) = client();
        client.tab = Tab::Capture;
        events
            .send(Event::Windows(Ok(gameroom::local_capture::WindowList {
                picker: false,
                windows: vec![gameroom::local_capture::CaptureWindow {
                    id: "x11/abcd/42".into(),
                    title: "Already running game".into(),
                }],
            })))
            .unwrap();
        client.poll();
        assert_eq!(client.config.settings.host, LOCAL_CAPTURE_HOST);
        click(&ctx, &mut client, "This computer");
        assert!(client.application_picker.is_some());
        assert_eq!(client.config.settings.host, LOCAL_CAPTURE_HOST);
        click(&ctx, &mut client, "Already running game");
        assert_eq!(client.config.settings.window_target(), Some("x11/abcd/42"));
        client.config.settings.validate().unwrap();
        click(&ctx, &mut client, "This computer");
        click(&ctx, &mut client, "Desktop");
        assert_eq!(client.config.settings.host, LOCAL_CAPTURE_HOST);
    }

    #[test]
    fn remote_application_list_uses_server_ids_and_ignores_an_old_host() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (mut client, events) = client();
        client.tab = Tab::Capture;
        client.config.settings.host = "remote-pc".into();
        client.paired_host = Some("remote-pc".into());
        client.adding_sunshine_host = false;
        events
            .send(Event::Applications {
                host: "remote-pc".into(),
                result: Ok(vec![
                    gameroom::sunshine::Application {
                        id: 11,
                        title: "Desktop".into(),
                    },
                    gameroom::sunshine::Application {
                        id: 22,
                        title: "Steam".into(),
                    },
                ]),
            })
            .unwrap();
        events
            .send(Event::Applications {
                host: "old-pc".into(),
                result: Ok(vec![]),
            })
            .unwrap();
        client.poll();
        click(&ctx, &mut client, "Desktop");
        click(&ctx, &mut client, "Steam");
        assert_eq!(client.config.settings.app_id, Some(22));
        assert_eq!(client.app_id, "22");
        click(&ctx, &mut client, "Steam");
        click(&ctx, &mut client, "Desktop");
        assert_eq!(client.config.settings.app_id, None);
    }

    #[test]
    fn wayland_opens_selection_before_start_and_waits_for_permission() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, sent) = std::sync::mpsc::channel();
        let (events, received) = std::sync::mpsc::channel();
        let mut client = Gameroom::with_channels(Config::default(), commands, received);
        client.tab = Tab::Capture;
        events
            .send(Event::Windows(Ok(gameroom::local_capture::WindowList {
                picker: true,
                windows: vec![],
            })))
            .unwrap();
        client.poll();
        click(&ctx, &mut client, "This computer");
        assert!(client.application_picker.is_none());
        assert!(client.selecting_source);
        assert!(!client.selection_ready);
        assert_eq!(client.config.settings.host, LOCAL_CAPTURE_HOST);
        let commands: Vec<_> = sent.try_iter().collect();
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, Command::SelectSource))
        );
        assert!(
            !commands
                .iter()
                .any(|command| matches!(command, Command::Action { .. }))
        );
        events
            .send(Event::SourceSelected(Ok(
                gameroom::local_capture::Selection {
                    selected: "window".into(),
                    title: String::new(),
                },
            )))
            .unwrap();
        client.poll();
        assert!(client.selection_ready);
        assert_eq!(client.config.settings.window_target(), Some("picker"));
        assert!(client.application_picker.is_none());
        events.send(Event::SourceConsumed).unwrap();
        client.poll();
        client.action("start");
        assert!(client.notice.starts_with("Choose a window"));
        assert!(
            !sent
                .try_iter()
                .any(|command| matches!(command, Command::Action { .. }))
        );
        client.tab = Tab::Capture;
        click(&ctx, &mut client, "This computer");
        click(&ctx, &mut client, "Cancel");
        assert!(!client.selecting_source);
        assert!(
            sent.try_iter()
                .any(|command| matches!(command, Command::DiscardSource))
        );
        events
            .send(Event::SourceSelected(Ok(
                gameroom::local_capture::Selection {
                    selected: "window".into(),
                    title: String::new(),
                },
            )))
            .unwrap();
        client.poll();
        assert!(!client.selection_ready);
        client.windows = None;
        click(&ctx, &mut client, "This computer");
        assert!(client.application_picker.is_some());
        events
            .send(Event::Windows(Ok(gameroom::local_capture::WindowList {
                picker: true,
                windows: vec![],
            })))
            .unwrap();
        client.poll();
        assert!(client.application_picker.is_none());
        assert!(client.selecting_source);
        events
            .send(Event::SourceSelected(Ok(
                gameroom::local_capture::Selection {
                    selected: "desktop".into(),
                    title: String::new(),
                },
            )))
            .unwrap();
        client.poll();
        assert_eq!(client.config.settings.host, LOCAL_CAPTURE_HOST);
        assert!(client.selection_ready);
    }

    #[test]
    fn application_menu_scrolls_through_a_large_window_list() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (mut client, events) = client();
        client.tab = Tab::Capture;
        events
            .send(Event::Windows(Ok(gameroom::local_capture::WindowList {
                picker: false,
                windows: (0..1000)
                    .map(|id| gameroom::local_capture::CaptureWindow {
                        id: format!("x11/{id:x}/42"),
                        title: format!("Running application {id:04}"),
                    })
                    .collect(),
            })))
            .unwrap();
        client.poll();
        click(&ctx, &mut client, "This computer");
        let output = stream_frame(&ctx, &mut client, vec![]);
        let pos = text_position(&output, "Running application 0000");
        stream_frame(
            &ctx,
            &mut client,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    delta: egui::vec2(0.0, -50000.0),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        for _ in 0..30 {
            stream_frame(&ctx, &mut client, vec![]);
        }
        let output = stream_frame(&ctx, &mut client, vec![]);
        assert!(text_position(&output, "Running application 0999").y < 640.0);
        click(&ctx, &mut client, "Running application 0999");
        assert_eq!(client.config.settings.window_target(), Some("x11/3e7/42"));
        assert!(client.application_picker.is_none());
    }

    #[test]
    fn viewer_snapshots_follow_room_and_connection_lifecycle() {
        let (mut client, events) = client();
        let send = |value| events.send(Event::State(value)).unwrap();
        events
            .send(Event::Connection(ConnectionState::Connected))
            .unwrap();
        send(serde_json::json!({"type":"state","room_id":"one","status":"live"}));
        client.poll();
        assert_eq!(client.viewers, None); // An older server must not imply zero viewers.
        send(
            serde_json::json!({"type":"viewers","room_id":"one","viewers":["Alice","Bob","Alice"]}),
        );
        client.poll();
        assert_eq!(client.viewers.as_ref().unwrap(), &["Alice", "Bob", "Alice"]);
        send(serde_json::json!({"type":"state","room_id":"one","status":"starting"}));
        client.poll();
        assert_eq!(client.viewers.as_ref().unwrap().len(), 3); // Capture restart retains viewers.
        send(serde_json::json!({"type":"viewers","room_id":"old","viewers":["Wrong room"]}));
        send(serde_json::json!({"type":"viewers","room_id":"one","viewers":[42]}));
        client.poll();
        assert_eq!(client.viewers.as_ref().unwrap().len(), 3);
        send(serde_json::json!({"type":"viewers","room_id":"one","viewers":[]}));
        client.poll();
        assert_eq!(client.viewers, Some(vec![]));
        send(serde_json::json!({"type":"state","room_id":"two","status":"live"}));
        client.poll();
        assert_eq!(client.viewers, None);
        send(serde_json::json!({"type":"viewers","room_id":"two","viewers":["New room"]}));
        events
            .send(Event::Connection(ConnectionState::Reconnecting))
            .unwrap();
        client.poll();
        assert_eq!(client.room_id, None);
        assert_eq!(client.viewers, None);
        send(serde_json::json!({"type":"viewers","room_id":"two","viewers":["Stale"]}));
        client.poll();
        assert_eq!(client.viewers, None);
        events
            .send(Event::Connection(ConnectionState::Connected))
            .unwrap();
        send(serde_json::json!({"type":"state","room_id":"two","status":"live"}));
        send(serde_json::json!({"type":"viewers","room_id":"two","viewers":["Restored"]}));
        client.poll();
        assert_eq!(client.viewers.as_ref().unwrap(), &["Restored"]);
        send(serde_json::json!({"type":"state","room_id":"two","status":"stopped"}));
        client.poll();
        assert_eq!(client.room_id, None);
        assert_eq!(client.viewers, None);
    }

    #[test]
    fn discord_presenter_name_is_applied_before_connect_and_survives_capture_updates() {
        let (commands, requests) = std::sync::mpsc::channel();
        let (events, receive) = std::sync::mpsc::channel();
        let mut client = Gameroom::with_channels(Config::default(), commands, receive);
        client.enrolling = true;
        events.send(Event::State(serde_json::json!({"type":"presenter_name","name":"discord_user","name_locked":true}))).unwrap();
        let mut enrolled = client.config.clone();
        enrolled.device_id = "device".into();
        enrolled.device_token = "test-token".into();
        events.send(Event::Config(enrolled.clone())).unwrap();
        client.poll();
        assert_eq!(client.managed_name.as_deref(), Some("discord_user"));
        assert_eq!(client.config.device_name, "discord_user");
        assert!(
            matches!(requests.recv().unwrap(), Command::Connect(config) if config.device_name == "discord_user")
        );
        events.send(Event::Config(enrolled)).unwrap();
        client.poll();
        assert_eq!(client.config.device_name, "discord_user");

        let ctx = egui::Context::default();
        style(&ctx);
        let output = stream_frame(&ctx, &mut client, vec![]);
        text_position(&output, "From Discord");
        click(&ctx, &mut client, "discord_user");
        stream_frame(
            &ctx,
            &mut client,
            vec![egui::Event::Text("cannot edit".into())],
        );
        assert_eq!(client.config.device_name, "discord_user");

        events.send(Event::State(serde_json::json!({"type":"presenter_name","name":"new_discord_user","name_locked":true}))).unwrap();
        client.poll();
        assert_eq!(client.config.device_name, "new_discord_user");
        events
            .send(Event::State(
                serde_json::json!({"type":"connected","name_locked":false}),
            ))
            .unwrap();
        client.poll();
        assert!(client.managed_name.is_none());
        events
            .send(Event::State(
                serde_json::json!({"type":"presenter_name","name":"again","name_locked":true}),
            ))
            .unwrap();
        events
            .send(Event::Connection(ConnectionState::Disconnected))
            .unwrap();
        client.poll();
        assert!(client.managed_name.is_none());
    }

    #[test]
    fn attendee_drawer_is_open_by_default_and_toggles_without_resizing_the_window() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (mut client, events) = client();
        events
            .send(Event::Connection(ConnectionState::Connected))
            .unwrap();
        events
            .send(Event::State(
                serde_json::json!({"type":"state","room_id":"room","status":"live"}),
            ))
            .unwrap();
        events
            .send(Event::State(
                serde_json::json!({"type":"viewers","room_id":"room","viewers":["Alice","Bob"]}),
            ))
            .unwrap();
        client.poll();
        assert!(client.show_attendees);
        let output = stream_frame(&ctx, &mut client, vec![]);
        assert!(
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .all(|command| !matches!(command, egui::ViewportCommand::InnerSize(_)))
        );
        for _ in 0..30 {
            stream_frame(&ctx, &mut client, vec![]);
        }
        let output = stream_frame(&ctx, &mut client, vec![]);
        assert!(text_position(&output, "Alice").x > 350.0);
        assert!(text_position(&output, "Bob").x > 350.0);
        text_position(&output, "2 watching");
        click(&ctx, &mut client, "›");
        assert!(!client.show_attendees);
        click(&ctx, &mut client, "‹");
        assert!(client.show_attendees);
    }

    #[test]
    #[ignore = "requires the server session's actual control-socket transcript"]
    fn server_viewer_transcript_replays_in_the_attendee_drawer() {
        let path = std::path::PathBuf::from(
            std::env::var_os("GAMEROOM_VIEWER_TRANSCRIPT").expect("Set GAMEROOM_VIEWER_TRANSCRIPT"),
        );
        let messages: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let room = messages.first().unwrap()["room_id"].as_str().unwrap();
        let (mut client, events) = client();
        events
            .send(Event::Connection(ConnectionState::Connected))
            .unwrap();
        events
            .send(Event::State(
                serde_json::json!({"type":"state","room_id":room,"status":"live"}),
            ))
            .unwrap();
        client.poll();
        client.show_attendees = true;
        let ctx = egui::Context::default();
        style(&ctx);
        let mut counts = Vec::new();
        for message in messages {
            let expected: Vec<String> = serde_json::from_value(message["viewers"].clone()).unwrap();
            events.send(Event::State(message)).unwrap();
            client.poll();
            assert_eq!(client.viewers.as_ref().unwrap(), &expected);
            counts.push(expected.len());
            for _ in 0..30 {
                stream_frame(&ctx, &mut client, vec![]);
            }
            let output = stream_frame(&ctx, &mut client, vec![]);
            text_position(&output, &format!("{} watching", expected.len()));
            assert!(
                output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .iter()
                    .all(|command| !matches!(command, egui::ViewportCommand::InnerSize(_)))
            );
            for name in expected {
                assert!(text_position(&output, &name).x > 350.0);
            }
        }
        assert_eq!(counts, [0, 1, 2, 1, 0]);
        std::fs::write(
            path.with_extension("presenter-result.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "ok":true,"counts":counts,"drawer_rendered":true,"native_resize_requested":false
            }))
            .unwrap(),
        )
        .unwrap();
    }

    #[test]
    #[ignore = "requires the server session's actual Discord identity transcript"]
    fn server_identity_transcript_fills_and_locks_the_name() {
        let path = std::path::PathBuf::from(
            std::env::var_os("GAMEROOM_IDENTITY_TRANSCRIPT")
                .expect("Set GAMEROOM_IDENTITY_TRANSCRIPT"),
        );
        let transcript: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let (mut client, events) = client();
        events
            .send(Event::Connection(ConnectionState::Connected))
            .unwrap();
        let ctx = egui::Context::default();
        style(&ctx);
        for phase in ["enrollment", "connected", "presenter_name"] {
            let message = transcript[phase].clone();
            let expected = message["name"].as_str().unwrap().to_owned();
            assert_eq!(message["name_locked"], true);
            events.send(Event::State(message)).unwrap();
            client.poll();
            assert_eq!(client.config.device_name, expected);
            assert_eq!(client.managed_name.as_deref(), Some(expected.as_str()));
            let output = stream_frame(&ctx, &mut client, vec![]);
            text_position(&output, "From Discord");
            text_position(&output, &expected);
            click(&ctx, &mut client, &expected);
            stream_frame(
                &ctx,
                &mut client,
                vec![egui::Event::Text("cannot edit".into())],
            );
            assert_eq!(client.config.device_name, expected);
        }
        std::fs::write(path.with_extension("presenter-result.json"), br#"{"ok":true,"enrollment":true,"connected":true,"presenter_name":true,"name_editor_locked":true}"#).unwrap();
    }
}
