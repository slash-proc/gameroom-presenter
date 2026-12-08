//! Server origin validation and credentials for one control and media session.
use crate::model::Config;
use anyhow::{Context, Result, ensure};
use url::Url;

pub fn server_origin(value: &str) -> Result<String> {
    let url = Url::parse(value).context("Enter a valid server URL")?;
    ensure!(
        url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "Use an HTTPS server origin without a path, query, or credentials"
    );
    Ok(url.origin().ascii_serialization())
}

#[derive(Clone)]
pub(crate) struct ServerSession {
    pub origin: String,
    pub device_id: String,
    pub token: String,
    pub identity: Option<crate::pairing::CertificateIdentity>,
    pub http: reqwest::Client,
    pub tls: native_tls::TlsConnector,
}

impl ServerSession {
    pub fn new(config: &Config) -> Result<Self> {
        let origin = server_origin(&config.server)?;
        ensure!(
            config.enrolled_for_selected_server(),
            "Enroll this presenter with the selected server first"
        );
        if config.identity.is_none() {
            return Err(AuthFailure("pairing_required".into()).into());
        }
        Ok(Self {
            origin,
            device_id: config.device_id.clone(),
            token: config.device_token.clone(),
            identity: config.identity.clone(),
            http: config.http()?,
            tls: config.tls()?,
        })
    }

    pub fn ws_url(&self, path: &str) -> Result<Url> {
        let mut url = Url::parse(&self.origin)?;
        url.set_scheme("wss")
            .map_err(|_| anyhow::anyhow!("Invalid server origin"))?;
        url.set_path(path);
        Ok(url)
    }

    pub async fn authorization(&self, path: &str) -> Result<String> {
        let Some(identity) = &self.identity else {
            return Ok(format!("Bearer {}", self.token));
        };
        if identity.expired() {
            return Err(AuthFailure("credential_expired".into()).into());
        }
        let response = self.http.post(format!("{}/api/presenter/auth/challenge", self.origin))
            .json(&serde_json::json!({"device_id":self.device_id,"certificate_fingerprint":identity.fingerprint()?,"path":path})).send().await?;
        let challenge = response_json(response).await?;
        let id = challenge["challenge_id"]
            .as_str()
            .context("Missing pairing challenge ID")?;
        let input = challenge["signing_input"]
            .as_str()
            .context("Missing pairing challenge input")?;
        let signature = identity.sign(input)?;
        let response = self
            .http
            .post(format!("{}/api/presenter/auth/prove", self.origin))
            .json(&serde_json::json!({"challenge_id":id,"signature":signature}))
            .send()
            .await?;
        let proof = response_json(response).await?;
        let grant = proof["upgrade_token"]
            .as_str()
            .filter(|t| !t.is_empty())
            .context("Missing connection grant")?;
        Ok(format!("GameroomGrantV1 {grant}"))
    }
}

#[derive(Debug)]
pub(crate) struct AuthFailure(pub String);
impl AuthFailure {
    pub fn terminal(&self) -> bool {
        matches!(
            self.0.as_str(),
            "credential_expired" | "credential_revoked" | "pairing_required"
        )
    }
}
impl std::fmt::Display for AuthFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reason = match self.0.as_str() {
            "credential_expired" => "Pairing expired",
            "credential_revoked" => "Pairing revoked",
            "pairing_required" => "Certificate pairing required",
            _ => "Pairing authentication failed",
        };
        write!(f, "{reason}. Run /gameroom in Discord and pair again.")
    }
}
impl std::error::Error for AuthFailure {}

pub(crate) async fn response_json(response: reqwest::Response) -> Result<serde_json::Value> {
    let status = response.status();
    let bytes = response.bytes().await?;
    ensure!(bytes.len() <= 128 * 1024, "Server response too large");
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).context("Invalid server response")?;
    if !status.is_success() {
        let code = value["error"].as_str().unwrap_or("authentication_failed");
        let failure = AuthFailure(code.into());
        if failure.terminal() || matches!(code, "invalid_challenge" | "invalid_grant") {
            return Err(failure.into());
        }
        anyhow::bail!(
            "{}",
            value["message"]
                .as_str()
                .unwrap_or("Server rejected the request")
        );
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_presenter_token_cannot_replace_certificate_pairing() {
        let config = Config {
            server: "https://watch.example.com".into(),
            enrollment_origin: Some("https://watch.example.com".into()),
            device_id: "old-device".into(),
            device_token: "old-presenter-token".into(),
            ..Config::default()
        };
        let error = ServerSession::new(&config).err().unwrap();
        assert_eq!(
            error.downcast_ref::<AuthFailure>().unwrap().0,
            "pairing_required"
        );
    }

    #[test]
    fn an_enrolled_credential_stays_with_its_original_origin() {
        let mut config = Config {
            server: "https://watch.example.com:443/".into(),
            device_id: "presenter".into(),
            device_token: "test-credential".into(),
            identity: Some(crate::pairing::test_identity()),
            enrollment_origin: Some("https://watch.example.com".into()),
            ..Config::default()
        };
        let session = ServerSession::new(&config).unwrap();
        config.server = "https://other.example.com".into();
        assert!(ServerSession::new(&config).is_err());
        assert_eq!(
            session.ws_url("/ingest/room").unwrap().as_str(),
            "wss://watch.example.com/ingest/room"
        );
    }
}
