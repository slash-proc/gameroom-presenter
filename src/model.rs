use serde::{Deserialize, Serialize};
use std::path::PathBuf;
static CONFIG_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
static DIRECTORY_MIGRATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub const MAX_CAPTURE_DIMENSION: u32 = 8192;
pub const MAX_CAPTURE_FPS: u32 = 240;
// Capture sources are stored locally, separately from video-only presets.
pub const LOCAL_CAPTURE_HOST: &str = "local://desktop";
pub const LOCAL_WINDOW_PREFIX: &str = "local://window/";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub host: String,
    pub app_id: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    pub codec: String,
    pub transmit_discord_audio: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            host: LOCAL_CAPTURE_HOST.into(),
            app_id: None,
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate: 60000,
            codec: "h264".into(),
            transmit_discord_audio: false,
        }
    }
}
impl Settings {
    pub fn is_local(&self) -> bool {
        self.host == LOCAL_CAPTURE_HOST || self.window_target().is_some()
    }

    pub fn window_target(&self) -> Option<&str> {
        self.host.strip_prefix(LOCAL_WINDOW_PREFIX)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.host.is_empty(), "Enter the Sunshine address");
        self.video_settings().validate()?;
        if self.is_local() {
            anyhow::ensure!(
                self.window_target().is_none_or(|target| !target.is_empty()),
                "Choose an application window"
            );
            anyhow::ensure!(
                self.width % 2 == 0 && self.height % 2 == 0,
                "Local capture needs even width and height"
            );
        }
        Ok(())
    }
    pub fn video_settings(&self) -> VideoSettings {
        VideoSettings {
            width: self.width,
            height: self.height,
            fps: self.fps,
            bitrate: self.bitrate,
            codec: self.codec.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VideoSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    pub codec: String,
}
impl Default for VideoSettings {
    fn default() -> Self {
        Settings::default().video_settings()
    }
}
impl VideoSettings {
    pub fn apply_to(&self, settings: &mut Settings) {
        settings.width = self.width;
        settings.height = self.height;
        settings.fps = self.fps;
        settings.bitrate = self.bitrate;
        settings.codec = self.codec.clone();
    }
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            (1..=MAX_CAPTURE_DIMENSION).contains(&self.width)
                && (1..=MAX_CAPTURE_DIMENSION).contains(&self.height),
            "Invalid resolution"
        );
        anyhow::ensure!(
            (1..=MAX_CAPTURE_FPS).contains(&self.fps),
            "FPS must be 1–{MAX_CAPTURE_FPS}"
        );
        anyhow::ensure!(
            (1000..=300000).contains(&self.bitrate),
            "Bitrate must be 1–300 Mbps"
        );
        anyhow::ensure!(
            ["h264", "hevc", "av1"].contains(&self.codec.as_str()),
            "Unknown codec"
        );
        Ok(())
    }
}

/// Returns the OS computer name, falling back to `"My PC"`.
pub fn default_device_name() -> String {
    #[cfg(windows)]
    let raw = std::env::var("COMPUTERNAME").ok();
    #[cfg(not(windows))]
    let raw = std::env::var("HOSTNAME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok());
    raw.as_deref()
        .and_then(normalized_device_name)
        .unwrap_or_else(|| "My PC".into())
}

/// Trims and bounds a computer name to the server's 1–80 character limit.
pub fn normalized_device_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(80).collect())
}

/// A 32-character URL-safe password with 192 bits of random entropy.
pub fn generate_stream_password() -> anyhow::Result<String> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut random = [0u8; 32];
    openssl::rand::rand_bytes(&mut random)?;
    // Each six-bit value is equally likely; 256 is a multiple of 64.
    Ok(random
        .iter()
        .map(|byte| ALPHABET[(byte & 63) as usize] as char)
        .collect())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub settings: VideoSettings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    #[serde(rename = "classic", alias = "zelda")]
    Zelda,
    Dark,
    Light,
    #[serde(other)]
    Theater,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub sunshine_host: String,
    pub sunshine_hosts: Vec<String>,
    pub theme: Theme,
    pub server: String,
    pub certificate: String,
    pub device_id: String,
    pub device_token: String,
    pub identity: Option<crate::pairing::CertificateIdentity>,
    pub pairing_lifetime: crate::pairing::PairingLifetime,
    pub servers: Vec<ServerPairing>,
    pub enrollment_origin: Option<String>,
    pub device_name: String,
    pub settings: Settings,
    pub save_settings: bool,
    pub stream_password: String,
    pub allow_discord: bool,
    pub presets: Vec<Preset>,
    pub selected_video_preset: Option<String>,
    pub announcement_selection: Option<AnnouncementSelection>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            sunshine_host: "127.0.0.1".into(),
            sunshine_hosts: vec![],
            theme: Theme::default(),
            server: "https://localhost:18443".into(),
            certificate: String::new(),
            device_id: String::new(),
            device_token: String::new(),
            identity: None,
            pairing_lifetime: crate::pairing::PairingLifetime::default(),
            servers: vec![],
            enrollment_origin: None,
            device_name: default_device_name(),
            settings: Settings::default(),
            save_settings: false,
            stream_password: generate_stream_password().unwrap_or_default(),
            allow_discord: true,
            presets: vec![],
            selected_video_preset: None,
            announcement_selection: None,
        }
    }
}
pub fn directory() -> PathBuf {
    std::env::var_os("GAMEROOM_DATA")
        // Existing launch scripts can keep using their old explicit location.
        .or_else(|| std::env::var_os("SCREENROOM_DATA"))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let (new, old) = if let Some(base) = std::env::var_os("LOCALAPPDATA") {
                let base = PathBuf::from(base);
                (base.join("Gameroom"), base.join("Screenroom"))
            } else if let Some(base) = std::env::var_os("XDG_CONFIG_HOME") {
                let base = PathBuf::from(base);
                (base.join("gameroom"), base.join("screenroom"))
            } else if let Some(base) = std::env::var_os("HOME") {
                let base = PathBuf::from(base).join(".config");
                (base.join("gameroom"), base.join("screenroom"))
            } else {
                (
                    PathBuf::from("gameroom-data"),
                    PathBuf::from("screenroom-data"),
                )
            };
            migrate_directory(new, old)
        })
}

fn migrate_directory(new: PathBuf, old: PathBuf) -> PathBuf {
    let _lock = DIRECTORY_MIGRATION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !new.exists() && old.is_dir() {
        // A rename keeps credentials, permissions, and presets intact. If a
        // previous client still holds the directory open, reuse it for now.
        if std::fs::rename(&old, &new).is_err() {
            return old;
        }
    }
    new
}
impl Config {
    fn read(path: &std::path::Path) -> anyhow::Result<Option<Self>> {
        use anyhow::Context;
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => {
                return Err(error).with_context(|| format!("Cannot read {}", path.display()));
            }
        };
        let mut config: Self = serde_json::from_slice(&bytes)
            .with_context(|| format!("Invalid profile at {}", path.display()))?;
        // Existing profiles stored the URL and credential side by side.
        if config.enrollment_origin.is_none() && config.has_credentials() {
            config.enrollment_origin = Some(crate::connection::server_origin(&config.server)?);
        }
        config.remember_server();
        config.discover_sunshine_hosts();
        if config.stream_password.is_empty() {
            config.stream_password = generate_stream_password().unwrap_or_default();
        }
        if config.device_name.trim().is_empty() || config.device_name == "My PC" {
            config.device_name = default_device_name();
        }
        // Import source addresses from old full-capture presets before their
        // retired source fields are discarded by the video-only schema.
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if let Some(presets) = value["presets"].as_array() {
                for preset in presets {
                    if let Some(host) = preset["settings"]["host"].as_str()
                        && crate::sunshine::has_saved_pairing(host)
                    {
                        config.remember_sunshine_host(host);
                    }
                }
            }
        }
        Ok(Some(config))
    }

    pub fn load() -> anyhow::Result<Self> {
        Ok(Self::load_saved()?.unwrap_or_default())
    }

    pub fn load_saved() -> anyhow::Result<Option<Self>> {
        Self::read(&directory().join("client.json"))
    }
    pub fn save(&self) -> anyhow::Result<()> {
        let _lock = CONFIG_WRITE
            .lock()
            .map_err(|_| anyhow::anyhow!("Configuration writer is unavailable"))?;
        std::fs::create_dir_all(directory())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(directory(), std::fs::Permissions::from_mode(0o700))?;
        }
        let target = directory().join("client.json");
        // Preserve unreadable or damaged profiles so the user can recover them.
        Self::read(&target)?;
        let temporary = target.with_extension(format!("{}.new", uuid::Uuid::new_v4()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        use std::io::Write;
        let result = (|| {
            let mut file = options.open(&temporary)?;
            let mut saved = self.clone();
            saved.remember_server();
            file.write_all(&serde_json::to_vec_pretty(&saved)?)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temporary, target)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(temporary);
        }
        result
    }
    pub fn tls(&self) -> anyhow::Result<native_tls::TlsConnector> {
        let mut builder = native_tls::TlsConnector::builder();
        if !self.certificate.trim().is_empty() {
            builder.add_root_certificate(native_tls::Certificate::from_pem(&std::fs::read(
                &self.certificate,
            )?)?);
        }
        Ok(builder.build()?)
    }
    pub fn http(&self) -> anyhow::Result<reqwest::Client> {
        let mut builder = reqwest::Client::builder()
            .tls_backend_native()
            .timeout(std::time::Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none());
        if !self.certificate.trim().is_empty() {
            builder = builder.add_root_certificate(reqwest::Certificate::from_pem(
                &std::fs::read(&self.certificate)?,
            )?);
        }
        Ok(builder.build()?)
    }
    pub fn enrolled_for_selected_server(&self) -> bool {
        self.has_credentials()
            && crate::connection::server_origin(&self.server)
                .is_ok_and(|origin| self.enrollment_origin.as_deref() == Some(origin.as_str()))
    }
    pub fn has_credentials(&self) -> bool {
        self.identity.is_some() || !self.device_token.is_empty()
    }
    pub fn remember_sunshine_host(&mut self, host: &str) -> bool {
        let Ok(host) = crate::sunshine::host_address(host) else {
            return false;
        };
        if self.sunshine_hosts.contains(&host) {
            return false;
        }
        self.sunshine_hosts.push(host);
        true
    }
    pub fn discover_sunshine_hosts(&mut self) {
        for host in crate::sunshine::saved_hosts().unwrap_or_default() {
            self.remember_sunshine_host(&host);
        }
        let candidates = [self.sunshine_host.clone(), self.settings.host.clone()];
        for host in candidates {
            if crate::sunshine::has_saved_pairing(&host) {
                self.remember_sunshine_host(&host);
            }
        }
    }
    pub fn remember_server(&mut self) {
        if !self.enrolled_for_selected_server() {
            return;
        }
        let origin = self.enrollment_origin.clone().unwrap();
        let profile = ServerPairing {
            origin: origin.clone(),
            certificate: self.certificate.clone(),
            device_id: self.device_id.clone(),
            device_token: self.device_token.clone(),
            identity: self.identity.clone(),
            device_name: self.device_name.clone(),
            announcement_selection: self.announcement_selection.clone(),
        };
        if let Some(existing) = self.servers.iter_mut().find(|p| p.origin == origin) {
            *existing = profile;
        } else {
            self.servers.push(profile);
        }
    }
    pub fn select_server(&mut self, origin: &str) -> anyhow::Result<()> {
        self.remember_server();
        let profile = self
            .servers
            .iter()
            .find(|p| p.origin == origin)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Unknown saved server"))?;
        self.server = profile.origin.clone();
        self.enrollment_origin = Some(profile.origin);
        self.certificate = profile.certificate;
        self.device_id = profile.device_id;
        self.device_token = profile.device_token;
        self.identity = profile.identity;
        self.device_name = profile.device_name;
        self.announcement_selection = profile.announcement_selection;
        Ok(())
    }
    pub fn remove_server(&mut self, origin: &str) {
        self.servers.retain(|server| server.origin != origin);
        if self.enrollment_origin.as_deref() == Some(origin) {
            self.server.clear();
            self.certificate.clear();
            self.device_id.clear();
            self.device_token.clear();
            self.identity = None;
            self.enrollment_origin = None;
            self.announcement_selection = None;
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerPairing {
    pub origin: String,
    pub certificate: String,
    pub device_id: String,
    pub device_token: String,
    pub identity: Option<crate::pairing::CertificateIdentity>,
    pub device_name: String,
    #[serde(default)]
    pub announcement_selection: Option<AnnouncementSelection>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnnouncementSelection {
    pub guild_id: String,
    pub channel_id: Option<String>,
}
impl AnnouncementSelection {
    pub fn destination(&self) -> Option<AnnouncementDestination> {
        self.channel_id
            .as_ref()
            .map(|channel_id| AnnouncementDestination {
                guild_id: self.guild_id.clone(),
                channel_id: channel_id.clone(),
            })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnnouncementDestination {
    pub guild_id: String,
    pub channel_id: String,
}
#[derive(Clone, Debug, Deserialize)]
pub struct AnnouncementChannel {
    pub id: String,
    pub name: String,
}
#[derive(Clone, Debug, Deserialize)]
pub struct AnnouncementGuild {
    pub id: String,
    pub name: String,
    pub channels: Vec<AnnouncementChannel>,
}

#[cfg(test)]
mod tests {
    #[test]
    fn last_announcement_selection_round_trips_per_backend_without_session_history() {
        let mut config = super::Config {
            server: "https://first.test".into(),
            enrollment_origin: Some("https://first.test".into()),
            device_token: "first-token".into(),
            announcement_selection: Some(super::AnnouncementSelection {
                guild_id: "a".into(),
                channel_id: Some("123".into()),
            }),
            ..Default::default()
        };
        config.remember_server();
        config.server = "https://second.test".into();
        config.enrollment_origin = Some(config.server.clone());
        config.device_token = "second-token".into();
        config.announcement_selection = Some(super::AnnouncementSelection {
            guild_id: "b".into(),
            channel_id: None,
        });
        config.remember_server();
        let mut restored: super::Config =
            serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        restored.select_server("https://first.test").unwrap();
        assert_eq!(
            restored.announcement_selection,
            Some(super::AnnouncementSelection {
                guild_id: "a".into(),
                channel_id: Some("123".into())
            })
        );
        restored.select_server("https://second.test").unwrap();
        assert_eq!(
            restored.announcement_selection,
            Some(super::AnnouncementSelection {
                guild_id: "b".into(),
                channel_id: None
            })
        );
        restored.remove_server("https://second.test");
        assert!(restored.announcement_selection.is_none());

        // Profiles written before this feature still deserialize.
        let mut profile = serde_json::to_value(&config.servers[0]).unwrap();
        profile
            .as_object_mut()
            .unwrap()
            .remove("announcement_selection");
        let old_profile: super::ServerPairing = serde_json::from_value(profile).unwrap();
        assert!(old_profile.announcement_selection.is_none());
    }

    #[test]
    fn deleting_active_server_does_not_restore_it_when_remembering_profiles() {
        let mut config = super::Config {
            server: "https://watch.test".into(),
            enrollment_origin: Some("https://watch.test".into()),
            device_id: "device".into(),
            device_token: "secret".into(),
            ..Default::default()
        };
        config.remember_server();
        config.remove_server("https://watch.test");
        config.remember_server();
        assert!(config.servers.is_empty());
        assert!(!config.has_credentials());
        assert!(config.device_id.is_empty());
        assert!(config.server.is_empty());
        assert!(config.enrollment_origin.is_none());
    }
    #[test]
    fn legacy_presets_become_video_only_and_leave_the_source_unchanged() {
        let preset: super::Preset = serde_json::from_value(serde_json::json!({"name":"Fast HEVC","settings":{"host":"first-pc","app_id":22,"width":1920,"height":1200,"fps":120,"bitrate":30000,"codec":"hevc"}})).unwrap();
        let mut settings = super::Settings {
            host: "second-pc".into(),
            app_id: Some(33),
            ..Default::default()
        };
        preset.settings.apply_to(&mut settings);
        assert_eq!(settings.host, "second-pc");
        assert_eq!(settings.app_id, Some(33));
        assert_eq!(settings.video_settings(), preset.settings);
        let encoded = serde_json::to_value(preset).unwrap();
        assert!(encoded["settings"].get("host").is_none());
        assert!(encoded["settings"].get("app_id").is_none());
    }
    #[test]
    fn saved_servers_keep_credentials_scoped_when_switching() {
        let mut config = super::Config {
            server: "https://first.test".into(),
            enrollment_origin: Some("https://first.test".into()),
            device_id: "first".into(),
            device_token: "first-secret".into(),
            ..Default::default()
        };
        config.remember_server();
        config.server = "https://second.test".into();
        config.enrollment_origin = Some(config.server.clone());
        config.device_id = "second".into();
        config.device_token = "second-secret".into();
        config.select_server("https://first.test").unwrap();
        assert_eq!(config.device_token, "first-secret");
        config.select_server("https://second.test").unwrap();
        assert_eq!(config.device_id, "second");
        assert_eq!(config.device_token, "second-secret");
        assert_eq!(config.servers.len(), 2);
        assert!(config.select_server("https://unknown.test").is_err());
        assert_eq!(config.device_token, "second-secret");
    }
    #[test]
    fn local_settings_round_trip_through_existing_server_fields() {
        let local = super::Settings::default();
        assert!(local.is_local());
        local.validate().unwrap();
        let encoded = serde_json::to_value(&local).unwrap();
        let decoded: super::Settings = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, local);
        let remote: super::Settings =
            serde_json::from_value(serde_json::json!({"host":"127.0.0.1", "codec":"av1"})).unwrap();
        assert!(!remote.is_local()); // Existing local Sunshine installations stay remote sources.
        let mut odd = local;
        odd.width = 1919;
        assert!(odd.validate().is_err());
        for target in ["picker", "windows/1234/42", "x11/abcd/42"] {
            let settings = Settings {
                host: format!("{LOCAL_WINDOW_PREFIX}{target}"),
                ..Settings::default()
            };
            settings.validate().unwrap();
            assert!(settings.is_local());
            let decoded: Settings =
                serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
            assert_eq!(decoded.window_target(), Some(target));
        }
        assert!(
            Settings {
                host: LOCAL_WINDOW_PREFIX.into(),
                ..Settings::default()
            }
            .validate()
            .is_err()
        );
    }
    use super::*;
    #[test]
    fn legacy_profile_binds_credentials_and_invalid_profile_is_reported() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("build/tmp")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("client.json");
        std::fs::write(
            &path,
            br#"{"server":"https://watch.example.com:443/","device_token":"test"}"#,
        )
        .unwrap();
        assert_eq!(
            Config::read(&path)
                .unwrap()
                .unwrap()
                .enrollment_origin
                .as_deref(),
            Some("https://watch.example.com")
        );
        std::fs::write(&path, b"incomplete profile").unwrap();
        assert!(Config::read(&path).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn generated_passwords_are_long_url_safe_and_fresh() {
        let first = generate_stream_password().unwrap();
        let second = generate_stream_password().unwrap();
        assert_eq!(first.len(), 32);
        assert_eq!(second.len(), 32);
        assert!(
            first
                .bytes()
                .chain(second.bytes())
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        );
        assert_ne!(first, second);
    }

    #[test]
    fn defaults_and_limits() {
        Settings::default().validate().unwrap();
        let mut s = Settings::default();
        s.fps = 0;
        assert!(s.validate().is_err());
        assert_eq!(
            crate::connection::server_origin(&Config::default().server).unwrap(),
            "https://localhost:18443"
        );
    }

    #[test]
    fn rename_preserves_pairing_and_settings() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("build/tmp")
            .join(uuid::Uuid::new_v4().to_string());
        let old = root.join("screenroom");
        let new = root.join("gameroom");
        std::fs::create_dir_all(old.join("pairing/host")).unwrap();
        std::fs::write(old.join("client.json"), b"saved settings and device token").unwrap();
        std::fs::write(
            old.join("pairing/host/client.key"),
            b"existing private identity",
        )
        .unwrap();
        assert_eq!(migrate_directory(new.clone(), old.clone()), new);
        assert_eq!(
            std::fs::read(new.join("client.json")).unwrap(),
            b"saved settings and device token"
        );
        assert_eq!(
            std::fs::read(new.join("pairing/host/client.key")).unwrap(),
            b"existing private identity"
        );
        assert_eq!(migrate_directory(new.clone(), old), new);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rename_does_not_replace_an_existing_profile() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("build/tmp")
            .join(uuid::Uuid::new_v4().to_string());
        let old = root.join("screenroom");
        let new = root.join("gameroom");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(old.join("client.json"), b"old").unwrap();
        std::fs::write(new.join("client.json"), b"new").unwrap();
        assert_eq!(migrate_directory(new.clone(), old.clone()), new);
        assert_eq!(std::fs::read(new.join("client.json")).unwrap(), b"new");
        assert_eq!(std::fs::read(old.join("client.json")).unwrap(), b"old");
        std::fs::remove_dir_all(root).unwrap();
    }
}
