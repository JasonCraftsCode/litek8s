//! One coordinator for approvals, reconciliation, request binding and dispatch.
//! Internal calls still pass through the same role, enrollment and journal checks.
//! Only the independent verifier has access to the private observation listener.
use super::*;
use crate::{
    api::Purpose,
    connector::{
        Connector,
        https::{Endpoint, Peer},
    },
    identity::Directory,
    runner::{
        Runner,
        gateway::{
            self,
            bridge::{Bridge, Transport},
        },
    },
};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Config {
    tls_config: PathBuf,
    pub cluster_keys: PathBuf,
    signing_key: PathBuf,
    pub key_id: String,
    #[serde(default)]
    pub execution_mcp: bool,
    pub generation: i64,
    inventory: Endpoint,
    reconciliation: Endpoint,
    #[serde(skip)]
    base: PathBuf,
}

impl Config {
    pub(super) fn resolve(
        &mut self,
        base: &Path,
        tenant: &str,
        gateway_keys: &Value,
    ) -> Result<()> {
        ensure!(self.generation > 0, "invalid writer generation");
        self.base = base.to_owned();
        for file in [
            &mut self.tls_config,
            &mut self.cluster_keys,
            &mut self.signing_key,
        ] {
            ensure!(!file.as_os_str().is_empty(), "missing execution path");
            *file = base.join(&*file);
        }
        api::inspect_gateway(&self.tls_config, tenant)?;
        gateway::load_keys(&self.cluster_keys)?;
        // Reject a mismatched private key before starting any reconciler.
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some(self.key_id.clone());
        let test = encode(
            &header,
            &json!({"iss":"preflight","aud":["preflight"],"iat":0,"nbf":0,"exp":1}),
            &self.signer()?,
        )?;
        gateway::signed(&test, gateway_keys, "preflight", "preflight", 0, 1)?;
        self.peers()?;
        Ok(())
    }

    pub(crate) fn signer(&self) -> Result<EncodingKey> {
        Ok(EncodingKey::from_ec_pem(&std::fs::read(
            &self.signing_key,
        )?)?)
    }

    pub(crate) fn peers(&self) -> Result<(Peer, Peer)> {
        let delivery = Peer::open(&self.base, self.inventory.clone())?;
        let recovery = Peer::open(&self.base, self.reconciliation.clone())?;
        ensure!(
            delivery.same_origin(&recovery) && !delivery.same_credential(&recovery),
            "expected separate identities for the same inventory"
        );
        Ok((delivery, recovery))
    }
}

#[derive(Clone)]
pub(crate) struct Local {
    site: Arc<Coordinator>,
    directory: Arc<Directory>,
    caller: Caller,
}

impl Local {
    pub(crate) fn call(&self, method: &str, path: &str, body: Value) -> Result<Reply> {
        let recovery = self.caller.role == "recovery";
        let purpose = if recovery {
            Purpose::Management
        } else {
            Purpose::Internal
        };
        let settlement = self.caller.role == "connector" && path.ends_with("/receipts");
        if !api::allowed(purpose, &self.caller, method, path)
            || (!recovery && !settlement && !self.directory.enabled(&self.caller))
        {
            return Ok(denied());
        }
        self.site.handle(self.caller.clone(), method, path, body)
    }
}

impl Transport for Local {
    async fn post(&self, path: &str, body: &Value) -> Result<Reply> {
        // Gateway and recovery handlers already run in bounded blocking slots.
        self.call("POST", path, body.clone())
    }
}

impl Transport for Arc<Connector<Local>> {
    async fn post(&self, path: &str, body: &Value) -> Result<Reply> {
        let caller = Caller {
            tenant: self.tenant().into(),
            role: "gateway".into(),
            subject: "service/gateway".into(),
            fresh: false,
        };
        Ok(self.handle(caller, "POST", path, body.clone()).await)
    }
}

pub(crate) struct Runtime {
    runner: Runner,
    gateway: Arc<Bridge<Local, Arc<Connector<Local>>>>,
    tls: PathBuf,
    connector: Arc<Connector<Local>>,
}

impl Runtime {
    pub(crate) fn open(
        site: &Arc<Coordinator>,
        directory: &Arc<Directory>,
    ) -> Result<Option<Self>> {
        let cfg = &site.cfg;
        let Some(config) = &cfg.execution else {
            return Ok(None);
        };
        let placement = cfg.placement.clone().context("execution placement")?;
        let local = |role: &str| Local {
            site: site.clone(),
            directory: directory.clone(),
            caller: Caller {
                tenant: cfg.tenant.clone(),
                role: role.to_owned(),
                subject: format!("service/{role}"),
                fresh: false,
            },
        };
        let runner = Runner {
            tenant: cfg.tenant.clone(),
            placement: placement.clone(),
            coordinator: local("runner"),
            verifier_keys: cfg.verifier_keys.clone().context("verification keys")?,
            evidence: cfg.evidence.clone().context("host evidence")?,
        };
        let connector = Arc::new(Connector::local(
            config,
            &cfg.tenant,
            &placement.route,
            cfg.gateway_keys.clone().context("gateway keys")?,
            local("connector"),
            local("recovery"),
        )?);
        let gateway = Arc::new(Bridge::local(
            config,
            &cfg.tenant,
            placement,
            local("gateway"),
            connector.clone(),
        )?);
        Ok(Some(Self {
            runner,
            gateway,
            connector,
            tls: config.tls_config.clone(),
        }))
    }

    pub(crate) async fn serve(&self) -> Result<()> {
        tokio::select! {
            result = self.gateway.clone().serve(&self.tls) => result,
            result = self.runner.run() => result,
        }
    }

    pub(crate) async fn recover(&self, caller: Caller, path: &str, body: Value) -> Reply {
        self.connector.handle(caller, "POST", path, body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn in_process_calls_require_enrollment_and_cannot_cross_roles() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut site = Coordinator::management(&dir.path().join("journal.db"), "shop-8")?;
        site.cfg.profile = "trusted-http".into();
        site.cfg.placement = Some(serde_json::from_value(json!({
            "clusterUid":"cluster-1","namespace":"actors-jobs","namespaceUid":"ns-1",
            "image":format!("registry.test/job@sha256:{}", "a".repeat(64)),
            "route":"inventory","node":"worker","bridge":"10.42.0.1:9443"
        }))?);
        let pin = |role: &str| {
            serde_json::from_value(json!({
                "tenant":"shop-8", "role":role, "subject":format!("user/{role}"),
                "sha256":hex::encode(Sha256::digest(role.as_bytes()))
            }))
        };
        let directory = Arc::new(Directory::open(
            vec![pin("operator")?, pin("owner")?],
            Some(&dir.path().join("enrollment.db")),
        )?);
        let mut call = Local {
            site: Arc::new(site),
            directory: directory.clone(),
            caller: Caller {
                tenant: "shop-8".into(),
                subject: "service/runner".into(),
                role: "runner".into(),
                fresh: false,
            },
        };
        let assignments = "/v1alpha1/assignments";
        assert_eq!(call.call("GET", assignments, Value::Null)?.0, 403);
        let owner = directory.resolve(b"owner", 1).unwrap();
        let operator = directory.resolve(b"operator", 1).unwrap();
        let (token, _) = directory.invite(&operator, &owner.subject, 1)?.unwrap();
        assert!(directory.accept(&owner, b"owner", &token, 2)?);
        let (code, response) = call.call("GET", assignments, Value::Null)?;
        assert_eq!(code, 200);
        assert_eq!(response["items"], json!([]));
        for role in ["runner", "connector", "gateway", "recovery"] {
            call.caller.role = role.into();
            call.caller.subject = format!("service/{role}");
            if role != "runner" {
                assert_eq!(call.call("GET", assignments, Value::Null)?.0, 403);
            }
            for path in ["requests/id/decisions", "invitations", "actors", "runs"] {
                assert_eq!(
                    call.call(
                        "POST",
                        &format!("/v1alpha1/{path}"),
                        json!({"role":"owner"})
                    )?
                    .0,
                    403
                );
            }
        }
        Ok(())
    }
}
