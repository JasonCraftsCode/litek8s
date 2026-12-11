//! Expiring invitations for a specific server certificate.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use aws_lc_rs::hmac;
use rustls::pki_types::{CertificateDer, pem::PemObject};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::peer_tls::Identity;
use crate::kube::{join::Token, sa_token::TokenSigner, server::{read_private, write_private}, store::ObjectKey};

const PREFIX: &str = "litek8s-server-v1";

#[derive(Deserialize, Serialize)]
pub(super) struct Invitation {
    pub(super) id: u64,
    name: String,
    fingerprint: String,
    expires: i64,
}

pub(crate) fn write_invitation(data: &Path, name: &str, cert: &Path, lifetime: Duration, output: &Path) -> Result<()> {
    ensure!(super::is_member(data), "server enrollment requires an embedded Raft member's data directory");
    ensure!((30..=3600).contains(&lifetime.as_secs()), "server enrollment lifetime must be between 30 seconds and one hour");
    let certificate = CertificateDer::from_pem_file(cert)?;
    let peer = Identity::from_verified_chain(&[certificate])?;
    ensure!(peer.name == name, "server certificate does not name {name}");
    let signer = TokenSigner::from_key(&read_private(&data.join("sa.key"))?)?;
    let invite = Invitation {
        id: super::sm::rand_u64() >> 1 | 1,
        name: name.to_owned(),
        fingerprint: peer.fingerprint(),
        expires: chrono::Utc::now().timestamp() + lifetime.as_secs() as i64,
    };
    let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&invite)?);
    let key = hmac::Key::new(hmac::HMAC_SHA256, &signer.seed(PREFIX));
    let signature = URL_SAFE_NO_PAD.encode(hmac::sign(&key, payload.as_bytes()).as_ref());
    let ca = crate::kube::tls::stored_ca(data)?;
    write_private(output, Token::format(Some(&ca), &format!("{PREFIX}.{payload}.{signature}")).as_bytes())
}

pub(crate) fn is_invitation(token: &str) -> bool {
    token.starts_with(PREFIX) || token.starts_with("K10")
        && Token::parse(token).is_ok_and(|token| token.secret.starts_with(PREFIX))
}

impl Invitation {
    pub(super) fn verify(signer: &TokenSigner, token: &str, peer: &Identity) -> Result<Self> {
        ensure!(token.len() <= 2048, "invalid server enrollment credential");
        let token = Token::parse(token)?;
        let (payload, signature) = token.secret.strip_prefix(PREFIX).and_then(|token| token.strip_prefix('.'))
            .and_then(|token| token.split_once('.')).context("expected a server enrollment credential")?;
        let key = hmac::Key::new(hmac::HMAC_SHA256, &signer.seed(PREFIX));
        let signature = URL_SAFE_NO_PAD.decode(signature)?;
        hmac::verify(&key, payload.as_bytes(), &signature).map_err(|_| anyhow::anyhow!("invalid server enrollment credential"))?;
        let invite: Self = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload)?)?;
        ensure!(invite.id != 0 && invite.name == peer.name && invite.fingerprint == peer.fingerprint(),
            "the enrollment credential belongs to another server certificate");
        ensure!(invite.expires > chrono::Utc::now().timestamp(), "server enrollment credential has expired");
        Ok(invite)
    }

    pub(super) fn record(&self) -> Value {
        json!({"metadata": {}, "name": self.name, "fingerprint": self.fingerprint, "expires": self.expires})
    }
}

pub(super) fn key(id: u64) -> ObjectKey {
    ObjectKey::new("internal.litek8s.dev", "serverenrollments", "", &id.to_string())
}

pub(super) fn retired_name(name: &str) -> ObjectKey {
    ObjectKey::new("internal.litek8s.dev", "retiredservernames", "", name)
}

pub(super) fn permits(record: &Value, peer: &Identity) -> bool {
    !revoked(record) && record["name"].as_str() == Some(peer.name.as_str())
        && record["fingerprint"].as_str() == Some(peer.fingerprint().as_str())
        && record["expires"].as_i64().is_some_and(|expiry| expiry > chrono::Utc::now().timestamp())
}

pub(super) fn revoked(record: &Value) -> bool {
    record["revoked"].as_bool() == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{CertificateParams, DnType, KeyPair};

    #[test]
    fn invitation_expires_and_is_bound_to_the_enrolled_certificate() -> Result<()> {
        let signer = TokenSigner::load_or_create(None)?;
        let identity = || {
            let key = KeyPair::generate()?;
            let mut cert = CertificateParams::new(Vec::<String>::new())?;
            cert.distinguished_name.push(DnType::CommonName, "system:litek8s:peer:server-2");
            Identity::from_verified_chain(&[cert.self_signed(&key)?.der().clone()])
        };
        let peer = identity()?;
        let now = chrono::Utc::now().timestamp();
        let mut invitation = Invitation { id: 5, name: peer.name.clone(), fingerprint: peer.fingerprint(), expires: now + 60 };
        let token = |invite: &Invitation| -> Result<String> {
            let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(invite)?);
            let key = hmac::Key::new(hmac::HMAC_SHA256, &signer.seed(PREFIX));
            let signature = URL_SAFE_NO_PAD.encode(hmac::sign(&key, payload.as_bytes()));
            Ok(format!("{PREFIX}.{payload}.{signature}"))
        };
        assert!(Invitation::verify(&signer, &token(&invitation)?, &peer).is_ok());
        assert!(Invitation::verify(&signer, &token(&invitation)?, &identity()?).is_err());
        invitation.expires = now - 1;
        assert!(Invitation::verify(&signer, &token(&invitation)?, &peer).is_err());
        Ok(())
    }
}
