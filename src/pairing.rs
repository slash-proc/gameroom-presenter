//! Presenter credentials. Keys stay local; the server issues and revokes certificates.
use anyhow::{Context, Result, ensure};
use openssl::{
    hash::MessageDigest,
    pkey::{KeyType, PKey, Private},
    rand::rand_bytes,
    sign::Signer,
    x509::{X509, X509Name, X509Req},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub struct CertificateIdentity {
    pub certificate_pem: String,
    #[serde(default)]
    pub issuer_certificate_pem: Option<String>,
    pub private_key_pem: String,
    pub expires_at: i64,
}
impl std::fmt::Debug for CertificateIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CertificateIdentity")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

pub fn new_request() -> Result<(String, String)> {
    let mut seed = [0u8; 32];
    rand_bytes(&mut seed)?;
    let key = PKey::private_key_from_seed(None, KeyType::ML_DSA_87, None, &seed)?;
    seed.fill(0);
    let mut name = X509Name::builder()?;
    name.append_entry_by_text("CN", "Gameroom presenter")?;
    let mut csr = X509Req::builder()?;
    csr.set_version(0)?;
    csr.set_subject_name(&name.build())?;
    csr.set_pubkey(&key)?;
    csr.sign(&key, MessageDigest::null())?;
    Ok((
        String::from_utf8(key.private_key_to_pem_pkcs8()?)?,
        String::from_utf8(csr.build().to_pem()?)?,
    ))
}

impl CertificateIdentity {
    pub fn key(&self) -> Result<PKey<Private>> {
        let key = PKey::private_key_from_pem(self.private_key_pem.as_bytes())?;
        let certificate = X509::from_pem(self.certificate_pem.as_bytes())?;
        ensure!(
            key.is_a(KeyType::ML_DSA_87),
            "Pairing key must use ML-DSA-87"
        );
        ensure!(
            certificate.public_key()?.public_eq(&key),
            "Pairing certificate does not match the local key"
        );
        if let Some(issuer) = &self.issuer_certificate_pem {
            let mut store = openssl::x509::store::X509StoreBuilder::new()?;
            store.add_cert(X509::from_pem(issuer.as_bytes())?)?;
            let untrusted = openssl::stack::Stack::new()?;
            ensure!(
                openssl::x509::X509StoreContext::new()?.init(
                    &store.build(),
                    &certificate,
                    &untrusted,
                    |context| context.verify_cert()
                )?,
                "Invalid pairing certificate chain"
            );
        }
        Ok(key)
    }
    pub fn fingerprint(&self) -> Result<String> {
        Ok(hex::encode(
            X509::from_pem(self.certificate_pem.as_bytes())?.digest(MessageDigest::sha256())?,
        ))
    }
    pub fn expired(&self) -> bool {
        let Ok(now) = openssl::asn1::Asn1Time::days_from_now(0) else {
            return true;
        };
        let Ok(certificate) = X509::from_pem(self.certificate_pem.as_bytes()) else {
            return true;
        };
        certificate.not_after() <= now || certificate.not_before() > now
    }
    pub fn sign(&self, input: &str) -> Result<String> {
        let bytes = decode_url(input).context("Invalid pairing challenge")?;
        ensure!(bytes.len() <= 65536, "Pairing challenge too large");
        let key = self.key()?;
        let signature = Signer::new_without_digest(&key)?.sign_oneshot_to_vec(&bytes)?;
        Ok(encode_url(&signature))
    }
}

pub fn encode_url(value: &[u8]) -> String {
    openssl::base64::encode_block(value)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}
pub fn decode_url(value: &str) -> Result<Vec<u8>> {
    ensure!(
        value.len() <= 100_000
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Invalid base64url"
    );
    let mut padded = value.replace('-', "+").replace('_', "/");
    while padded.len() % 4 != 0 {
        padded.push('=');
    }
    let bytes = openssl::base64::decode_block(&padded)?;
    ensure!(encode_url(&bytes) == value, "Noncanonical base64url");
    Ok(bytes)
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PairingLifetime {
    pub value: u32,
    pub unit: LifetimeUnit,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LifetimeUnit {
    Minutes,
    Hours,
    Days,
    Weeks,
    Months,
    Years,
}
impl Default for PairingLifetime {
    fn default() -> Self {
        Self {
            value: 5,
            unit: LifetimeUnit::Years,
        }
    }
}
impl PairingLifetime {
    pub fn clamp(&mut self) {
        self.value = self.value.max(1);
        let days = five_year_days_now().unwrap_or(5 * 365);
        let maximum = match self.unit {
            LifetimeUnit::Minutes => days * 24 * 60,
            LifetimeUnit::Hours => days * 24,
            LifetimeUnit::Days => days,
            LifetimeUnit::Weeks => days / 7,
            LifetimeUnit::Months => 60,
            LifetimeUnit::Years => 5,
        };
        if self.value > maximum {
            *self = Self::default();
        }
    }
}

fn five_year_days_now() -> Option<u32> {
    let now = openssl::asn1::Asn1Time::days_from_now(0).ok()?;
    let text = now.as_ref().to_string();
    let fields: Vec<_> = text.split_whitespace().collect();
    let month_name = *fields.first()?;
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|m| *m == month_name)? as u32
        + 1;
    Some(five_year_days(
        fields.get(3)?.parse().ok()?,
        month,
        fields.get(1)?.parse().ok()?,
    ))
}
fn five_year_days(year: u32, month: u32, day: u32) -> u32 {
    fn ordinal(year: u32, month: u32, day: u32) -> u32 {
        let previous = year - 1;
        let before_month =
            [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][month as usize - 1];
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        previous * 365 + previous / 4 - previous / 100 + previous / 400 + before_month + day - 1
            + u32::from(leap && month > 2)
    }
    let end_day = if month == 2 && day == 29 { 28 } else { day };
    ordinal(year + 5, month, end_day) - ordinal(year, month, day)
}

#[cfg(test)]
pub(crate) fn test_identity() -> CertificateIdentity {
    let (private_key_pem, _) = new_request().unwrap();
    let key = PKey::private_key_from_pem(private_key_pem.as_bytes()).unwrap();
    let mut name = X509Name::builder().unwrap();
    name.append_entry_by_text("CN", "Disposable pairing test")
        .unwrap();
    let name = name.build();
    let mut certificate = X509::builder().unwrap();
    certificate.set_version(2).unwrap();
    certificate.set_subject_name(&name).unwrap();
    certificate.set_issuer_name(&name).unwrap();
    certificate.set_pubkey(&key).unwrap();
    certificate
        .set_not_before(&openssl::asn1::Asn1Time::days_from_now(0).unwrap())
        .unwrap();
    certificate
        .set_not_after(&openssl::asn1::Asn1Time::days_from_now(1).unwrap())
        .unwrap();
    certificate.sign(&key, MessageDigest::null()).unwrap();
    CertificateIdentity {
        certificate_pem: String::from_utf8(certificate.build().to_pem().unwrap()).unwrap(),
        issuer_certificate_pem: None,
        private_key_pem,
        expires_at: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn certificate_request_uses_ml_dsa_and_proves_key_possession() {
        let (key, csr) = new_request().unwrap();
        let key = PKey::private_key_from_pem(key.as_bytes()).unwrap();
        let csr = X509Req::from_pem(csr.as_bytes()).unwrap();
        assert!(key.is_a(KeyType::ML_DSA_87));
        assert!(csr.verify(&key).unwrap());
        let bytes = [0, 255, 254, 1, 128];
        assert_eq!(decode_url(&encode_url(&bytes)).unwrap(), bytes);
        assert!(decode_url("bad=").is_err());
        assert!(decode_url("_").is_err());
    }
    #[test]
    fn lifetime_above_five_years_returns_to_five_years() {
        assert_eq!(five_year_days(2026, 12, 8), 1826);
        assert_eq!(five_year_days(2024, 2, 29), 1826);
        assert_eq!(five_year_days(2096, 3, 1), 1825);
        let mut lifetime = PairingLifetime {
            value: 61,
            unit: LifetimeUnit::Months,
        };
        lifetime.clamp();
        assert_eq!(lifetime, PairingLifetime::default());
        lifetime = PairingLifetime {
            value: 3,
            unit: LifetimeUnit::Hours,
        };
        lifetime.clamp();
        assert_eq!(lifetime.value, 3);
    }
}
