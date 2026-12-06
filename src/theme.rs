use eframe::egui::{self, Color32, RichText, Stroke};
use gameroom::model::Theme;

pub const CHOICES: [(Theme, &str); 5] = [
    (Theme::System, "System"),
    (Theme::Theater, "Theater"),
    (Theme::Zelda, "Zelda"),
    (Theme::Dark, "Dark"),
    (Theme::Light, "Light"),
];

#[derive(Default)]
pub struct Appearance {
    applied: Option<(Theme, Theme)>,
    #[cfg(target_os = "linux")]
    portal_events: Option<std::sync::mpsc::Receiver<Option<egui::Theme>>>,
    #[cfg(target_os = "linux")]
    portal_theme: Option<egui::Theme>,
}

impl Appearance {
    pub fn update(&mut self, ctx: &egui::Context, preference: Theme) {
        let system_theme = ctx.system_theme();
        #[cfg(target_os = "linux")]
        let system_theme = {
            if preference == Theme::System {
                let events = self.portal_events.get_or_insert_with(watch_portal);
                for theme in events.try_iter() {
                    self.portal_theme = theme;
                }
            }
            system_theme.or(self.portal_theme)
        };
        let resolved = resolve(preference, system_theme);
        if self.applied != Some((preference, resolved)) {
            apply(ctx, resolved);
            if preference == Theme::System && !cfg!(target_os = "linux") {
                ctx.set_theme(egui::ThemePreference::System);
            }
            self.applied = Some((preference, resolved));
            ctx.request_repaint();
        }
    }

    pub fn primary<'a>(&self, text: &'a str) -> egui::Button<'a> {
        let palette = palette(self.applied.map_or(Theme::Dark, |(_, theme)| theme));
        egui::Button::new(
            RichText::new(text)
                .color(color(palette.on_primary))
                .strong(),
        )
        .fill(color(palette.primary))
    }
}

fn resolve(preference: Theme, system: Option<egui::Theme>) -> Theme {
    match (preference, system) {
        (Theme::System, Some(egui::Theme::Light)) => Theme::Light,
        (Theme::System, _) => Theme::Dark,
        (theme, _) => theme,
    }
}

#[cfg(target_os = "linux")]
fn watch_portal() -> std::sync::mpsc::Receiver<Option<egui::Theme>> {
    let (send, receive) = std::sync::mpsc::channel();
    // winit does not report a system theme on X11. Keep portal I/O off the UI thread.
    let _ = std::thread::Builder::new()
        .name("theme-portal".into())
        .spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                runtime.block_on(watch_portal_settings(&send));
            }
        });
    receive
}

#[cfg(target_os = "linux")]
async fn watch_portal_settings(send: &std::sync::mpsc::Sender<Option<egui::Theme>>) {
    use futures_util::StreamExt;
    use std::time::Duration;
    use zbus::zvariant::{OwnedValue, Value};

    const APPEARANCE: &str = "org.freedesktop.appearance";
    const KEY: &str = "color-scheme";
    fn scheme(value: &Value<'_>) -> Option<egui::Theme> {
        match value {
            Value::Value(value) => scheme(value),
            Value::U32(1) => Some(egui::Theme::Dark),
            Value::U32(2) => Some(egui::Theme::Light),
            _ => None,
        }
    }

    let Ok(Ok((mut changes, initial))) = tokio::time::timeout(Duration::from_secs(3), async {
        let connection = zbus::Connection::session().await?;
        let proxy = zbus::Proxy::new(
            &connection,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
        )
        .await?;
        let changes = proxy.receive_signal("SettingChanged").await?;
        let setting = (APPEARANCE, KEY);
        let initial: Option<OwnedValue> = match proxy.call("ReadOne", &setting).await {
            Ok(value) => Some(value),
            Err(_) => proxy.call("Read", &setting).await.ok(),
        };
        Ok::<_, zbus::Error>((changes, initial))
    })
    .await
    else {
        return;
    };
    if send.send(initial.as_deref().and_then(scheme)).is_err() {
        return;
    }
    while let Some(message) = changes.next().await {
        let body = message.body();
        if let Ok((APPEARANCE, KEY, value)) = body.deserialize::<(&str, &str, Value<'_>)>()
            && send.send(scheme(&value)).is_err()
        {
            break;
        }
    }
    let _ = send.send(None);
}

struct Palette {
    page: u32,
    surface: u32,
    raised: u32,
    hover: u32,
    text: u32,
    muted: u32,
    line: u32,
    accent: u32,
    primary: u32,
    on_primary: u32,
    selection: u32,
    error: u32,
}

// Use the browser player's color tokens from gameroom-server/web/style.css.
fn palette(theme: Theme) -> Palette {
    match theme {
        Theme::Theater => Palette {
            page: 0x100e10,
            surface: 0x191619,
            raised: 0x211b1e,
            hover: 0x302329,
            text: 0xf0e9e7,
            muted: 0xb1a3a6,
            line: 0x34282e,
            accent: 0xd97986,
            primary: 0xa93448,
            on_primary: 0xfff6f5,
            selection: 0x351c23,
            error: 0xf6bac2,
        },
        Theme::Zelda => Palette {
            page: 0x111412,
            surface: 0x1a1f19,
            raised: 0x222a20,
            hover: 0x30382a,
            text: 0xeeeae3,
            muted: 0xa0aa98,
            line: 0x343e2f,
            accent: 0xe4bb77,
            primary: 0xe4bb77,
            on_primary: 0x24271e,
            selection: 0x302c20,
            error: 0xe9bb9a,
        },
        Theme::Dark | Theme::System => Palette {
            page: 0x111214,
            surface: 0x1b1d20,
            raised: 0x25272c,
            hover: 0x32353b,
            text: 0xf0f1f3,
            muted: 0xacb1bb,
            line: 0x33373e,
            accent: 0xc3ccdc,
            primary: 0xd4dbe8,
            on_primary: 0x161a21,
            selection: 0x2a303b,
            error: 0xf6b9c3,
        },
        Theme::Light => Palette {
            page: 0xf5f5f4,
            surface: 0xffffff,
            raised: 0xeeefef,
            hover: 0xe3e5e7,
            text: 0x202125,
            muted: 0x5f626a,
            line: 0xdcdee1,
            accent: 0x8d293d,
            primary: 0x942d42,
            on_primary: 0xfff9f9,
            selection: 0xf8e9ed,
            error: 0x8e2436,
        },
    }
}

fn color(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

fn apply(ctx: &egui::Context, theme: Theme) {
    let palette = palette(theme);
    let (mode, mut visuals) = if theme == Theme::Light {
        (egui::Theme::Light, egui::Visuals::light())
    } else {
        (egui::Theme::Dark, egui::Visuals::dark())
    };
    let text = color(palette.text);
    let line = Stroke::new(1.0, color(palette.line));
    let accent = Stroke::new(1.0, color(palette.accent));
    visuals.override_text_color = Some(text);
    visuals.weak_text_color = Some(color(palette.muted));
    visuals.panel_fill = color(palette.page);
    visuals.window_fill = color(palette.surface);
    visuals.extreme_bg_color = color(palette.raised);
    visuals.faint_bg_color = color(palette.surface);
    visuals.selection.bg_fill = color(palette.selection);
    visuals.selection.stroke = accent;
    visuals.hyperlink_color = accent.color;
    visuals.error_fg_color = color(palette.error);
    visuals.warn_fg_color = color(palette.error);
    for (widget, fill, border) in [
        (&mut visuals.widgets.noninteractive, palette.surface, line),
        (&mut visuals.widgets.inactive, palette.raised, line),
        (&mut visuals.widgets.hovered, palette.hover, accent),
        (&mut visuals.widgets.active, palette.selection, accent),
        (&mut visuals.widgets.open, palette.raised, accent),
    ] {
        widget.bg_fill = color(fill);
        widget.weak_bg_fill = color(fill);
        widget.bg_stroke = border;
        widget.fg_stroke.color = text;
    }
    ctx.set_visuals_of(mode, visuals);
    ctx.set_theme(mode);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_theme_follows_the_desktop_and_falls_back_to_dark() {
        assert_eq!(resolve(Theme::System, None), Theme::Dark);
        assert_eq!(
            resolve(Theme::System, Some(egui::Theme::Light)),
            Theme::Light
        );
        assert_eq!(resolve(Theme::System, Some(egui::Theme::Dark)), Theme::Dark);
        assert_eq!(
            resolve(Theme::Zelda, Some(egui::Theme::Light)),
            Theme::Zelda
        );
    }

    #[test]
    fn profiles_default_to_system_and_keep_the_original_palette_as_zelda() {
        use gameroom::model::Config;

        assert_eq!(
            serde_json::from_str::<Config>("{}").unwrap().theme,
            Theme::System
        );
        assert_eq!(
            serde_json::from_str::<Theme>(r#""classic""#).unwrap(),
            Theme::Zelda
        );
        assert_eq!(
            serde_json::from_str::<Theme>(r#""theater""#).unwrap(),
            Theme::Theater
        );
    }
}
