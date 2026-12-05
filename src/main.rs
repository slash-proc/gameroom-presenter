#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use gameroom::{
    model::{Config, Preset},
    worker::{self, Command, Event},
};
use std::{
    collections::VecDeque,
    sync::mpsc::{Receiver, Sender},
    time::Duration,
};

const BG: Color32 = Color32::from_rgb(12, 17, 25);
const PANEL: Color32 = Color32::from_rgb(20, 28, 39);
const FIELD: Color32 = Color32::from_rgb(13, 21, 31);
const BORDER: Color32 = Color32::from_rgb(40, 54, 69);
const INK: Color32 = Color32::from_rgb(234, 241, 247);
const MUTED: Color32 = Color32::from_rgb(143, 162, 181);
const ACCENT: Color32 = Color32::from_rgb(86, 225, 190);
const AMBER: Color32 = Color32::from_rgb(244, 191, 111);
const VERSION: &str = match option_env!("GAMEROOM_VERSION") {
    Some(version) if !version.is_empty() => version,
    _ => env!("CARGO_PKG_VERSION"),
};

fn main() -> eframe::Result {
    if std::env::args().any(|arg| arg == "--version") {
        println!("Gameroom {VERSION}");
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--smoke-test") {
        let config = Config::load();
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
            .with_inner_size([1160.0, 900.0])
            .with_min_inner_size([800.0, 650.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Gameroom",
        options,
        Box::new(|cc| {
            style(&cc.egui_ctx);
            Ok(Box::new(Gameroom::new()))
        }),
    )
}

fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(INK);
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = FIELD;
    visuals.faint_bg_color = PANEL;
    visuals.selection.bg_fill = Color32::from_rgb(30, 94, 86);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.bg_fill = FIELD;
    visuals.widgets.inactive.weak_bg_fill = FIELD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(34, 52, 65);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(34, 52, 65);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.bg_fill = Color32::from_rgb(29, 75, 70);
    visuals.hyperlink_color = ACCENT;
    ctx.set_visuals(visuals);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = Vec2::new(12.0, 12.0);
        s.spacing.button_padding = Vec2::new(16.0, 10.0);
        s.spacing.interact_size.y = 36.0;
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

struct Gameroom {
    config: Config,
    commands: Sender<Command>,
    events: Receiver<Event>,
    status: String,
    connected: bool,
    live: bool,
    busy: bool,
    watch_url: String,
    link_code: String,
    pin: String,
    enrollment_token: String,
    preset_name: String,
    selected_preset: String,
    app_id: String,
    logs: VecDeque<String>,
    notice: String,
    smoke_frames: Option<u32>,
}

impl Gameroom {
    fn new() -> Self {
        let config = Config::load();
        let app_id = config
            .settings
            .app_id
            .map(|n| n.to_string())
            .unwrap_or_default();
        let (commands, events) = worker::spawn();
        Self {
            config,
            commands,
            events,
            status: "Ready when you are".into(),
            connected: false,
            live: false,
            busy: false,
            watch_url: String::new(),
            link_code: String::new(),
            pin: "1234".into(),
            enrollment_token: String::new(),
            preset_name: String::new(),
            selected_preset: "Custom settings".into(),
            app_id,
            logs: VecDeque::new(),
            notice: String::new(),
            smoke_frames: std::env::args()
                .any(|arg| arg == "--ui-smoke-test")
                .then_some(0),
        }
    }

    fn send(&mut self, command: Command) {
        if self.commands.send(command).is_err() {
            self.notice = "The background worker has stopped. Restart Gameroom.".into();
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
        self.send(Command::Action {
            action: action.into(),
            settings: self.config.settings.clone(),
            save_settings: self.config.save_settings,
            stream_password: self.config.stream_password.clone(),
        });
    }

    fn sync(&mut self) {
        self.send(Command::Sync(self.config.clone()));
    }

    fn poll(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Config(config) => {
                    self.app_id = config
                        .settings
                        .app_id
                        .map(|n| n.to_string())
                        .unwrap_or_default();
                    self.config = config;
                }
                Event::Status(status) => {
                    let lower = status.to_ascii_lowercase();
                    if lower.contains("disconnected")
                        || lower.contains("offline")
                        || lower.contains("reconnecting")
                    {
                        self.connected = false;
                        self.live = false;
                        self.watch_url.clear();
                    } else if lower.contains("connected") || lower == "idle" {
                        self.connected = true;
                    }
                    if lower == "live" {
                        self.live = true;
                    }
                    if lower == "ready" || lower.contains("stream error") {
                        self.live = false;
                    }
                    self.status = status;
                    self.busy = lower.contains("starting");
                }
                Event::Log(message) => {
                    if ["Registration:", "Pairing:", "Stream:", "Server:"]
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
                Event::State(state) => {
                    if let Some(status) = state.get("status").and_then(|v| v.as_str()) {
                        self.live = status == "live";
                        self.busy = status == "starting" || status == "restarting";
                        self.status = match status {
                            "live" => "Live · your friends have a front row seat".into(),
                            "starting" => "Starting your stream…".into(),
                            "idle" | "stopped" => "Connected · ready to stream".into(),
                            other => other.into(),
                        };
                        if status == "stopped" || status == "idle" {
                            self.watch_url.clear();
                        }
                    }
                    if let Some(url) = state.get("watch_url").and_then(|v| v.as_str()) {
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
                        .and_then(|v| serde_json::from_value(v).ok())
                    {
                        self.config.settings = settings;
                    }
                }
            }
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 11.0, ACCENT);
            let inner = rect.shrink(9.0);
            ui.painter()
                .rect_stroke(inner, 3.0, Stroke::new(2.0, BG), egui::StrokeKind::Inside);
            ui.painter().line_segment(
                [inner.left_bottom(), inner.right_top()],
                Stroke::new(2.0, BG),
            );
            ui.vertical(|ui| {
                ui.label(RichText::new("gameroom").size(23.0).strong());
                ui.label(
                    RichText::new("YOUR STREAM, TOGETHER")
                        .size(9.0)
                        .color(MUTED)
                        .extra_letter_spacing(1.6),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                pill(
                    ui,
                    if self.live {
                        "LIVE"
                    } else if self.connected {
                        "CONNECTED"
                    } else {
                        "OFFLINE"
                    },
                    if self.live || self.connected {
                        ACCENT
                    } else {
                        MUTED
                    },
                );
                ui.label(
                    RichText::new(format!("RELAY CLIENT / {VERSION}"))
                        .size(11.0)
                        .color(MUTED),
                );
            });
        });
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(12.0);
    }

    fn hero(&mut self, ui: &mut egui::Ui) {
        egui::Frame::new().fill(Color32::from_rgb(19, 39, 43)).corner_radius(18)
            .stroke(Stroke::new(1.0, Color32::from_rgb(36, 76, 76)))
            .inner_margin(24).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(if self.live { "A little closer, from anywhere." } else { "Your desktop. Their front row." }).size(28.0).strong());
                        ui.add_space(4.0);
                        ui.label(RichText::new(&self.status).color(if self.live { ACCENT } else { MUTED }));
                    });
                });
                ui.add_space(13.0);
                ui.horizontal_wrapped(|ui| {
                    let start = egui::Button::new(RichText::new(if self.busy { "Starting…" } else { "Start stream" }).color(BG).strong())
                        .fill(ACCENT).corner_radius(9).min_size(Vec2::new(150.0, 42.0));
                    if ui.add_enabled(self.connected && !self.busy && !self.live, start).clicked() { self.action("start"); }
                    if ui.add_enabled(self.connected && (self.live || self.busy), egui::Button::new("Stop").min_size(Vec2::new(90.0, 42.0))).clicked() { self.action("stop"); }
                    if ui.add_enabled(self.connected && self.live, egui::Button::new("Apply changes").min_size(Vec2::new(125.0, 42.0))).on_hover_text("Reconnect capture with these settings; the viewing link stays the same.").clicked() { self.sync(); self.action("settings"); }
                    if !self.watch_url.is_empty() && ui.button("Copy link").clicked() {
                        ui.ctx().copy_text(self.watch_url.clone()); self.notice="Viewing link copied.".into();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("{} × {}  /  {} FPS  /  {} Mbps", self.config.settings.width,
                            self.config.settings.height, self.config.settings.fps, self.config.settings.bitrate / 1000)).color(MUTED).size(12.0));
                    });
                });
            });
        ui.add_space(8.0);
    }

    fn source(&mut self, ui: &mut egui::Ui) {
        card(
            ui,
            "01",
            "Sunshine source",
            "The computer you want to share.",
            |ui| {
                field(
                    ui,
                    "HOST ADDRESS",
                    &mut self.config.settings.host,
                    "192.168.1.10",
                );
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        label(ui, "PAIRING PIN");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.pin)
                                .desired_width(80.0)
                                .char_limit(4),
                        );
                    });
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.add_space(23.0);
                        if ui.button("Pair with Sunshine").clicked() {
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
                });
                ui.label(
                    RichText::new("Enter this PIN in Sunshine when pairing is requested.")
                        .size(12.0)
                        .color(MUTED),
                );
                ui.add_space(3.0);
                label(ui, "APPLICATION ID · OPTIONAL");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.app_id)
                            .hint_text("Auto-select Desktop")
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    self.config.settings.app_id = self.app_id.parse().ok();
                }
            },
        );
    }

    fn quality(&mut self, ui: &mut egui::Ui) {
        card(
            ui,
            "02",
            "Picture & performance",
            "Tune the stream for your room.",
            |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        label(ui, "RESOLUTION");
                        let title = format!(
                            "{} × {}",
                            self.config.settings.width, self.config.settings.height
                        );
                        egui::ComboBox::from_id_salt("resolution")
                            .selected_text(title)
                            .width(180.0)
                            .show_ui(ui, |ui| {
                                for (w, h, title) in [
                                    (3840, 2160, "4K · 3840 × 2160"),
                                    (2560, 1440, "1440p · 2560 × 1440"),
                                    (1920, 1080, "1080p · 1920 × 1080"),
                                    (1280, 720, "720p · 1280 × 720"),
                                ] {
                                    if ui
                                        .selectable_label(
                                            self.config.settings.width == w
                                                && self.config.settings.height == h,
                                            title,
                                        )
                                        .clicked()
                                    {
                                        self.config.settings.width = w;
                                        self.config.settings.height = h;
                                    }
                                }
                            });
                    });
                    ui.vertical(|ui| {
                        label(ui, "FRAME RATE");
                        egui::ComboBox::from_id_salt("fps")
                            .selected_text(format!("{} FPS", self.config.settings.fps))
                            .width(110.0)
                            .show_ui(ui, |ui| {
                                for fps in [24, 30, 60, 90, 120, 144, 165, 240] {
                                    ui.selectable_value(
                                        &mut self.config.settings.fps,
                                        fps,
                                        format!("{fps} FPS"),
                                    );
                                }
                            });
                    });
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut self.config.settings.width)
                            .range(1..=8192)
                            .suffix(" px")
                            .speed(8),
                    );
                    ui.label(RichText::new("×").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut self.config.settings.height)
                            .range(1..=8192)
                            .suffix(" px")
                            .speed(8),
                    );
                    ui.label(RichText::new("custom size").size(11.0).color(MUTED));
                });
                label(ui, "VIDEO CODEC");
                ui.horizontal(|ui| {
                    for (value, title) in [("av1", "AV1"), ("hevc", "HEVC"), ("h264", "H.264")] {
                        ui.selectable_value(&mut self.config.settings.codec, value.into(), title);
                    }
                });
                ui.label(RichText::new(match self.config.settings.codec.as_str() {
                "av1" => "Efficient quality. Works in current Firefox and Chromium with AV1 decoding.",
                "hevc" => "Excellent quality and low latency. Browser support varies.",
                _ => "Broad browser support, with more bandwidth for the same quality.",
            }).size(12.0).color(MUTED));
                ui.horizontal(|ui| {
                    label(ui, "BITRATE");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} Mbps", self.config.settings.bitrate / 1000))
                                .color(ACCENT)
                                .strong(),
                        );
                    });
                });
                let mut mbps = self.config.settings.bitrate as f64 / 1000.0;
                ui.scope(|ui| {
                    ui.spacing_mut().slider_width = ui.available_width();
                    ui.add(
                        egui::Slider::new(&mut mbps, 1.0..=150.0)
                            .step_by(1.0)
                            .show_value(false)
                            .trailing_fill(true),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("1 Mbps").small().color(MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("150 Mbps").small().color(MUTED));
                    });
                });
                self.config.settings.bitrate = (mbps * 1000.0).round() as u32;
                label(ui, "Stream password");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.config.stream_password)
                            .password(true)
                            .hint_text("Required for viewers outside Discord")
                            .desired_width(f32::INFINITY),
                    )
                    .lost_focus()
                {
                    self.sync();
                }
                if ui
                    .checkbox(
                        &mut self.config.save_settings,
                        "Save settings for the next stream",
                    )
                    .changed()
                {
                    self.sync();
                }
            },
        );
    }

    fn presets(&mut self, ui: &mut egui::Ui) {
        card(
            ui,
            "",
            "Your presets",
            "One click to set the scene.",
            |ui| {
                ui.horizontal(|ui| {
                    let mut selected = None;
                    egui::ComboBox::from_id_salt("preset")
                        .selected_text(&self.selected_preset)
                        .width(190.0)
                        .show_ui(ui, |ui| {
                            for (i, preset) in self.config.presets.iter().enumerate() {
                                if ui
                                    .selectable_label(
                                        preset.name == self.selected_preset,
                                        &preset.name,
                                    )
                                    .clicked()
                                {
                                    selected = Some(i);
                                }
                            }
                            if self.config.presets.is_empty() {
                                ui.label(RichText::new("No presets yet").color(MUTED));
                            }
                        });
                    if let Some(index) = selected {
                        self.config.settings = self.config.presets[index].settings.clone();
                        self.selected_preset = self.config.presets[index].name.clone();
                        self.app_id = self
                            .config
                            .settings
                            .app_id
                            .map(|n| n.to_string())
                            .unwrap_or_default();
                        self.sync();
                    }
                    if ui
                        .add_enabled(
                            self.config
                                .presets
                                .iter()
                                .any(|p| p.name == self.selected_preset),
                            egui::Button::new("Delete"),
                        )
                        .clicked()
                    {
                        self.config
                            .presets
                            .retain(|p| p.name != self.selected_preset);
                        self.selected_preset = "Custom settings".into();
                        self.sync();
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.preset_name)
                            .hint_text("Give this setup a name")
                            .desired_width(190.0),
                    );
                    if ui
                        .add_enabled(
                            !self.preset_name.trim().is_empty(),
                            egui::Button::new("Save preset"),
                        )
                        .clicked()
                    {
                        let name = self.preset_name.trim().to_string();
                        self.config.presets.retain(|p| p.name != name);
                        self.config.presets.push(Preset {
                            name: name.clone(),
                            settings: self.config.settings.clone(),
                        });
                        self.selected_preset = name;
                        self.preset_name.clear();
                        self.sync();
                    }
                });
            },
        );
    }

    fn sharing(&mut self, ui: &mut egui::Ui) {
        card(
            ui,
            "03",
            "Bring your friends",
            "A private link. A shared moment.",
            |ui| {
                if self.watch_url.is_empty() {
                    ui.label(
                        RichText::new("Your viewing link appears when the stream is ready.")
                            .color(MUTED),
                    );
                } else {
                    ui.horizontal(|ui| {
                        if ui.button("Copy viewing link").clicked() {
                            ui.ctx().copy_text(self.watch_url.clone());
                            self.notice = "Viewing link copied.".into();
                        }
                        ui.hyperlink_to("Open player", &self.watch_url);
                    });
                    ui.label(
                        RichText::new("Anyone with this link can watch until you stop the stream.")
                            .small()
                            .color(MUTED),
                    );
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("DISCORD").size(11.0).color(MUTED).strong());
                    pill(ui, "/stream", Color32::from_rgb(168, 166, 255));
                });
                if ui
                    .checkbox(
                        &mut self.config.allow_discord,
                        "Allow my linked Discord account to start streams",
                    )
                    .changed()
                {
                    self.sync();
                }
                if ui
                    .add_enabled(self.connected, egui::Button::new("Link Discord account"))
                    .clicked()
                {
                    self.action("link");
                }
                if !self.link_code.is_empty() {
                    let command = format!("/linkrelay {}", self.link_code);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&command).monospace().color(ACCENT));
                        if ui.small_button("Copy").clicked() {
                            ui.ctx().copy_text(command.clone());
                        }
                    });
                    ui.label(
                        RichText::new(
                            "Run this command in Discord. The code expires in five minutes.",
                        )
                        .small()
                        .color(MUTED),
                    );
                }
                ui.label(
                    RichText::new("Saved settings or a preset let /stream start immediately.")
                        .small()
                        .color(MUTED),
                );
            },
        );
    }

    fn server(&mut self, ui: &mut egui::Ui) {
        card(
            ui,
            "",
            "Relay connection",
            "Your bridge from Sunshine to the web.",
            |ui| {
                field(
                    ui,
                    "SERVER URL",
                    &mut self.config.server,
                    "https://your-server:18443",
                );
                field(ui, "THIS DEVICE", &mut self.config.device_name, "Gaming PC");
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.connected, egui::Button::new("Connect"))
                        .clicked()
                    {
                        self.notice.clear();
                        self.status = "Connecting…".into();
                        self.send(Command::Connect(self.config.clone()));
                    }
                    if ui
                        .add_enabled(self.connected, egui::Button::new("Disconnect"))
                        .clicked()
                    {
                        self.send(Command::Disconnect);
                        self.connected = false;
                        self.live = false;
                        self.watch_url.clear();
                    }
                });
                egui::CollapsingHeader::new(if self.config.device_token.is_empty() {
                    "Set up this device"
                } else {
                    "Credentials & certificates"
                })
                .default_open(self.config.device_token.is_empty())
                .show(ui, |ui| {
                    field(
                        ui,
                        "TRUSTED CERTIFICATE · OPTIONAL",
                        &mut self.config.certificate,
                        "Path to server CA certificate (.pem)",
                    );
                    label(ui, "Enrollment token");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.enrollment_token)
                            .password(true)
                            .hint_text("Generated on the server admin page")
                            .desired_width(f32::INFINITY),
                    );
                    if ui
                        .add_enabled(
                            !self.enrollment_token.trim().is_empty(),
                            egui::Button::new("Enroll this device"),
                        )
                        .clicked()
                    {
                        self.send(Command::Enroll {
                            config: self.config.clone(),
                            enrollment_token: self.enrollment_token.clone(),
                        });
                        self.enrollment_token.clear();
                    }
                    if !self.config.device_id.is_empty() {
                        ui.label(
                            RichText::new(format!("Device ID: {}", self.config.device_id))
                                .small()
                                .color(MUTED),
                        );
                    }
                    label(ui, "DEVICE TOKEN");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.config.device_token)
                            .password(true)
                            .hint_text("Created by enrollment")
                            .desired_width(f32::INFINITY),
                    );
                });
            },
        );
    }
}

impl eframe::App for Gameroom {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        self.selected_preset = self
            .config
            .presets
            .iter()
            .find(|preset| preset.settings == self.config.settings)
            .map(|preset| preset.name.clone())
            .unwrap_or_else(|| "Custom settings".into());
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        egui::Frame::new().fill(BG).inner_margin(24).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.header(ui);
                    self.hero(ui);
                    if !self.notice.is_empty() {
                        egui::Frame::new()
                            .fill(Color32::from_rgb(49, 39, 26))
                            .corner_radius(10)
                            .inner_margin(12)
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(&self.notice).color(AMBER));
                                    if ui.small_button("Dismiss").clicked() {
                                        self.notice.clear();
                                    }
                                });
                            });
                        ui.add_space(4.0);
                    }
                    ui.columns(2, |columns| {
                        self.source(&mut columns[0]);
                        columns[0].add_space(12.0);
                        self.server(&mut columns[0]);
                        self.quality(&mut columns[1]);
                        columns[1].add_space(12.0);
                        self.presets(&mut columns[1]);
                    });
                    ui.add_space(14.0);
                    self.sharing(ui);
                    ui.add_space(14.0);
                    egui::CollapsingHeader::new("Activity & diagnostics").show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(180.0)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                if self.logs.is_empty() {
                                    ui.label(
                                        RichText::new(
                                            "Connection and stream events will appear here.",
                                        )
                                        .color(MUTED),
                                    );
                                }
                                for line in &self.logs {
                                    ui.label(
                                        RichText::new(line).monospace().size(11.0).color(MUTED),
                                    );
                                }
                            });
                        if ui.small_button("Copy diagnostics").clicked() {
                            ui.ctx().copy_text(
                                self.logs.iter().cloned().collect::<Vec<_>>().join("\n"),
                            );
                        }
                    });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("SUNSHINE → GAMEROOM → YOUR FRIENDS")
                                .size(10.0)
                                .color(MUTED)
                                .extra_letter_spacing(1.0),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new("Read-only viewing · WSS")
                                    .small()
                                    .color(MUTED),
                            );
                        });
                    });
                });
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
    ui.label(
        RichText::new(text)
            .size(10.0)
            .color(MUTED)
            .strong()
            .extra_letter_spacing(0.7),
    );
}
fn field(ui: &mut egui::Ui, title: &str, value: &mut String, hint: &str) {
    label(ui, title);
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
}
fn pill(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.10))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.35)))
        .corner_radius(20)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.0).color(color).strong());
        });
}
fn card(
    ui: &mut egui::Ui,
    number: &str,
    title: &str,
    subtitle: &str,
    body: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(15)
        .inner_margin(20)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if !number.is_empty() {
                    ui.label(RichText::new(number).size(11.0).color(ACCENT).strong());
                }
                ui.label(RichText::new(title).size(18.0).strong());
            });
            ui.label(RichText::new(subtitle).size(12.0).color(MUTED));
            ui.add_space(5.0);
            body(ui);
        });
}
