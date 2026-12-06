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
    pub tls: native_tls::TlsConnector,
}

impl ServerSession {
    pub fn new(config: &Config) -> Result<Self> {
        let origin = server_origin(&config.server)?;
        ensure!(
            config.enrolled_for_selected_server(),
            "Enroll this presenter with the selected server first"
        );
        Ok(Self {
            origin,
            device_id: config.device_id.clone(),
            token: config.device_token.clone(),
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_enrolled_credential_stays_with_its_original_origin() {
        let mut config = Config {
            server: "https://watch.example.com:443/".into(),
            device_id: "presenter".into(),
            device_token: "test-credential".into(),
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
