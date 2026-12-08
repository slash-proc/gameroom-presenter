//! Sunshine's authenticated pairing and launch protocol. Media stays native.
use crate::model::{Settings, directory};
use anyhow::{Context, Result, bail, ensure};
use openssl::{
    asn1::Asn1Time,
    bn::BigNum,
    hash::MessageDigest,
    pkey::{PKey, Private},
    rsa::Rsa,
    sign::{Signer, Verifier},
    symm::{Cipher, Crypter, Mode},
    x509::{X509, X509NameBuilder},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
static IDENTITY_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Debug)]
pub struct PairingRequired;
impl std::fmt::Display for PairingRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pair with Sunshine first")
    }
}
impl std::error::Error for PairingRequired {}

pub struct Sunshine {
    host: String,
    path: PathBuf,
    unique_id: String,
    cert: X509,
    key: PKey<Private>,
    server: Option<X509>,
    https_port: u16,
}
pub struct Launch {
    pub version: String,
    pub rtsp: String,
    pub codec_mask: String,
    pub key: String,
    pub iv: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Application {
    pub id: u32,
    pub title: String,
}
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0; N];
    openssl::rand::rand_bytes(&mut b)?;
    Ok(b)
}
pub fn generate_pairing_pin() -> Result<String> {
    loop {
        let value = u16::from_be_bytes(random::<2>()?);
        // Rejection sampling keeps all four-digit PINs equally likely.
        if value < 60_000 {
            return Ok(format!("{:04}", value % 10_000));
        }
    }
}
fn fields(text: &str) -> Result<HashMap<String, String>> {
    let doc = roxmltree::Document::parse(text)?;
    let root = doc.root_element();
    if matches!(root.attribute("status_code"), Some("401" | "403")) {
        return Err(PairingRequired.into());
    }
    ensure!(
        root.attribute("status_code").unwrap_or("200") == "200",
        "Sunshine: {}",
        root.attribute("status_message").unwrap_or("request failed")
    );
    Ok(root
        .children()
        .filter(|n| n.is_element())
        .map(|n| (n.tag_name().name().into(), n.text().unwrap_or("").into()))
        .collect())
}
fn field<'a>(f: &'a HashMap<String, String>, name: &str, default: &'a str) -> &'a str {
    f.get(name).map(String::as_str).unwrap_or(default)
}

pub fn host_address(host: &str) -> Result<String> {
    ensure!(
        !host.contains('/') && !host.contains('@'),
        "Enter a Sunshine hostname or IP address"
    );
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    ensure!(
        !host.is_empty() && !host.chars().any(char::is_whitespace),
        "Enter a Sunshine hostname or IP address"
    );
    Ok(host.into())
}
fn host_directory(root: &Path, host: &str) -> Result<PathBuf> {
    let host = host_address(host)?;
    let safe = hex::encode(openssl::sha::sha256(host.as_bytes()));
    Ok(root.join(&safe[..16]))
}
pub fn has_saved_pairing(host: &str) -> bool {
    host_directory(&directory().join("pairing"), host)
        .is_ok_and(|path| path.join("sunshine.crt").is_file() && path.join("client.key").is_file())
}
pub fn saved_hosts() -> Result<Vec<String>> {
    read_saved_hosts(&directory().join("pairing"))
}
pub fn remove_pairing(host: &str) -> Result<()> {
    let _lock = IDENTITY_WRITE
        .lock()
        .map_err(|_| anyhow::anyhow!("Pairing identity writer is unavailable"))?;
    remove_pairing_at(&directory().join("pairing"), host)
}
fn remove_pairing_at(root: &Path, host: &str) -> Result<()> {
    let path = host_directory(root, host)?;
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
fn read_saved_hosts(root: &Path) -> Result<Vec<String>> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error.into()),
    };
    let mut hosts = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir()
            || !entry.path().join("sunshine.crt").is_file()
            || !entry.path().join("client.key").is_file()
        {
            continue;
        }
        let Ok(host) = std::fs::read_to_string(entry.path().join("host")) else {
            continue;
        };
        let Ok(host) = host_address(&host) else {
            continue;
        };
        if host_directory(root, &host)? == entry.path() {
            hosts.push(host);
        }
    }
    hosts.sort();
    hosts.dedup();
    Ok(hosts)
}

impl Sunshine {
    pub fn new(host: &str) -> Result<Self> {
        let _lock = IDENTITY_WRITE
            .lock()
            .map_err(|_| anyhow::anyhow!("Pairing identity writer is unavailable"))?;
        let host = host_address(host)?;
        let path = host_directory(&directory().join("pairing"), &host)?;
        std::fs::create_dir_all(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(directory(), std::fs::Permissions::from_mode(0o700))?;
        }
        let valid_identity = (|| -> Result<bool> {
            let key = PKey::private_key_from_pem(&std::fs::read(path.join("client.key"))?)?;
            let cert = X509::from_pem(&std::fs::read(path.join("client.crt"))?)?;
            Ok(cert.public_key()?.public_eq(&key))
        })()
        .unwrap_or(false);
        if !valid_identity {
            let key = PKey::from_rsa(Rsa::generate(2048)?)?;
            let mut name = X509NameBuilder::new()?;
            name.append_entry_by_text("CN", "Gameroom relay")?;
            let name = name.build();
            let mut cert = X509::builder()?;
            cert.set_version(2)?;
            let serial = BigNum::from_slice(&random::<16>()?)?.to_asn1_integer()?;
            cert.set_serial_number(&serial)?;
            cert.set_subject_name(&name)?;
            cert.set_issuer_name(&name)?;
            cert.set_pubkey(&key)?;
            cert.set_not_before(Asn1Time::days_from_now(0)?.as_ref())?;
            cert.set_not_after(Asn1Time::days_from_now(3650)?.as_ref())?;
            cert.sign(&key, MessageDigest::sha256())?;
            std::fs::write(path.join("client.key"), key.private_key_to_pem_pkcs8()?)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(
                    path.join("client.key"),
                    std::fs::Permissions::from_mode(0o600),
                )?;
            }
            std::fs::write(path.join("client.crt"), cert.build().to_pem()?)?;
        }
        if !path.join("unique-id").exists() {
            std::fs::write(path.join("unique-id"), hex::encode(random::<8>()?))?;
        }
        if path.join("sunshine.crt").is_file() {
            std::fs::write(path.join("host"), &host)?;
        }
        Ok(Self {
            host: host.into(),
            unique_id: std::fs::read_to_string(path.join("unique-id"))?
                .trim()
                .into(),
            cert: X509::from_pem(&std::fs::read(path.join("client.crt"))?)?,
            key: PKey::private_key_from_pem(&std::fs::read(path.join("client.key"))?)?,
            server: std::fs::read(path.join("sunshine.crt"))
                .ok()
                .map(|b| X509::from_pem(&b))
                .transpose()?,
            path,
            https_port: 47984,
        })
    }
    async fn request(
        &self,
        action: &str,
        secure: bool,
        params: Vec<(&str, String)>,
    ) -> Result<HashMap<String, String>> {
        let mut builder = reqwest::Client::builder()
            .tls_backend_native()
            .timeout(std::time::Duration::from_secs(120));
        if secure {
            let server = self
                .server
                .as_ref()
                .context("Pair this computer with Sunshine first")?;
            let pkcs = openssl::pkcs12::Pkcs12::builder()
                .name("Gameroom")
                .pkey(&self.key)
                .cert(&self.cert)
                .build2("")?
                .to_der()?;
            builder = builder
                .identity(reqwest::Identity::from_pkcs12_der(&pkcs, "")?)
                .tls_certs_only([reqwest::Certificate::from_pem(&server.to_pem()?)?])
                .danger_accept_invalid_hostnames(true)
                .tls_info(true);
        }
        let client = builder.build()?;
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let base = format!(
            "{}://{}:{}/{}",
            if secure { "https" } else { "http" },
            host,
            if secure { self.https_port } else { 47989 },
            action
        );
        let mut p = vec![
            ("uniqueid", self.unique_id.clone()),
            ("uuid", uuid::Uuid::new_v4().to_string()),
        ];
        p.extend(params);
        let response = client
            .get(base)
            .query(&p)
            .send()
            .await
            .context("Cannot reach Sunshine")?;
        if matches!(response.status().as_u16(), 401 | 403) {
            return Err(PairingRequired.into());
        }
        let response = response.error_for_status()?;
        if secure {
            let actual = response
                .extensions()
                .get::<reqwest::tls::TlsInfo>()
                .and_then(|i| i.peer_certificate())
                .context("Sunshine did not provide its TLS certificate")?;
            if !openssl::memcmp::eq(actual, &self.server.as_ref().unwrap().to_der()?) {
                return Err(PairingRequired.into());
            }
        }
        fields(&response.text().await?)
    }
    async fn step(
        &self,
        params: Vec<(&str, String)>,
        secure: bool,
    ) -> Result<HashMap<String, String>> {
        let mut p = vec![
            ("devicename", "Gameroom relay".into()),
            ("updateState", "1".into()),
        ];
        p.extend(params);
        let reply = self.request("pair", secure, p).await?;
        ensure!(
            field(&reply, "paired", "0") == "1",
            "Sunshine declined pairing"
        );
        Ok(reply)
    }
    pub async fn is_paired(&mut self) -> Result<bool> {
        if self.server.is_none() {
            return Ok(false);
        }
        let info = self.request("serverinfo", false, vec![]).await?;
        self.https_port = field(&info, "HttpsPort", "47984").parse()?;
        let info = match self.request("serverinfo", true, vec![]).await {
            Ok(info) => info,
            Err(error) if error.is::<PairingRequired>() => return Ok(false),
            Err(error) => return Err(error),
        };
        Ok(field(&info, "PairStatus", "0") == "1")
    }

    pub async fn pair(&mut self, pin: &str) -> Result<()> {
        ensure!(
            pin.len() == 4 && pin.bytes().all(|c| c.is_ascii_digit()),
            "Pairing PIN must contain four digits"
        );
        let info = self.request("serverinfo", false, vec![]).await?;
        self.https_port = field(&info, "HttpsPort", "47984").parse()?;
        let salt = random::<16>()?;
        let mut material = salt.to_vec();
        material.extend_from_slice(pin.as_bytes());
        let aes = openssl::sha::sha256(&material);
        let crypt = |data: &[u8], mode: Mode| -> Result<Vec<u8>> {
            let mut c = Crypter::new(Cipher::aes_128_ecb(), mode, &aes[..16], None)?;
            c.pad(false);
            let mut out = vec![0; data.len() + 16];
            let n = c.update(data, &mut out)?;
            let m = c.finalize(&mut out[n..])?;
            out.truncate(n + m);
            Ok(out)
        };
        let r = self
            .step(
                vec![
                    ("phrase", "getservercert".into()),
                    ("salt", hex::encode(salt)),
                    ("clientcert", hex::encode(self.cert.to_pem()?)),
                ],
                false,
            )
            .await?;
        let pem = hex::decode(field(&r, "plaincert", ""))?;
        let server = X509::from_pem(&pem)?;
        let challenge = random::<16>()?;
        let r = self
            .step(
                vec![(
                    "clientchallenge",
                    hex::encode(crypt(&challenge, Mode::Encrypt)?),
                )],
                false,
            )
            .await?;
        let decoded = crypt(
            &hex::decode(field(&r, "challengeresponse", ""))?,
            Mode::Decrypt,
        )?;
        ensure!(decoded.len() == 48, "Invalid Sunshine challenge");
        let secret = random::<16>()?;
        let mut data = decoded[32..].to_vec();
        data.extend_from_slice(self.cert.signature().as_slice());
        data.extend_from_slice(&secret);
        let r = self
            .step(
                vec![(
                    "serverchallengeresp",
                    hex::encode(crypt(&openssl::sha::sha256(&data), Mode::Encrypt)?),
                )],
                false,
            )
            .await?;
        let proof = hex::decode(field(&r, "pairingsecret", ""))?;
        ensure!(proof.len() == 272, "Invalid Sunshine pairing proof");
        let public = server.public_key()?;
        let mut verify = Verifier::new(MessageDigest::sha256(), &public)?;
        verify.update(&proof[..16])?;
        ensure!(
            verify.verify(&proof[16..])?,
            "Sunshine pairing signature is invalid"
        );
        let mut expected = challenge.to_vec();
        expected.extend_from_slice(server.signature().as_slice());
        expected.extend_from_slice(&proof[..16]);
        ensure!(
            openssl::memcmp::eq(&openssl::sha::sha256(&expected), &decoded[..32]),
            "Pairing PIN did not match"
        );
        let mut sign = Signer::new(MessageDigest::sha256(), &self.key)?;
        sign.update(&secret)?;
        let mut signed = secret.to_vec();
        signed.extend_from_slice(&sign.sign_to_vec()?);
        self.step(vec![("clientpairingsecret", hex::encode(signed))], false)
            .await?;
        self.server = Some(server);
        self.step(vec![("phrase", "pairchallenge".into())], true)
            .await?;
        std::fs::write(self.path.join("sunshine.crt"), pem)?;
        std::fs::write(self.path.join("host"), &self.host)?;
        Ok(())
    }
    pub async fn launch(&mut self, s: &Settings, launch_params: &str) -> Result<Launch> {
        s.validate()?;
        let info = self.request("serverinfo", true, vec![]).await?;
        self.https_port = field(&info, "HttpsPort", "47984").parse()?;
        if field(&info, "PairStatus", "0") != "1" {
            return Err(PairingRequired.into());
        }
        let mask: u32 = field(&info, "ServerCodecModeSupport", "1").parse()?;
        let required = match s.codec.as_str() {
            "hevc" => 0x100,
            "av1" => 0x10000,
            _ => 1,
        };
        ensure!(
            mask & required != 0,
            "Sunshine does not advertise {} support",
            s.codec
        );
        let app = if let Some(id) = s.app_id {
            id
        } else {
            self.desktop_app().await?
        };
        let key = random::<16>()?;
        let mut iv = [0u8; 16];
        iv[..4].copy_from_slice(&random::<4>()?);
        let mut p: Vec<(String, String)> =
            url::form_urlencoded::parse(launch_params.trim_start_matches(['?', '&']).as_bytes())
                .into_owned()
                .collect();
        p.extend(
            [
                ("appid", app.to_string()),
                ("mode", format!("{}x{}x{}", s.width, s.height, s.fps)),
                ("additionalStates", "1".into()),
                ("sops", "0".into()),
                ("rikey", hex::encode(key)),
                (
                    "rikeyid",
                    u32::from_be_bytes(iv[..4].try_into()?).to_string(),
                ),
                ("localAudioPlayMode", "1".into()),
                ("surroundAudioInfo", ((3 << 16) | 2).to_string()),
                ("remoteControllersBitmap", "0".into()),
                ("gcmap", "0".into()),
                ("continuousAudio", "1".into()),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v)),
        );
        let action = if field(&info, "currentgame", "0") != "0" {
            "resume"
        } else {
            "launch"
        };
        let reply = self
            .request(
                action,
                true,
                p.iter().map(|(k, v)| (k.as_str(), v.clone())).collect(),
            )
            .await?;
        if field(&reply, "gamesession", field(&reply, "resume", "0")) == "0" {
            bail!("Sunshine could not start the stream")
        }
        Ok(Launch {
            version: field(&info, "appversion", "7.1.431.0").into(),
            rtsp: field(
                &reply,
                "sessionUrl0",
                &format!("rtsp://{}:48010", self.host),
            )
            .into(),
            codec_mask: mask.to_string(),
            key: hex::encode(key),
            iv: hex::encode(iv),
        })
    }
    pub async fn applications(&self) -> Result<Vec<Application>> {
        // App records include repeated elements; retain the XML rather than flattening.
        let server = self.server.as_ref().context("Pair with Sunshine first")?;
        let pkcs = openssl::pkcs12::Pkcs12::builder()
            .pkey(&self.key)
            .cert(&self.cert)
            .build2("")?
            .to_der()?;
        let client = reqwest::Client::builder()
            .tls_backend_native()
            .timeout(std::time::Duration::from_secs(30))
            .identity(reqwest::Identity::from_pkcs12_der(&pkcs, "")?)
            .tls_certs_only([reqwest::Certificate::from_pem(&server.to_pem()?)?])
            .danger_accept_invalid_hostnames(true)
            .tls_info(true)
            .build()?;
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let response = client
            .get(format!("https://{}:{}/applist", host, self.https_port))
            .query(&[
                ("uniqueid", self.unique_id.clone()),
                ("uuid", uuid::Uuid::new_v4().to_string()),
            ])
            .send()
            .await?
            .error_for_status()?;
        let actual = response
            .extensions()
            .get::<reqwest::tls::TlsInfo>()
            .and_then(|info| info.peer_certificate())
            .context("Sunshine did not provide its TLS certificate")?;
        ensure!(
            openssl::memcmp::eq(actual, &server.to_der()?),
            "Sunshine certificate changed; pair again"
        );
        let xml = response.text().await?;
        parse_applications(&xml)
    }

    async fn desktop_app(&self) -> Result<u32> {
        self.applications()
            .await?
            .into_iter()
            .find(|app| app.title.eq_ignore_ascii_case("Desktop"))
            .map(|app| app.id)
            .context("No Desktop entry is configured in Sunshine; choose an application")
    }
}

fn parse_applications(xml: &str) -> Result<Vec<Application>> {
    let doc = roxmltree::Document::parse(xml)?;
    let root = doc.root_element();
    ensure!(
        root.attribute("status_code").unwrap_or("200") == "200",
        "Sunshine rejected the application list"
    );
    let mut apps = vec![];
    for app in doc.descendants().filter(|n| n.has_tag_name("App")) {
        let value = |name| {
            app.children()
                .find(|n| n.has_tag_name(name))
                .and_then(|n| n.text())
                .unwrap_or("")
        };
        if let Ok(id) = value("ID").parse::<u32>() {
            apps.push(Application {
                id,
                title: value("AppTitle").to_string(),
            });
        }
    }
    Ok(apps)
}

#[cfg(test)]
mod tests {
    #[test]
    fn saved_host_catalog_requires_matching_identity_and_pin() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("build/tests")
            .join(format!("sunshine-hosts-{}", uuid::Uuid::new_v4()));
        for host in ["gaming-pc", "192.0.2.10", "unpaired-pc"] {
            let path = super::host_directory(&root, host).unwrap();
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("host"), host).unwrap();
            std::fs::write(path.join("client.key"), b"fixture").unwrap();
            if host != "unpaired-pc" {
                std::fs::write(path.join("sunshine.crt"), b"fixture").unwrap();
            }
        }
        assert_eq!(
            super::read_saved_hosts(&root).unwrap(),
            ["192.0.2.10", "gaming-pc"]
        );
        std::fs::write(
            super::host_directory(&root, "gaming-pc")
                .unwrap()
                .join("host"),
            "wrong-pc",
        )
        .unwrap();
        assert_eq!(super::read_saved_hosts(&root).unwrap(), ["192.0.2.10"]);
        super::remove_pairing_at(&root, "192.0.2.10").unwrap();
        assert!(super::read_saved_hosts(&root).unwrap().is_empty());
        assert!(!super::host_directory(&root, "192.0.2.10").unwrap().exists());
        assert!(super::host_directory(&root, "gaming-pc").unwrap().exists());
        super::remove_pairing_at(&root, "192.0.2.10").unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn denied_pairing_is_distinct_from_other_sunshine_errors() {
        for status in [401, 403] {
            let error = super::fields(&format!(r#"<root status_code="{status}"/>"#)).unwrap_err();
            assert!(error.is::<super::PairingRequired>());
        }
        assert!(
            !super::fields(r#"<root status_code="500"/>"#)
                .unwrap_err()
                .is::<super::PairingRequired>()
        );
    }
    #[test]
    fn application_list_keeps_all_names_and_ids() {
        let apps = super::parse_applications(r#"<root status_code="200"><App><ID>10</ID><AppTitle>Desktop</AppTitle></App><App><ID>20</ID><AppTitle>Game &amp; Tools</AppTitle></App><App><ID>30</ID><AppTitle>Steam</AppTitle></App></root>"#).unwrap();
        assert_eq!(
            apps.iter()
                .map(|app| (app.id, app.title.as_str()))
                .collect::<Vec<_>>(),
            [(10, "Desktop"), (20, "Game & Tools"), (30, "Steam")]
        );
        assert!(super::parse_applications(r#"<root status_code="401"/>"#).is_err());
    }
}
