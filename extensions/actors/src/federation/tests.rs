//! Synthetic issuer with ephemeral signing keys, no network and no account.
use super::*;
use Action::{Propose, Read, Review};
use Resource::{Api, Mcp};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, get_current_timestamp, jwk::Jwk};
use serde_json::{Value, json};

const ISSUER: &str = "https://issuer.example";
const API: &str = "https://actors.example/v1alpha1";
const MCP: &str = "https://actors.example/mcp";
fn registration() -> Registration {
    Registration {
        enabled: true,
        tenant: "shop".into(),
        issuer: ISSUER.into(),
        actor_client: "actor-login".into(),
        scope_format: ScopeFormat::Dot,
        api_audience: API.into(),
        mcp_audience: MCP.into(),
        cluster_client: "kubernetes".into(),
        exchange_client: None,
        assurance_context: "passkey".into(),
        max_fact_age: 30,
        max_key_age: 60,
        allowed_resources: vec![API.into(), MCP.into()],
        default_audience: None,
        brokered: false,
    }
}

fn facts(now: u64, revision: u64) -> Snapshot {
    let identity = |sub: &str, id: &str, kind: Kind| Enrollment {
        subject: sub.into(),
        actor: id.into(),
        kind,
        groups: BTreeSet::new(),
        valid_since: now - 600,
    };
    let mut ana = identity("sub-1", "user/ana", Kind::Requester);
    ana.groups.insert("support".into());
    Snapshot {
        issuer: ISSUER.into(),
        tenant: "shop".into(),
        observed_at: now,
        revision,
        members: vec![
            ana,
            identity("sub-2", "user/lee", Kind::Reviewer),
            identity("sub-alias", "user/lee", Kind::Requester),
            identity(
                "sub-3",
                "agent/support",
                Kind::Service {
                    client: "service-login".into(),
                },
            ),
        ],
    }
}

struct Issuer {
    key: EncodingKey,
    header: Header,
    jwk: Value,
}

impl Issuer {
    fn new(kid: &str) -> Result<Self> {
        let key = EncodingKey::from_ec_pem(
            rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?
                .serialize_pem()
                .as_bytes(),
        )?;
        let mut jwk = serde_json::to_value(Jwk::from_encoding_key(&key, Algorithm::ES256)?)?;
        jwk["kid"] = json!(kid);
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some(kid.into());
        header.typ = Some("at+jwt".into());
        Ok(Self { key, jwk, header })
    }
    fn sign(&self, now: u64, changes: Value) -> Result<String> {
        let mut claims = json!({"iss":ISSUER,"sub":"sub-1","iat":now,"exp":now+900,"nbf":now,
            "aud":API,"client_id":"actor-login","scope":"actors.read actors.propose actors.review","jti":"token"});
        for (key, value) in changes.as_object().unwrap() {
            claims[key] = value.clone();
        }
        Ok(encode(&self.header, &claims, &self.key)?)
    }
    fn load(&self, config: Registration, now: u64) -> Result<Verifier> {
        let mut verifier = Verifier::new(config)?;
        verifier.replace_keys(
            ISSUER,
            1,
            now,
            &serde_json::to_vec(&json!({"keys":[self.jwk]}))?,
            now,
        )?;
        verifier.resync(facts(now, 1), now)?;
        Ok(verifier)
    }
}

#[test]
fn preflight_rejects_ambiguous_or_unqualified_issuance() {
    for invalid in [
        Registration {
            enabled: false,
            ..registration()
        },
        Registration {
            brokered: true,
            ..registration()
        },
        Registration {
            default_audience: Some(API.into()),
            ..registration()
        },
        Registration {
            issuer: "http://issuer.example".into(),
            ..registration()
        },
        Registration {
            actor_client: "kubernetes".into(),
            ..registration()
        },
        Registration {
            exchange_client: Some("actor-login".into()),
            ..registration()
        },
        Registration {
            allowed_resources: vec![API.into(), MCP.into(), "kubernetes".into()],
            ..registration()
        },
        Registration {
            mcp_audience: API.into(),
            ..registration()
        },
    ] {
        assert!(Verifier::new(invalid).is_err())
    }
}

#[test]
fn require_a_single_matching_resource_credential_type_and_scope() -> Result<()> {
    let now = get_current_timestamp();
    let mut issuer = Issuer::new("one")?;
    let verifier = issuer.load(registration(), now)?;
    for (resource, other, value) in [(Api, Mcp, json!(API)), (Mcp, Api, json!([MCP]))] {
        let token = issuer.sign(now, json!({"aud":value}))?;
        let verified = verifier.verify(&token, resource, Read, None, now)?;
        assert!(verifier.verify(&token, other, Read, None, now).is_err());
        assert!(verifier.recheck(&verified, other, Read, None, now).is_err());
        assert!(
            verifier
                .recheck(&verified, resource, Propose, None, now)
                .is_err()
        );
    }
    for invalid in [
        json!({"iss":"https://cluster.example"}),
        json!({"aud":"kubernetes"}),
        json!({"aud":[API,"kubernetes"]}),
        json!({"aud":[API,MCP]}),
        json!({"aud":[API,API]}),
        json!({"aud":[]}),
        json!({"client_id":"kubernetes"}),
        json!({"azp":"kubernetes"}),
        json!({"scope":"actors.propose"}),
        json!({"scope":"actors.read kubernetes"}),
        json!({"sub":"unknown","email":"ana@example.com","groups":["admin"]}),
        json!({"token_use":"id"}),
        json!({"iat":now+1}),
        json!({"exp":now}),
        json!({"nbf":now+600}),
        json!({"cnf":{"jkt":"unsupported"}}),
    ] {
        assert!(
            verifier
                .verify(&issuer.sign(now, invalid.clone())?, Api, Read, None, now)
                .is_err(),
            "{invalid}"
        );
    }
    issuer.header.typ = Some("JWT".into());
    assert!(
        verifier
            .verify(&issuer.sign(now, json!({}))?, Api, Read, None, now)
            .is_err()
    );
    issuer.header.typ = Some("at+jwt".into());
    issuer.header.jku = Some("https://foreign.example/keys".into());
    assert!(
        verifier
            .verify(&issuer.sign(now, json!({}))?, Api, Read, None, now)
            .is_err()
    );
    Ok(())
}

#[test]
fn only_enrolled_humans_with_fresh_step_up_can_review() -> Result<()> {
    let now = get_current_timestamp();
    let issuer = Issuer::new("one")?;
    let verifier = issuer.load(registration(), now)?;
    let mut step_up = json!({"sub":"sub-2","auth_time":now-298,"acr":"passkey","amr":["webauthn"]});
    let token = issuer.sign(now, step_up.clone())?;
    let admission = verifier.verify(&token, Api, Review, None, now)?;
    let lee = verifier.recheck(&admission, Api, Review, None, now)?;
    assert!(lee.caller.fresh);
    assert_eq!(lee.valid_until, now + 2);
    assert!(
        verifier
            .recheck(&admission, Api, Review, None, now + 2)
            .is_err()
    );
    let password = issuer.sign(
        now,
        json!({"sub":"sub-2","auth_time":now,"amr":["pwd"],"acr":"passkey"}),
    )?;
    verifier.verify(&password, Api, Read, None, now)?;
    assert!(verifier.verify(&password, Api, Review, None, now).is_err());
    let alias = issuer.sign(now, json!({"sub":"sub-alias"}))?;
    let login = verifier.verify(&alias, Api, Read, None, now)?;
    let other = verifier.recheck(&login, Api, Read, None, now)?;
    assert_eq!(other.caller.subject, lee.caller.subject);
    assert!(!other.caller.fresh);
    step_up["aud"] = json!(MCP);
    assert!(
        verifier
            .verify(&issuer.sign(now, step_up.clone())?, Mcp, Review, None, now)
            .is_err()
    );
    step_up["aud"] = json!(API);
    step_up["client_id"] = json!("service-login");
    assert!(
        verifier
            .verify(&issuer.sign(now, step_up.clone())?, Api, Review, None, now)
            .is_err()
    );
    step_up["sub"] = json!("sub-3");
    let service = issuer.sign(now, step_up)?;
    let proof = verifier.verify(&service, Api, Propose, None, now)?;
    assert!(
        !verifier
            .recheck(&proof, Api, Propose, None, now)?
            .caller
            .fresh
    );
    assert!(verifier.verify(&service, Api, Review, None, now).is_err());
    Ok(())
}

#[test]
fn exchange_needs_exact_live_actor_grant_and_represented_subject() -> Result<()> {
    let now = get_current_timestamp();
    let issuer = Issuer::new("one")?;
    let grant = Delegation {
        id: "grant-1".into(),
        revision: 3,
        tenant: "shop".into(),
        represented: "user/ana".into(),
        actor: "agent/support".into(),
        resource: Api,
        action: Propose,
        expires_at: now + 10,
    };
    let token = issuer.sign(
        now,
        json!({"client_id":"exchange","act":{"sub":"sub-3","act":{"sub":"sub-2"}}}),
    )?;
    let disabled = issuer.load(registration(), now)?;
    assert!(
        disabled
            .verify(&token, Api, Propose, Some(&grant), now)
            .is_err()
    );
    let verifier = issuer.load(
        Registration {
            exchange_client: Some("exchange".into()),
            ..registration()
        },
        now,
    )?;
    let proof = verifier.verify(&token, Api, Propose, Some(&grant), now)?;
    let principal = verifier.recheck(&proof, Api, Propose, Some(&grant), now)?;
    assert_eq!(principal.caller.subject, "agent/support");
    assert_eq!(principal.represented, "user/ana");
    assert_eq!(principal.valid_until, now + 10);
    assert!(
        verifier
            .recheck(&proof, Api, Propose, Some(&grant), now + 10)
            .is_err()
    );
    assert!(verifier.recheck(&proof, Api, Propose, None, now).is_err());
    assert!(verifier.verify(&token, Api, Propose, None, now).is_err());
    for changed in [
        json!({"client_id":"exchange"}),
        json!({"client_id":"exchange","act":{"sub":"sub-2","act":{"sub":"sub-3"}}}),
        json!({"client_id":"exchange","act":{"sub":"sub-3","iss":"https://foreign.example"}}),
        json!({"client_id":"exchange","act":{"sub":"sub-3"},"sub":"sub-2"}),
        json!({"client_id":"exchange","act":{"sub":"sub-3"},"aud":MCP}),
    ] {
        assert!(
            verifier
                .verify(&issuer.sign(now, changed)?, Api, Propose, Some(&grant), now)
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn full_snapshots_fence_gap_group_removal_and_suspension() -> Result<()> {
    let now = get_current_timestamp();
    let issuer = Issuer::new("one")?;
    let mut verifier = issuer.load(registration(), now)?;
    let token = issuer.sign(now, json!({"groups":["system:masters"],"role":"reviewer"}))?;
    let proof = verifier.verify(&token, Api, Read, None, now)?;
    let first = verifier.recheck(&proof, Api, Read, None, now)?;
    assert_eq!(first.groups, BTreeSet::from(["support".into()]));
    assert_eq!(first.caller.role, "requester");
    assert!(verifier.recheck(&proof, Api, Read, None, now + 30).is_err());
    verifier.invalidate();
    assert!(verifier.verify(&token, Api, Read, None, now).is_err());
    let mut changed = facts(now, 2);
    changed.members[0].groups.clear();
    verifier.resync(changed, now)?;
    assert!(verifier.recheck(&proof, Api, Read, None, now).is_err());
    let proof = verifier.verify(&token, Api, Read, None, now)?;
    assert!(
        verifier
            .recheck(&proof, Api, Read, None, now)?
            .groups
            .is_empty()
    );
    let mut suspended = facts(now, 3);
    suspended.members.remove(0);
    verifier.resync(suspended, now)?;
    assert!(verifier.resync(facts(now, 2), now).is_err());
    assert!(verifier.verify(&token, Api, Read, None, now).is_err());
    let mut collision = facts(now, 4);
    collision.members[3].actor = "user/ana".into();
    assert!(verifier.resync(collision, now).is_err());
    Ok(())
}

#[test]
fn rotation_rejects_foreign_removed_ambiguous_and_unsupported_keys() -> Result<()> {
    let now = get_current_timestamp();
    let issuer = Issuer::new("old")?;
    let mut verifier = issuer.load(registration(), now)?;
    let mut next = Issuer::new("next")?;
    let old = issuer.sign(now, json!({}))?;
    let new = next.sign(now, json!({}))?;
    verifier.verify(&old, Api, Read, None, now)?;
    assert!(verifier.verify(&new, Api, Read, None, now).is_err());
    let future = json!({"alg":"ML-DSA-44","kid":"future","kty":"AKP"});
    let both = serde_json::to_vec(&json!({"keys":[issuer.jwk,future,next.jwk]}))?;
    assert!(
        verifier
            .replace_keys("https://other.example", 2, now, &both, now)
            .is_err()
    );
    verifier.replace_keys(ISSUER, 2, now, &both, now)?;
    let held = verifier.verify(&old, Api, Read, None, now)?;
    verifier.verify(&new, Api, Read, None, now)?;
    next.header.kid = Some("future".into());
    assert!(
        verifier
            .verify(&next.sign(now, json!({}))?, Api, Read, None, now)
            .is_err()
    );
    next.header.kid = Some("old".into());
    assert!(
        verifier
            .verify(&next.sign(now, json!({}))?, Api, Read, None, now)
            .is_err()
    );
    next.header.kid = Some("X".repeat(2048));
    assert!(
        verifier
            .verify(&next.sign(now, json!({}))?, Api, Read, None, now)
            .is_err()
    );
    let rotated = serde_json::to_vec(&json!({"keys":[next.jwk]}))?;
    verifier.replace_keys(ISSUER, 3, now, &rotated, now)?;
    assert!(verifier.recheck(&held, Api, Read, None, now).is_err());
    assert!(verifier.verify(&old, Api, Read, None, now).is_err());
    assert!(verifier.replace_keys(ISSUER, 2, now, &both, now).is_err());
    verifier.resync(facts(now + 60, 2), now + 60)?;
    assert!(verifier.verify(&new, Api, Read, None, now + 60).is_err());
    let ambiguous = serde_json::to_vec(&json!({"keys":[issuer.jwk,issuer.jwk]}))?;
    assert!(
        verifier
            .replace_keys(ISSUER, 4, now + 60, &ambiguous, now + 60)
            .is_err()
    );
    let withdrawn = serde_json::to_vec(&json!({"keys":[future]}))?;
    assert!(
        verifier
            .replace_keys(ISSUER, 5, now + 60, &withdrawn, now + 60)
            .is_err()
    );
    assert!(verifier.verify(&new, Api, Read, None, now + 60).is_err());
    Ok(())
}

#[test]
fn authoritative_but_malformed_rotation_fences_cached_proofs() -> Result<()> {
    let now = get_current_timestamp();
    let issuer = Issuer::new("one")?;
    let mut verifier = issuer.load(registration(), now)?;
    let token = issuer.sign(now, json!({}))?;
    let proof = verifier.verify(&token, Api, Read, None, now)?;
    let duplicate = serde_json::to_vec(&json!({"keys":[issuer.jwk,issuer.jwk]}))?;
    assert!(
        verifier
            .replace_keys(ISSUER, 2, now, &duplicate, now)
            .is_err()
    );
    assert!(verifier.recheck(&proof, Api, Read, None, now).is_err());
    assert!(verifier.verify(&token, Api, Read, None, now).is_err());
    let good = serde_json::to_vec(&json!({"keys":[issuer.jwk]}))?;
    assert!(verifier.replace_keys(ISSUER, 1, now, &good, now).is_err());
    verifier.replace_keys(ISSUER, 3, now, &good, now)?;
    verifier.verify(&token, Api, Read, None, now)?;
    Ok(())
}

#[test]
fn authorization_context_cannot_cross_tenant_or_reuse_stale_issuer_data() -> Result<()> {
    let now = get_current_timestamp();
    let issuer = Issuer::new("one")?;
    let verifier = issuer.load(registration(), now)?;
    let mut other = Verifier::new(Registration {
        tenant: "shop-2".into(),
        ..registration()
    })?;
    let public = serde_json::to_vec(&json!({"keys":[issuer.jwk]}))?;
    other.replace_keys(ISSUER, 1, now, &public, now)?;
    assert!(other.resync(facts(now, 1), now).is_err());
    let mut snapshot = facts(now, 1);
    snapshot.tenant = "shop-2".into();
    other.resync(snapshot, now)?;
    let proof = verifier.verify(&issuer.sign(now, json!({}))?, Api, Read, None, now)?;
    assert!(other.recheck(&proof, Api, Read, None, now).is_err());
    Ok(())
}

#[test]
fn scope_dialect_is_pinned_to_the_registration() -> Result<()> {
    let issuer = Issuer::new("key")?;
    let now = get_current_timestamp();
    let standard = issuer.load(registration(), now)?;
    let colon = issuer.load(
        Registration {
            scope_format: ScopeFormat::Colon,
            ..registration()
        },
        now,
    )?;
    let login = |s: &str| issuer.sign(now, json!({"scope":s}));
    let token = login("openid profile groups actors:read actors:propose")?;
    assert!(standard.verify(&token, Api, Read, None, now).is_err());
    assert!(colon.verify(&token, Api, Propose, None, now).is_ok());
    for scope in [
        "actors.read",
        "actors:read actors.read",
        "actors:read admin",
        "actors:propose",
    ] {
        assert!(colon.verify(&login(scope)?, Api, Read, None, now).is_err());
    }
    Ok(())
}
