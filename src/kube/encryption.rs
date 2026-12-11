//! Kubernetes EncryptionConfiguration and authenticated storage records.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use aws_lc_rs::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::store::ObjectKey;

// The leading byte makes older UTF-8 WAL readers fail before they can skip
// encrypted records and compact the WAL. Each record can be versioned.
pub(super) const MARKER: u8 = 0xff;
pub(super) const V1: &[u8] = b"\xfflitek8s:wal:aesgcm:v1:";
const ETCD_ENCRYPTED: &[u8] = b"k8s:enc:";
const ETCD_GCM_V1: &[u8] = b"k8s:enc:aesgcm:v1:";
const NONCE_LEN: usize = 12;

pub(crate) fn validate_backend(path: Option<&Path>, dir: Option<&Path>) -> Result<()> {
    if path.is_some() {
        ensure!(
            dir.is_some(),
            "--encryption-provider-config requires persistent storage (--data-dir)"
        );
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileConfig {
    api_version: String,
    kind: String,
    resources: Vec<ResourceConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResourceConfig {
    resources: Vec<String>,
    providers: Vec<ProviderConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderConfig {
    aesgcm: Option<AesConfig>,
    identity: Option<IdentityConfig>,
    aescbc: Option<serde::de::IgnoredAny>,
    secretbox: Option<serde::de::IgnoredAny>,
    kms: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentityConfig {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AesConfig {
    keys: Vec<KeyConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyConfig {
    name: String,
    secret: String,
}

#[derive(Clone)]
enum Provider {
    Identity,
    AesGcm { name: String, key: Arc<LessSafeKey> },
}

#[derive(PartialEq, Eq, Hash)]
struct Selector {
    resource: String,
    group: String,
}

impl Selector {
    fn parse(input: &str) -> Result<Self> {
        let (resource, group) = input.split_once('.').unwrap_or((input, ""));
        let label = |part: &str| {
            part.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && part
                    .as_bytes()
                    .last()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        };
        ensure!(
            input != "*" && (resource == "*" || label(resource)),
            "invalid resource selector"
        );
        ensure!(
            group.is_empty() || (group == "*" && resource == "*") || group.split('.').all(label),
            "invalid API group in resource selector"
        );
        ensure!(
            !matches!(group, "events.k8s.io" | "extensions"),
            "use the canonical storage resource (use 'events' for Events)"
        );
        ensure!(
            !group.is_empty()
                || !matches!(
                    resource,
                    "apiserveripinfo" | "serviceipallocations" | "servicenodeportallocations"
                ),
            "resource selector must identify a REST API resource"
        );
        Ok(Self {
            resource: resource.into(),
            group: group.into(),
        })
    }

    fn covers(&self, other: &Self) -> bool {
        (self.group == "*" || self.group == other.group)
            && (self.resource == "*" || self.resource == other.resource)
    }
}

#[derive(Clone, Default)]
struct Providers(Vec<Provider>);

impl Providers {
    fn extend(&mut self, providers: &Self) -> Result<()> {
        let mut names = HashSet::new();
        for provider in self.0.iter().chain(&providers.0) {
            if let Provider::AesGcm { name, .. } = provider {
                ensure!(
                    names.insert(name),
                    "duplicate AES-GCM key name for the same resource selector"
                );
            }
        }
        self.0.extend(providers.0.iter().cloned());
        Ok(())
    }
}

pub(super) struct Encryption {
    rules: Vec<(Selector, Providers)>,
    rng: SystemRandom,
}

impl Encryption {
    pub(super) fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("read encryption config {}", path.display()))?;
        Self::parse(&bytes).with_context(|| format!("invalid encryption config {}", path.display()))
    }

    pub(super) fn parse(bytes: &[u8]) -> Result<Self> {
        // A deserialization error can contain the input (including key material).
        let config: FileConfig = serde_yaml::from_slice(bytes).map_err(|error| {
            let position = error.location().map_or(String::new(), |loc| {
                format!(" at line {}, column {}", loc.line(), loc.column())
            });
            anyhow::anyhow!("expected a Kubernetes EncryptionConfiguration{position}")
        })?;
        ensure!(
            config.api_version == "apiserver.config.k8s.io/v1"
                && config.kind == "EncryptionConfiguration",
            "expected apiserver.config.k8s.io/v1 EncryptionConfiguration"
        );
        ensure!(
            !config.resources.is_empty(),
            "at least one resource rule is required"
        );
        let mut rules: Vec<(Selector, Providers)> = Vec::new();
        for (i, rule) in config.resources.into_iter().enumerate() {
            let context = || format!("resources[{i}]");
            let selectors: Vec<_> = rule
                .resources
                .iter()
                .map(|s| Selector::parse(s))
                .collect::<Result<_>>()
                .with_context(context)?;
            ensure!(
                !selectors.is_empty() && !rule.providers.is_empty(),
                "resources[{i}] needs resource selectors and providers"
            );
            for (j, selector) in selectors.iter().enumerate() {
                ensure!(
                    !selectors[..j]
                        .iter()
                        .any(|other| selector.covers(other) || other.covers(selector)),
                    "resources[{i}] has duplicate or overlapping selectors"
                );
            }
            let mut providers = Providers::default();
            for (j, provider) in rule.providers.into_iter().enumerate() {
                ensure!(
                    provider.aescbc.is_none()
                        && provider.secretbox.is_none()
                        && provider.kms.is_none(),
                    "resources[{i}].providers[{j}] must use aesgcm or identity; aescbc, secretbox and kms are unsupported"
                );
                match (provider.aesgcm, provider.identity) {
                    (Some(aes), None) => {
                        ensure!(
                            !aes.keys.is_empty(),
                            "resources[{i}].providers[{j}].aesgcm needs at least one key"
                        );
                        for (k, entry) in aes.keys.into_iter().enumerate() {
                            providers.0.push(entry.compile().with_context(|| {
                                format!("resources[{i}].providers[{j}].aesgcm.keys[{k}]")
                            })?);
                        }
                    }
                    (None, Some(_)) => providers.0.push(Provider::Identity),
                    _ => bail!("resources[{i}].providers[{j}] must contain exactly one provider"),
                }
            }
            // Earlier exact matches can exempt a resource from a later
            // wildcard. Like Kubernetes, repeated exact rules combine providers.
            for selector in selectors {
                let mut repeated = None;
                for (index, (other, _)) in rules.iter().enumerate() {
                    if other.covers(&selector) {
                        ensure!(
                            other == &selector && other.resource != "*",
                            "resources[{i}] is masked by an earlier wildcard"
                        );
                        repeated = Some(index);
                    }
                }
                if let Some(index) = repeated {
                    rules[index].1.extend(&providers).with_context(context)?;
                } else {
                    let mut checked = Providers::default();
                    checked.extend(&providers).with_context(context)?;
                    rules.push((selector, checked));
                }
            }
        }
        Ok(Self {
            rules,
            rng: SystemRandom::new(),
        })
    }

    fn providers(&self, key: &ObjectKey) -> &[Provider] {
        // The API stores both views of an Event. Apply the core Event rule
        // to both copies, as Kubernetes uses core Events in storage.
        let group = if key.group == "events.k8s.io" && key.resource == "events" {
            ""
        } else {
            &key.group
        };
        self.rules
            .iter()
            .find(|(s, _)| {
                (s.group == "*" || s.group == group)
                    && (s.resource == "*" || s.resource == key.resource)
            })
            .map_or(&[], |(_, providers)| providers.0.as_slice())
    }

    pub(super) fn check_plaintext(&self, key: &ObjectKey) -> Result<()> {
        // The empty resource is the WAL's revision-only watermark.
        if !key.resource.is_empty() {
            let providers = self.providers(key);
            ensure!(
                providers.is_empty() || providers.iter().any(|p| matches!(p, Provider::Identity)),
                "plaintext record requires an identity provider for this resource"
            );
        }
        Ok(())
    }

    pub(super) fn encrypts(&self, key: &ObjectKey) -> bool {
        !key.resource.is_empty()
            && matches!(self.providers(key).first(), Some(Provider::AesGcm { .. }))
    }

    pub(super) fn seal_etcd(
        &self,
        key: &ObjectKey,
        path: &[u8],
        object: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        let Some(Provider::AesGcm { name, key: cipher }) = self.providers(key).first() else {
            return Ok(None);
        };
        // Kubernetes authenticates the complete storage key and stores
        // nonce || ciphertext || tag after the provider and key prefixes.
        let prefix = [ETCD_GCM_V1, name.as_bytes(), b":"].concat();
        self.seal_gcm(prefix, cipher, path, object)
            .context("encrypt etcd object")
            .map(Some)
    }

    /// Returns the authenticated object bytes and whether they already use
    /// the current write transform. Borrow legacy plaintext without copying.
    pub(super) fn open_etcd<'a>(
        config: Option<&Self>,
        key: &ObjectKey,
        path: &[u8],
        stored: &'a [u8],
    ) -> Result<(Cow<'a, [u8]>, bool)> {
        if !stored.starts_with(ETCD_ENCRYPTED) {
            if let Some(config) = config {
                config.check_plaintext(key)?;
            }
            let current = !matches!(
                config.and_then(|config| config.providers(key).first()),
                Some(Provider::AesGcm { .. })
            );
            return Ok((Cow::Borrowed(stored), current));
        }
        let payload = stored
            .strip_prefix(ETCD_GCM_V1)
            .context("unsupported etcd encryption provider or record version")?;
        let config = config.context(
            "encrypted etcd data requires --encryption-provider-config with the original keys",
        )?;
        let mut matched = false;
        for (index, provider) in config.providers(key).iter().enumerate() {
            if let Provider::AesGcm { name, key } = provider
                && let Some(sealed) = payload
                    .strip_prefix(name.as_bytes())
                    .and_then(|rest| rest.strip_prefix(b":"))
            {
                matched = true;
                let mut opened = sealed.to_vec();
                if let Ok(cleartext) = open_gcm(key, path, &mut opened) {
                    let len = cleartext.len();
                    opened.truncate(len);
                    return Ok((Cow::Owned(opened), index == 0));
                }
            }
        }
        if matched {
            bail!("encrypted etcd object failed authentication");
        }
        bail!("missing decryption key for encrypted etcd object");
    }

    pub(super) fn seal(
        &self,
        rv: u64,
        key: &ObjectKey,
        obj: Option<&[u8]>,
    ) -> Result<Option<Vec<u8>>> {
        self.seal_in_context(rv, key, obj.unwrap_or(b"null"), b"")
    }

    pub(super) fn seal_in_context(
        &self,
        rv: u64,
        key: &ObjectKey,
        obj: &[u8],
        context: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        if key.resource.is_empty() {
            return Ok(None);
        }
        let Some(Provider::AesGcm { name, key: cipher }) = self.providers(key).first() else {
            return Ok(None);
        };
        let sealed = self
            .seal_gcm(Vec::new(), cipher, &wal_aad(rv, key, name, context)?, obj)
            .context("failed to encrypt WAL record")?;
        let mut line = V1.to_vec();
        serde_json::to_writer(
            &mut line,
            &Envelope {
                rv,
                key,
                name,
                data: STANDARD.encode(sealed),
            },
        )?;
        Ok(Some(line))
    }

    pub(super) fn open_record(
        config: Option<&Self>,
        line: &[u8],
    ) -> Result<(ObjectKey, u64, Option<Value>)> {
        let (key, rv, obj): (_, _, Value) = Self::open_in_context(config, line, b"")?;
        Ok((key, rv, (!obj.is_null()).then_some(obj)))
    }

    pub(super) fn open_in_context<T: DeserializeOwned>(
        config: Option<&Self>,
        line: &[u8],
        context: &[u8],
    ) -> Result<(ObjectKey, u64, T)> {
        let payload = line
            .strip_prefix(V1)
            .context("unsupported WAL encryption record version")?;
        let config = config.context(
            "encrypted WAL requires --encryption-provider-config with the original keys",
        )?;
        let envelope: Envelope<ObjectKey, String> =
            serde_json::from_slice(payload).context("invalid encrypted WAL envelope")?;
        let cipher = config
            .providers(&envelope.key)
            .iter()
            .find_map(|p| match p {
                Provider::AesGcm { name, key } if *name == envelope.name => Some(key),
                _ => None,
            })
            .context("missing decryption key for encrypted WAL record")?;
        let mut sealed = STANDARD
            .decode(&envelope.data)
            .context("invalid encoded WAL ciphertext")?;
        ensure!(
            sealed.len() >= NONCE_LEN + cipher.algorithm().tag_len(),
            "truncated WAL ciphertext"
        );
        let opened = open_gcm(
            cipher,
            &wal_aad(envelope.rv, &envelope.key, &envelope.name, context)?,
            &mut sealed,
        )
        .context("encrypted WAL record failed authentication")?;
        let obj = serde_json::from_slice(opened).context("invalid decrypted storage value")?;
        Ok((envelope.key, envelope.rv, obj))
    }

    fn seal_gcm(
        &self,
        mut buffer: Vec<u8>,
        cipher: &LessSafeKey,
        aad: &[u8],
        data: &[u8],
    ) -> Result<Vec<u8>> {
        let mut nonce = [0; NONCE_LEN];
        self.rng
            .fill(&mut nonce)
            .map_err(|_| anyhow::anyhow!("failed to generate AES-GCM nonce"))?;
        buffer.reserve(NONCE_LEN + data.len() + cipher.algorithm().tag_len());
        buffer.extend_from_slice(&nonce);
        let start = buffer.len();
        buffer.extend_from_slice(data);
        let tag = cipher
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut buffer[start..],
            )
            .map_err(|_| anyhow::anyhow!("AES-GCM seal failed"))?;
        buffer.extend_from_slice(tag.as_ref());
        Ok(buffer)
    }
}

fn open_gcm<'a>(cipher: &LessSafeKey, aad: &[u8], sealed: &'a mut [u8]) -> Result<&'a mut [u8]> {
    let nonce = *sealed
        .first_chunk::<NONCE_LEN>()
        .context("truncated AES-GCM ciphertext")?;
    cipher
        .open_within(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            sealed,
            NONCE_LEN..,
        )
        .map_err(|_| anyhow::anyhow!("AES-GCM authentication failed"))
}

impl KeyConfig {
    fn compile(self) -> Result<Provider> {
        ensure!(
            !self.name.is_empty() && !self.name.chars().any(char::is_control),
            "invalid AES-GCM key name"
        );
        // Kubernetes decodes keys with Go's standard base64 decoder, which
        // ignores CR and LF in wrapped keys and YAML literal blocks.
        let mut encoded = self.secret;
        encoded.retain(|ch| ch != '\r' && ch != '\n');
        let secret = STANDARD
            .decode(encoded)
            .map_err(|_| anyhow::anyhow!("key secret must be valid base64"))?;
        let algorithm = match secret.len() {
            16 => &aead::AES_128_GCM,
            32 => &aead::AES_256_GCM,
            _ => bail!("aesgcm requires a 16- or 32-byte decoded key"),
        };
        let key = UnboundKey::new(algorithm, &secret)
            .map_err(|_| anyhow::anyhow!("failed to initialize AES-GCM key"))?;
        Ok(Provider::AesGcm {
            name: self.name,
            key: Arc::new(LessSafeKey::new(key)),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<K, N> {
    rv: u64,
    key: K,
    name: N,
    data: String,
}

fn wal_aad(rv: u64, key: &ObjectKey, name: &str, context: &[u8]) -> Result<Vec<u8>> {
    let mut data = V1.to_vec();
    // The V1 authenticated field order is independent of the ObjectKey serializer.
    data.extend(serde_json::to_vec(&(
        rv,
        &key.group,
        &key.resource,
        &key.namespace,
        &key.name,
        name,
    ))?);
    if !context.is_empty() {
        data.push(0);
        data.extend_from_slice(context);
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config(resources: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "apiVersion": "apiserver.config.k8s.io/v1", "kind": "EncryptionConfiguration",
            "resources": resources
        }))
        .unwrap()
    }

    fn aes(name: &str, key_len: usize) -> Value {
        json!({ "aesgcm": { "keys": [{ "name": name, "secret": STANDARD.encode(vec![7; key_len]) }] } })
    }

    #[test]
    fn accepts_a_wrapped_aes_key_in_a_yaml_literal_block() {
        let encoded = STANDARD.encode([7; 32]);
        let (first, rest) = encoded.split_at(20);
        let yaml = format!(
            r#"apiVersion: apiserver.config.k8s.io/v1
kind: EncryptionConfiguration
resources:
- resources: [secrets]
  providers:
  - aesgcm:
      keys:
      - name: wrapped
        secret: |
          {first}
          {rest}
"#
        );
        let encryption = Encryption::parse(yaml.as_bytes()).unwrap();
        let key = ObjectKey::new("", "secrets", "default", "wrapped");
        let record = encryption.seal(1, &key, Some(b"{}")).unwrap().unwrap();
        let plain = Encryption::parse(&config(json!([
            { "resources": ["secrets"], "providers": [aes("wrapped", 32)] }
        ])))
        .unwrap();
        assert_eq!(
            Encryption::open_record(Some(&plain), &record).unwrap(),
            (key, 1, Some(json!({})))
        );
    }

    #[test]
    fn resource_rules_match_core_groups_wildcards_and_events() {
        let parsed = Encryption::parse(&config(json!([
            {"resources": ["configmaps"], "providers": [{"identity": {}}]},
            {"resources": ["*."], "providers": [aes("core", 16)]},
            {"resources": ["widgets.example.org"], "providers": [aes("widget", 32)]},
            {"resources": ["*.example.org"], "providers": [{"identity": {}}]},
            {"resources": ["*.*"], "providers": [aes("rest", 32)]},
        ])))
        .unwrap();
        for (group, resource, expected) in [
            ("", "configmaps", None),
            ("", "secrets", Some("core")),
            ("", "events", Some("core")),
            ("events.k8s.io", "events", Some("core")),
            ("example.org", "widgets", Some("widget")),
            ("example.org", "other", None),
            ("apps", "deployments", Some("rest")),
        ] {
            let key = ObjectKey::new(group, resource, "default", "one");
            let sealed = parsed.seal(6, &key, Some(b"{}")).unwrap();
            assert_eq!(sealed.is_some(), expected.is_some());
            if let Some(name) = expected {
                let sealed = sealed.unwrap();
                let header: Envelope<ObjectKey, String> =
                    serde_json::from_slice(&sealed[V1.len()..]).unwrap();
                assert_eq!(header.name, name);
                assert_eq!(
                    Encryption::open_record(Some(&parsed), &sealed).unwrap(),
                    (key, 6, Some(json!({})))
                );
            }
        }
    }

    #[test]
    fn validates_config_without_disclosing_keys() {
        let redacted = "this-must-not-appear";
        let invalid_configs = [
            (json!([]), "at least one resource rule"),
            (
                json!([{"resources": [], "providers": []}]),
                "needs resource selectors and providers",
            ),
            (
                json!([{"resources": ["*"], "providers": [aes("x", 32)]}]),
                "invalid resource selector",
            ),
            (
                json!([{"resources": ["secrets.*"], "providers": [aes("x", 32)]}]),
                "invalid API group",
            ),
            (
                json!([{"resources": ["events.events.k8s.io"], "providers": [aes("x", 32)]}]),
                "canonical storage resource",
            ),
            (
                json!([{"resources": ["secrets", "*."], "providers": [aes("x", 32)]}]),
                "overlapping selectors",
            ),
            (
                json!([{"resources": ["*.*"], "providers": [aes("x", 32)]},
                    {"resources": ["secrets"], "providers": [{"identity": {}}]}]),
                "masked by an earlier wildcard",
            ),
            (
                json!([{"resources": ["secrets"], "providers": [aes("x", 32), aes("x", 32)]}]),
                "duplicate AES-GCM key name",
            ),
            (
                json!([{"resources": ["secrets"], "providers": [aes("", 32)]}]),
                "invalid AES-GCM key name",
            ),
            (
                json!([{"resources": ["secrets"], "providers": [{"aesgcm": {"keys": []}}]}]),
                "at least one key",
            ),
            (
                json!([{"resources": ["secrets"], "providers": [aes("x", 24)]}]),
                "16- or 32-byte",
            ),
            (
                json!([{"resources": ["secrets"], "providers": [{"kms": {}}]}]),
                "unsupported",
            ),
            (
                json!([{"resources": ["secrets"], "providers": [{"identity": {"unknown": redacted}}]}]),
                "expected a Kubernetes EncryptionConfiguration",
            ),
            (
                json!([{"resources": ["secrets"], "providers": [{"aesgcm": {"keys": []}, "identity": {}}]}]),
                "exactly one provider",
            ),
            (
                json!([{"resources": ["secrets"], "providers": [{"aesgcm": {"keys": [{"name": "x", "secret": redacted}]}}]}]),
                "valid base64",
            ),
            (
                json!([{"resources": ["secrets"], "providers": [{"aesgcm": {"keys": [{"name": "x", "secret": {redacted: "x"}}]}}]}]),
                "expected a Kubernetes EncryptionConfiguration",
            ),
        ];
        for (rules, expected) in invalid_configs {
            let error = format!(
                "{:#}",
                Encryption::parse(&config(rules)).err().expect(expected)
            );
            assert!(error.contains(expected), "{error}");
            assert!(!error.contains(redacted));
        }
    }

    #[test]
    fn validates_backend_before_opening_config() {
        let policy = Path::new("unused");
        let dir = tempfile::tempdir().unwrap();
        assert!(
            validate_backend(Some(policy), None)
                .unwrap_err()
                .to_string()
                .contains("--data-dir")
        );
        assert!(validate_backend(Some(policy), Some(dir.path())).is_ok());
    }

    #[test]
    fn etcd_transform_authenticates_the_full_key_and_tracks_stale_providers() -> Result<()> {
        let policy = |providers| {
            Encryption::parse(&config(json!([
                {"resources": ["secrets"], "providers": providers}
            ])))
        };
        let old = policy(json!([aes("old", 32), {"identity": {}}]))?;
        let rotate = policy(json!([aes("new", 16), aes("old", 32)]))?;
        let new = policy(json!([aes("new", 16)]))?;
        let wrong = policy(json!([aes("old", 16)]))?;
        let rollback = policy(json!([{"identity": {}}, aes("new", 16)]))?;
        let key = ObjectKey::new("", "secrets", "default", "secret");
        let path = b"/test/v1/objects//secrets/default/secret";
        let plaintext = br#"{"metadata":{"annotations":{"private":"value"}}}"#;
        let open = |config, stored| Encryption::open_etcd(config, &key, path, stored);

        assert_eq!(
            open(Some(&old), plaintext)?,
            (Cow::Borrowed(&plaintext[..]), false)
        );
        assert!(open(Some(&rotate), plaintext).is_err());
        let old_value = old.seal_etcd(&key, path, plaintext)?.unwrap();
        assert!(old_value.starts_with(b"k8s:enc:aesgcm:v1:old:"));
        assert_ne!(old_value, old.seal_etcd(&key, path, plaintext)?.unwrap());
        assert!(open(None, &old_value).is_err());
        assert!(open(Some(&new), &old_value).is_err());
        assert!(open(Some(&wrong), &old_value).is_err());
        assert!(open(Some(&old), b"k8s:enc:aesgcm:v1:old:").is_err());
        assert!(open(Some(&old), b"k8s:enc:aesgcm:v2:old:").is_err());
        assert!(Encryption::open_etcd(Some(&old), &key, b"/other/path", &old_value).is_err());

        let (cleartext, current) = open(Some(&rotate), &old_value)?;
        assert_eq!(cleartext.as_ref(), plaintext);
        assert!(!current);
        let new_value = rotate.seal_etcd(&key, path, &cleartext)?.unwrap();
        let (cleartext, current) = open(Some(&new), &new_value)?;
        assert_eq!(cleartext.as_ref(), plaintext);
        assert!(current);
        assert!(!open(Some(&rollback), &new_value)?.1);
        assert!(rollback.seal_etcd(&key, path, plaintext)?.is_none());
        let unselected = ObjectKey::new("", "configmaps", "default", "secret");
        assert!(new.seal_etcd(&unselected, path, plaintext)?.is_none());
        assert!(Encryption::open_etcd(Some(&new), &unselected, path, &new_value).is_err());
        Ok(())
    }
}
