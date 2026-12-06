#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use eframe::egui::{self, Color32, RichText, Vec2};
use gameroom::{
    model::{Config, Preset, Settings, generate_stream_password},
    worker::{self, Command, ConnectionState, Event},
};
use std::{
    collections::VecDeque,
    sync::mpsc::{Receiver, Sender},
    time::Duration,
};

mod theme;

const MIN_HEIGHT: f32 = 190.0;
const WINDOW_MARGIN: i8 = 22;
const MAX_AUTO_HEIGHT: f32 = 680.0;
const WINDOW_RESIZE_SECONDS: f32 = 0.14;
const WINDOW_RESIZE_INTERVAL: Duration = Duration::from_millis(15);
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
    if std::env::args().any(|arg| arg == "--version") {
        println!("Gameroom {VERSION}");
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--smoke-test") {
        #[cfg(bundled_capture)]
        gameroom::capture::smoke_test().expect("Run bundled capture from the presenter executable");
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
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Gameroom")
            .with_inner_size([740.0, 470.0])
            .with_min_inner_size([600.0, MIN_HEIGHT]),
        ..Default::default()
    };
    eframe::run_native(
        "Gameroom",
        options,
        Box::new(|cc| {
            let mut app = Gameroom::new();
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

struct Gameroom {
    config: Config,
    appearance: theme::Appearance,
    commands: Sender<Command>,
    events: Receiver<Event>,
    tab: Tab,
    last_fit_height: Option<f32>,
    next_resize_at: Option<f64>,
    connected: bool,
    connection_state: ConnectionState,
    live: bool,
    busy: bool,
    active_settings: Option<Settings>,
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
}

impl Gameroom {
    fn new() -> Self {
        let (config, load_error) = match Config::load() {
            Ok(config) => (config, None),
            Err(error) => (Config::default(), Some(format!("Profile: {error:#}"))),
        };
        #[cfg(bundled_capture)]
        let (commands, events) = worker::spawn_with_bundled_capture();
        #[cfg(not(bundled_capture))]
        let (commands, events) = worker::spawn();
        let _ = commands.send(Command::CheckPairing(config.settings.host.clone()));
        let mut app = Self::with_channels(config, commands, events);
        if let Some(error) = load_error {
            app.notice = error;
        }
        app
    }

    fn with_channels(config: Config, commands: Sender<Command>, events: Receiver<Event>) -> Self {
        let app_id = config
            .settings
            .app_id
            .map(|n| n.to_string())
            .unwrap_or_default();
        Self {
            config,
            appearance: theme::Appearance::default(),
            commands,
            events,
            tab: Tab::Stream,
            last_fit_height: None,
            next_resize_at: None,
            connected: false,
            connection_state: ConnectionState::Disconnected,
            live: false,
            busy: false,
            active_settings: None,
            watch_url: String::new(),
            link_code: String::new(),
            pin: "1234".into(),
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
            notice: String::new(),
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
                Event::Config(config) if self.enrolling => {
                    // Keep edits made while the worker was redeeming the token.
                    self.config.device_id = config.device_id;
                    self.config.device_token = config.device_token;
                    self.config.enrollment_origin = config.enrollment_origin;
                    self.enrollment_token.clear();
                    self.finish_enrollment();
                    self.connect();
                }
                Event::Config(mut config) => {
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
                    self.connection_state = state;
                    self.connected = state == ConnectionState::Connected;
                    if !self.connected {
                        self.live = false;
                        self.busy = false;
                        self.active_settings = None;
                        self.watch_url.clear();
                        self.link_code.clear();
                    }
                }
                Event::Status(status) => match status.as_str() {
                    "Starting stream" => self.update_stream_status("starting"),
                    "Live" => self.update_stream_status("live"),
                    "Ready" => self.update_stream_status("stopped"),
                    "Stream error" => self.update_stream_status("error"),
                    _ => {}
                },
                Event::Log(message) => {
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
                        self.config.settings.host, message
                    )
                }
                Event::Paired(host) => {
                    if host == self.config.settings.host
                        && (self.notice.starts_with("Open Sunshine → PIN")
                            || self.notice.starts_with("Pairing:"))
                    {
                        self.notice.clear();
                    }
                    self.paired_host = Some(host);
                }
                Event::State(state) => {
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

    fn update_stream_status(&mut self, status: &str) {
        match status {
            "starting" | "restarting" => {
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
        });
        ui.separator();
    }

    fn stream(&mut self, ui: &mut egui::Ui) {
        let password_ready = (1..=256).contains(&self.config.stream_password.len());
        let streaming = self.live || self.busy;
        let (status, color) = if self.live {
            ("Live", ui.visuals().hyperlink_color)
        } else if self.busy {
            ("Starting", ui.visuals().hyperlink_color)
        } else if self.connected && password_ready {
            ("Ready", ui.visuals().hyperlink_color)
        } else {
            ("Idle", ui.visuals().weak_text_color())
        };
        section_heading(ui, "Stream", status, color);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                label(ui, "Preset");
                if streaming {
                    let settings = self
                        .active_settings
                        .as_ref()
                        .unwrap_or(&self.config.settings);
                    ui.label(self.preset_for(settings));
                } else {
                    self.preset_picker(ui);
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::BOTTOM), |ui| {
                if streaming {
                    if ui.button("Stop stream").clicked() {
                        self.action("stop");
                    }
                } else if ui
                    .add_enabled(
                        self.connected && password_ready,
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
        }

        let settings = self
            .active_settings
            .as_ref()
            .filter(|_| streaming)
            .unwrap_or(&self.config.settings);
        ui.horizontal_wrapped(|ui| {
            let source = match settings.app_id {
                Some(id) => format!("App {id} ({})", settings.host),
                None => format!("Desktop ({})", settings.host),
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
                ("Codec", codec_name(&settings.codec).into()),
            ] {
                ui.vertical(|ui| {
                    label(ui, title);
                    ui.label(value);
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
                ui.hyperlink_to("Open player", &self.watch_url);
            });
        }
        self.password(ui);
        ui.separator();
        self.relay(ui);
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
        self.config
            .presets
            .iter()
            .find(|preset| &preset.settings == settings)
            .map_or("Custom settings", |preset| preset.name.as_str())
    }

    fn preset_picker(&mut self, ui: &mut egui::Ui) {
        let mut selected = None;
        egui::ComboBox::from_id_salt("preset")
            .selected_text(self.preset_for(&self.config.settings))
            .width(210.0)
            .show_ui(ui, |ui| {
                if self.config.presets.is_empty() {
                    ui.label("No saved presets");
                }
                for (index, preset) in self.config.presets.iter().enumerate() {
                    if ui
                        .selectable_label(preset.settings == self.config.settings, &preset.name)
                        .clicked()
                    {
                        selected = Some(index);
                    }
                }
            });
        if let Some(index) = selected {
            let previous_host = self.config.settings.host.clone();
            self.config.settings = self.config.presets[index].settings.clone();
            self.app_id = self
                .config
                .settings
                .app_id
                .map(|id| id.to_string())
                .unwrap_or_default();
            if previous_host != self.config.settings.host {
                self.send(Command::CheckPairing(self.config.settings.host.clone()));
            }
            self.sync();
        }
    }

    fn capture(&mut self, ui: &mut egui::Ui) {
        ui.heading("Sunshine");
        label(ui, "Host address");
        if ui
            .add(egui::TextEdit::singleline(&mut self.config.settings.host).desired_width(280.0))
            .lost_focus()
            && !self.config.settings.host.trim().is_empty()
        {
            self.send(Command::CheckPairing(self.config.settings.host.clone()));
        }
        let paired = self.paired_host.as_deref() == Some(self.config.settings.host.as_str());
        if paired {
            ui.label(RichText::new("Paired").color(ui.visuals().hyperlink_color));
        } else {
            self.pairing_controls(ui, "Pair with Sunshine");
        }
        egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
            if paired {
                self.pairing_controls(ui, "Pair again");
            }
            field(ui, "Application ID", &mut self.app_id, "Desktop");
            self.config.settings.app_id = self.app_id.parse().ok();
        });

        ui.separator();
        ui.heading("Video");
        self.quality(ui);
        if self.live && self.active_settings.as_ref() != Some(&self.config.settings) {
            ui.horizontal_wrapped(|ui| {
                if ui.add(self.appearance.primary("Apply changes")).clicked() {
                    self.action("settings");
                }
                ui.label(RichText::new("Capture restarts. The viewing link stays active.").weak());
            });
        }
        ui.separator();
        egui::CollapsingHeader::new("Manage presets").show(ui, |ui| self.manage_presets(ui));
    }

    fn pairing_controls(&mut self, ui: &mut egui::Ui, title: &str) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Pairing PIN");
            ui.add(
                egui::TextEdit::singleline(&mut self.pin)
                    .desired_width(55.0)
                    .char_limit(4),
            );
            let valid = self.pin.len() == 4 && self.pin.bytes().all(|b| b.is_ascii_digit());
            if ui.add_enabled(valid, egui::Button::new(title)).clicked() {
                self.notice = format!(
                    "Open Sunshine → PIN on {} and enter {}.",
                    self.config.settings.host, self.pin
                );
                self.send(Command::Pair {
                    config: self.config.clone(),
                    pin: self.pin.clone(),
                });
            }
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
                        .range(1..=8192)
                        .suffix(" px"),
                );
                ui.label("Height");
                ui.add(
                    egui::DragValue::new(&mut settings.height)
                        .range(1..=8192)
                        .suffix(" px"),
                );
            });
        });
    }

    fn manage_presets(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.preset_name)
                    .hint_text("Preset name")
                    .desired_width(180.0),
            );
            let name = self.preset_name.trim();
            if ui
                .add_enabled(!name.is_empty(), egui::Button::new("Save preset"))
                .clicked()
            {
                self.config.presets.retain(|preset| preset.name != name);
                self.config.presets.push(Preset {
                    name: name.into(),
                    settings: self.config.settings.clone(),
                });
                self.preset_name.clear();
                self.sync();
            }
        });
        let mut delete = None;
        for (index, preset) in self.config.presets.iter().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&preset.name);
                    if ui.small_button("Delete").clicked() {
                        delete = Some(index);
                    }
                });
            });
        }
        if let Some(index) = delete {
            self.config.presets.remove(index);
            self.sync();
        }
    }

    fn relay(&mut self, ui: &mut egui::Ui) {
        let disconnected = self.connection_state == ConnectionState::Disconnected;
        let enrolled = self.config.enrolled_for_selected_server();
        let (status, color) = match self.connection_state {
            ConnectionState::Connected => ("Connected", ui.visuals().hyperlink_color),
            ConnectionState::Connecting => ("Connecting", ui.visuals().weak_text_color()),
            ConnectionState::Reconnecting => ("Reconnecting", ui.visuals().warn_fg_color),
            ConnectionState::Disconnected if self.enrolling => {
                ("Enrolling", ui.visuals().weak_text_color())
            }
            ConnectionState::Disconnected if enrolled => {
                ("Disconnected", ui.visuals().weak_text_color())
            }
            ConnectionState::Disconnected => ("Not enrolled", ui.visuals().warn_fg_color),
        };
        section_heading(ui, "Relay", status, color);
        let editable = disconnected && !self.enrolling;
        ui.columns_const(|[name, token]| {
            label(name, "Name");
            name.add(
                egui::TextEdit::singleline(&mut self.config.device_name)
                    .desired_width(f32::INFINITY)
                    .interactive(editable),
            );
            label(token, "Token");
            token.add(
                egui::TextEdit::singleline(&mut self.enrollment_token)
                    .password(true)
                    .hint_text("Paste token")
                    .desired_width(f32::INFINITY)
                    .interactive(editable),
            );
        });
        label(ui, "Server URL");
        ui.add(
            egui::TextEdit::singleline(&mut self.config.server)
                .desired_width(f32::INFINITY)
                .interactive(editable),
        );
        ui.horizontal_wrapped(|ui| {
            if !disconnected {
                if ui.button("Disconnect").clicked() {
                    self.send(Command::Disconnect);
                    self.connected = false;
                    self.live = false;
                    self.busy = false;
                    self.active_settings = None;
                    self.watch_url.clear();
                }
                return;
            }
            let enrollment_token = self.enrollment_token.trim();
            let has_token = !enrollment_token.is_empty();
            if ui
                .add_enabled(
                    editable && (enrolled || has_token),
                    self.appearance.primary("Connect"),
                )
                .clicked()
            {
                self.notice.clear();
                if has_token {
                    self.enrolling = self.send(Command::Enroll {
                        config: self.config.clone(),
                        enrollment_token: enrollment_token.into(),
                    });
                } else {
                    self.connect();
                }
            }
        });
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
        ui.heading("Discord");
        if ui
            .add_enabled(self.connected, egui::Button::new("Link Discord account"))
            .clicked()
        {
            self.action("link");
        }
        if !self.link_code.is_empty() {
            let command = format!("/linkrelay {}", self.link_code);
            ui.horizontal_wrapped(|ui| {
                ui.monospace(&command);
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(command);
                }
            });
            ui.label(RichText::new("Run in Discord within five minutes.").weak());
        }
        let permission_changed = ui
            .checkbox(
                &mut self.config.allow_discord,
                "Allow my linked Discord account to start streams",
            )
            .changed();
        let saved_settings_changed = ui
            .checkbox(
                &mut self.config.save_settings,
                "Use current settings for /stream",
            )
            .changed();
        if permission_changed || saved_settings_changed {
            self.sync();
        }
        ui.separator();
        ui.heading("Relay");
        egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
            ui.add_enabled_ui(
                self.connection_state == ConnectionState::Disconnected && !self.enrolling,
                |ui| {
                    field(
                        ui,
                        "Trusted CA certificate (.pem)",
                        &mut self.config.certificate,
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

    fn draw(&mut self, ui: &mut egui::Ui) {
        let frame = egui::Frame::central_panel(ui.style()).inner_margin(WINDOW_MARGIN);
        let content_height = egui::CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| {
                let top = ui.next_widget_position().y;
                self.header(ui);
                let scroll = egui::ScrollArea::vertical()
                    .id_salt(self.tab as u8)
                    .min_scrolled_height(0.0)
                    .stick_to_bottom(self.tab == Tab::Diagnostics)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match self.tab {
                            Tab::Stream => self.stream(ui),
                            Tab::Capture => self.capture(ui),
                            Tab::Settings => self.settings(ui),
                            Tab::Diagnostics => self.diagnostics(ui),
                        }
                        if !self.notice.is_empty() {
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(&self.notice).color(ui.visuals().warn_fg_color),
                                );
                                if ui.small_button("Dismiss").clicked() {
                                    self.notice.clear();
                                }
                            });
                        }
                    });
                scroll.inner_rect.top() - top
                    + scroll.content_size.y
                    + 2.0 * f32::from(WINDOW_MARGIN)
            })
            .inner;
        self.fit_window_height(ui.ctx(), content_height);
    }

    fn fit_window_height(&mut self, ctx: &egui::Context, content_height: f32) {
        let (size, time, monitor_height, system_sized) = ctx.input(|input| {
            let viewport = input.viewport();
            (
                input.viewport_rect().size(),
                input.time,
                viewport.monitor_size.map(|size| size.y),
                viewport.maximized == Some(true)
                    || viewport.fullscreen == Some(true)
                    || viewport.minimized == Some(true),
            )
        });
        if system_sized {
            self.next_resize_at = None;
            return;
        }
        // Leave room for window decorations and system UI on small displays.
        let max_height = monitor_height
            .map_or(MAX_AUTO_HEIGHT, |height| height - 80.0)
            .clamp(MIN_HEIGHT, MAX_AUTO_HEIGHT);
        let measured = content_height.ceil().clamp(MIN_HEIGHT, max_height);
        // Fit on content changes so idle repaints leave a user-resized window alone.
        let animation_id = egui::Id::unique("window height");
        let height = if let Some(previous) = self.last_fit_height {
            let target = if (previous - measured).abs() >= 2.0 {
                measured
            } else {
                previous
            };
            self.last_fit_height = Some(target);
            if let Some(next) = self.next_resize_at {
                // Native resize events can trigger redraws before another resize is due.
                if time < next {
                    ctx.request_repaint_after(Duration::from_secs_f64(next - time));
                    return;
                }
            } else {
                if target == previous {
                    return;
                }
                // Start at the native height, which can differ after a manual resize.
                ctx.animate_value_with_time(animation_id, size.y, 0.0);
            }
            let height = ctx.animate_value_with_time(animation_id, target, WINDOW_RESIZE_SECONDS);
            self.next_resize_at =
                (height != target).then(|| time + WINDOW_RESIZE_INTERVAL.as_secs_f64());
            height.round()
        } else {
            self.last_fit_height = Some(measured);
            measured
        };
        if (size.y - height).abs() >= 1.0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(size.x, height)));
        }
    }
}

impl eframe::App for Gameroom {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        self.appearance.update(ui.ctx(), self.config.theme);
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        self.draw(ui);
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
                    Vec2::new(600.0, 640.0),
                )),
                events,
                ..Default::default()
            },
            |ui| client.draw(ui),
        );
        output.textures_delta.clear();
        output
    }

    fn text_position(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
        output
            .shapes
            .iter()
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
    fn generate_keeps_the_saved_password_in_the_editor_and_available_to_copy() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (commands, receive_commands) = std::sync::mpsc::channel();
        let (_events, receive_events) = std::sync::mpsc::channel();
        let mut client = Gameroom::with_channels(Config::default(), commands, receive_events);
        click(&ctx, &mut client, "Set password");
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
        let output = stream_frame(&ctx, &mut client, vec![]);
        let server = text_position(&output, "Server URL");
        let name = text_position(&output, "Name");
        let token = text_position(&output, "Token");
        assert_eq!(name.y, token.y);
        assert!(name.x < token.x);
        assert!(server.y > name.y);

        click(&ctx, &mut client, "Paste token");
        stream_frame(
            &ctx,
            &mut client,
            vec![egui::Event::Paste(" new-token ".into())],
        );
        click(&ctx, &mut client, "Connect");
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
        click(&ctx, &mut client, "Connect");
        let Command::Enroll { enrollment_token, .. } = receive_commands.try_recv().unwrap() else {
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
        click(&ctx, &mut client, "Connect");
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
        let (mut client, events) = client();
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
        let (mut client, events) = client();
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
        events.send(Event::Config(client.config.clone())).unwrap();
        events
            .send(Event::State(serde_json::json!({
                "status": "live",
                "watch_url": "https://example.test/r/demo",
            })))
            .unwrap();
        client.poll();
        client.config.settings.fps = 60;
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
    fn window_fits_tab_and_form_changes_without_reasserting_height_on_redraw() {
        let ctx = egui::Context::default();
        style(&ctx);
        let (mut client, _) = client();
        let frame = |size: Vec2, maximized| {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            viewport.monitor_size = Some(Vec2::new(900.0, 700.0));
            viewport.maximized = Some(maximized);
            input
        };
        let requested_size = |client: &mut Gameroom, input| {
            let mut output = ctx.run_ui(input, |ui| client.draw(ui));
            output.textures_delta.clear();
            output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .find_map(|command| match command {
                    egui::ViewportCommand::InnerSize(size) => Some(*size),
                    _ => None,
                })
        };
        let resize_frames = |client: &mut Gameroom, mut size: Vec2| {
            let mut heights = vec![size.y];
            for _ in 0..15 {
                if let Some(next) = requested_size(client, frame(size, false)) {
                    assert_eq!(next.x, size.x);
                    size = next;
                    heights.push(size.y);
                }
            }
            assert_eq!(client.last_fit_height, Some(size.y));
            assert!(client.next_resize_at.is_none());
            (size, heights)
        };
        let size = Vec2::new(740.0, 700.0);
        let stream = requested_size(&mut client, frame(size, false)).unwrap();
        assert_eq!(stream.x, size.x);
        assert!(stream.y < 620.0);
        let manually_resized = stream - Vec2::new(0.0, 20.0);
        assert!(requested_size(&mut client, frame(manually_resized, false)).is_none());

        client.password_draft = Some(String::new());
        let (password, opening) = resize_frames(&mut client, manually_resized);
        assert!(opening.len() > 2);
        assert!(opening.windows(2).all(|pair| pair[0] < pair[1]));

        client.password_draft = None;
        let (closed, closing) = resize_frames(&mut client, password);
        assert_eq!(closed, stream);
        assert!(closing.len() > 2);
        assert!(closing.windows(2).all(|pair| pair[0] > pair[1]));

        client.tab = Tab::Diagnostics;
        assert!(requested_size(&mut client, frame(closed, true)).is_none());
        let (diagnostics, _) = resize_frames(&mut client, closed);
        assert!(diagnostics.y < stream.y);

        client.logs.extend((0..120).map(|i| format!("Event {i}")));
        let (capped, _) = resize_frames(&mut client, diagnostics);
        assert_eq!(capped.y, 620.0);
    }
}
