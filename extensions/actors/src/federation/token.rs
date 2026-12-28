use super::*;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::Jwk};
use serde_json::Value;

#[derive(Default)]
pub(super) struct Keys {
    entries: BTreeMap<String, (Algorithm, DecodingKey)>,
    observed_at: u64,
    revision: u64,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    Single(String),
    List(Vec<String>),
}

#[derive(Deserialize)]
struct Actor {
    iss: Option<String>,
    sub: String,
    // A nested prior actor describes history. Never search the chain for
    // another subject whose grant would pass.
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: Audience,
    client_id: String,
    azp: Option<String>,
    scope: String,
    jti: String,
    iat: u64,
    exp: u64,
    nbf: Option<u64>,
    act: Option<Actor>,
    acr: Option<String>,
    amr: Option<Vec<String>>,
    auth_time: Option<u64>,
    token_use: Option<String>,
    cnf: Option<Value>,
}

pub(super) struct Subject {
    pub subject: String,
    pub actor: Option<String>,
    pub client: String,
    pub issued_at: u64,
    pub assurance_until: Option<u64>,
    expires_at: u64,
    key_revision: u64,
}

impl Keys {
    pub fn replace(&mut self, revision: u64, observed_at: u64, raw: &[u8]) -> Result<()> {
        ensure!(
            revision > self.revision && observed_at >= self.observed_at,
            "stale_key_set"
        );
        // A newer authenticated snapshot supersedes the old signing set even
        // when parsing fails. Never continue accepting a possibly revoked key.
        self.entries.clear();
        self.revision = revision;
        self.observed_at = observed_at;
        ensure!(raw.len() <= 131072, "oversize_key_set");
        #[derive(Deserialize)]
        struct Set {
            keys: Vec<Value>,
        }
        let set: Set =
            serde_json::from_slice(raw).map_err(|_| anyhow::anyhow!("invalid_key_set"))?;
        ensure!(set.keys.len() <= 64, "too_many_keys");
        let mut entries = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for value in set.keys {
            let kid = value["kid"]
                .as_str()
                .filter(|s| valid(s))
                .context("missing_key_id")?
                .to_owned();
            ensure!(seen.insert(kid.clone()), "ambiguous_key_id");
            ensure!(
                value.get("d").is_none() && value.get("k").is_none(),
                "private_key_material"
            );
            if value.get("use").is_some_and(|v| v != "sig")
                || value
                    .get("key_ops")
                    .is_some_and(|v| v != &serde_json::json!(["verify"]))
            {
                continue;
            }
            // Ignore unsupported public key families in a mixed set. A
            // token referencing one always fails without a fallback key.
            let length = |field: &str| value[field].as_str().map_or(0, str::len);
            let algorithm = match value["alg"].as_str() {
                Some("ES256")
                    if value["kty"] == "EC"
                        && value["crv"] == "P-256"
                        && length("x") == 43
                        && length("y") == 43 =>
                {
                    Algorithm::ES256
                }
                Some("EdDSA")
                    if value["kty"] == "OKP" && value["crv"] == "Ed25519" && length("x") == 43 =>
                {
                    Algorithm::EdDSA
                }
                Some("RS256")
                    if value["kty"] == "RSA"
                        && (342..=1366).contains(&length("n"))
                        && value["e"] == "AQAB" =>
                {
                    Algorithm::RS256
                }
                _ => continue,
            };
            let jwk: Jwk = serde_json::from_value(value).context("invalid_public_key")?;
            entries.insert(kid, (algorithm, DecodingKey::from_jwk(&jwk)?));
        }
        ensure!(!entries.is_empty(), "no_supported_signing_key");
        self.entries = entries;
        Ok(())
    }

    pub fn expiry(&self, config: &Registration, subject: &Subject, now: u64) -> Result<u64> {
        ensure!(
            subject.key_revision == self.revision
                && subject.issued_at <= now
                && now < subject.expires_at
                && fresh(self.observed_at, config.max_key_age, now),
            "expired_token_or_keys"
        );
        Ok(subject
            .expires_at
            .min(self.observed_at.saturating_add(config.max_key_age)))
    }

    pub fn verify(
        &self,
        config: &Registration,
        bearer: &str,
        resource: Resource,
        action: Action,
        now: u64,
    ) -> Result<Subject> {
        ensure!(
            bearer.len() <= 16384
                && bearer
                    .split_once('.')
                    .is_some_and(|(header, _)| header.len() <= 2048),
            "oversize_or_invalid_token"
        );
        let invalid = |_| anyhow::anyhow!("invalid_access_token");
        let header = decode_header(bearer).map_err(invalid)?;
        ensure!(
            matches!(header.typ.as_deref(), Some("at+jwt" | "application/at+jwt"))
                && header.crit.is_none()
                && header.jwk.is_none()
                && header.jku.is_none()
                && header.x5c.is_none()
                && header.x5u.is_none()
                && header.cty.is_none()
                && header.enc.is_none()
                && header.zip.is_none()
                && header.extras.is_empty(),
            "unsupported_token_profile"
        );
        let (algorithm, key) = self
            .entries
            .get(header.kid.as_deref().context("missing_key_id")?)
            .context("unknown_signing_key")?;
        ensure!(header.alg == *algorithm, "wrong_signing_algorithm");
        let audience = config.audience(resource);
        let mut validation = Validation::new(*algorithm);
        validation.set_required_spec_claims(&["iss", "sub", "exp", "aud"]);
        validation.set_issuer(&[&config.issuer]);
        validation.set_audience(&[audience]);
        validation.validate_nbf = true;
        validation.leeway = 0;
        let claims = decode::<Claims>(bearer, key, &validation)
            .map_err(invalid)?
            .claims;
        let exact = match claims.aud {
            Audience::Single(a) => a == audience,
            Audience::List(a) => a.len() == 1 && a[0] == audience,
        };
        ensure!(
            exact
                && claims.iss == config.issuer
                && valid(&claims.sub)
                && valid(&claims.jti)
                && claims
                    .azp
                    .as_ref()
                    .is_none_or(|client| client == &claims.client_id)
                && claims
                    .token_use
                    .as_deref()
                    .is_none_or(|usage| usage == "access")
                && claims.cnf.is_none()
                && claims.iat <= now
                && now < claims.exp
                && claims.nbf.is_none_or(|at| at <= now),
            "invalid_access_token"
        );
        let scopes: BTreeSet<_> = claims.scope.split(' ').collect();
        ensure!(
            scopes.contains(action.scope(config.scope_format))
                && scopes.iter().all(|scope| {
                    matches!(*scope, "openid" | "profile" | "email")
                        || config.scope_format == ScopeFormat::Colon && *scope == "groups"
                        || [Action::Read, Action::Propose, Action::Review]
                            .iter()
                            .any(|action| action.scope(config.scope_format) == *scope)
                }),
            "scope_denied"
        );
        if let Some(actor) = &claims.act {
            ensure!(
                valid(&actor.sub) && actor.iss.as_ref().is_none_or(|iss| iss == &config.issuer),
                "wrong_actor_issuer"
            );
        }
        let assurance_until = claims
            .auth_time
            .filter(|at| {
                *at <= claims.iat
                    && claims.acr.as_ref() == Some(&config.assurance_context)
                    && claims
                        .amr
                        .as_ref()
                        .is_some_and(|methods| methods.iter().any(|method| method == "webauthn"))
            })
            .map(|at| at.saturating_add(300));
        Ok(Subject {
            subject: claims.sub,
            actor: claims.act.map(|act| act.sub),
            client: claims.client_id,
            issued_at: claims.iat,
            expires_at: claims.exp,
            key_revision: self.revision,
            assurance_until,
        })
    }
}
