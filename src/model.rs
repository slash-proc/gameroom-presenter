use serde::{Deserialize, Serialize};
use std::path::PathBuf;
static CONFIG_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
static DIRECTORY_MIGRATION: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            app_id: None,
            width: 3840,
            height: 2160,
            fps: 120,
            bitrate: 60000,
            codec: "av1".into(),
        }
    }
}
impl Settings {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.host.is_empty(), "Enter the Sunshine address");
        anyhow::ensure!(
            (1..=8192).contains(&self.width) && (1..=8192).contains(&self.height),
            "Invalid resolution"
        );
        anyhow::ensure!((1..=240).contains(&self.fps), "FPS must be 1–240");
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub settings: Settings,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server: String,
    pub certificate: String,
    pub device_id: String,
    pub device_token: String,
    pub device_name: String,
    pub settings: Settings,
    pub save_settings: bool,
    pub stream_password: String,
    pub allow_discord: bool,
    pub presets: Vec<Preset>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            server: "https://localhost:18443".into(),
            certificate: String::new(),
            device_id: String::new(),
            device_token: String::new(),
            device_name: "My PC".into(),
            settings: Settings::default(),
            save_settings: false,
            stream_password: String::new(),
            allow_discord: true,
            presets: vec![],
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
        // Older local launchers continue to find the same data after migration.
        #[cfg(unix)]
        {
            let target = std::fs::canonicalize(&new).unwrap_or_else(|_| new.clone());
            let _ = std::os::unix::fs::symlink(target, &old);
        }
    }
    new
}
impl Config {
    pub fn load() -> Self {
        std::fs::read(directory().join("client.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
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
        let temporary = directory().join("client.json.new");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        use std::io::Write;
        let mut file = options.open(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(temporary, directory().join("client.json"))?;
        Ok(())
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
            .timeout(std::time::Duration::from_secs(30));
        if !self.certificate.trim().is_empty() {
            builder = builder.add_root_certificate(reqwest::Certificate::from_pem(
                &std::fs::read(&self.certificate)?,
            )?);
        }
        Ok(builder.build()?)
    }
    pub fn ws_url(&self, path: &str) -> anyhow::Result<String> {
        let mut url = url::Url::parse(&self.server)?;
        anyhow::ensure!(url.scheme() == "https", "Use an https:// server URL");
        url.set_scheme("wss")
            .map_err(|_| anyhow::anyhow!("Invalid server URL"))?;
        url.set_path(path);
        url.set_query(None);
        url.set_fragment(None);
        Ok(url.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_limits() {
        Settings::default().validate().unwrap();
        let mut s = Settings::default();
        s.fps = 0;
        assert!(s.validate().is_err());
        assert_eq!(
            Config::default().ws_url("/control").unwrap(),
            "wss://localhost:18443/control"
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
