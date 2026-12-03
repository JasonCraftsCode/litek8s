//! Effective settings visible through the API, startup logs, and Events.

use serde::Serialize;

use super::{controllers::util, encryption::Encryption, rbac::Mode, server::ApiState, store::ObjectKey};

pub(super) const PATH: &str = "/litek8s/v1/security";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Status {
    api_version: &'static str,
    scope: &'static str,
    http_allowed: bool,
    authorization_mode: &'static str,
    audit_enabled: bool,
    secret_write_provider: &'static str,
    secret_plaintext_reads_allowed: bool,
    warnings: Vec<Warning>,
}

impl Default for Status {
    fn default() -> Self {
        Self::effective(false, Mode::Rbac, None, false)
    }
}

#[derive(Serialize)]
struct Warning {
    reason: &'static str,
    severity: &'static str,
    scope: &'static str,
    message: &'static str,
    remediation: &'static str,
}

impl Status {
    pub(super) fn effective(http_allowed: bool, mode: Mode, encryption: Option<&Encryption>, audit_enabled: bool) -> Self {
        let mut status = Self {
            api_version: "security.litek8s.dev/v1",
            scope: "api-server",
            http_allowed,
            authorization_mode: mode.as_str(),
            audit_enabled,
            secret_write_provider: "identity",
            secret_plaintext_reads_allowed: true,
            warnings: Vec::new(),
        };
        if let Some(encryption) = encryption {
            let secret = ObjectKey::new("", "secrets", "", "");
            if encryption.encrypts(&secret) {
                status.secret_write_provider = "aesgcm";
            }
            status.secret_plaintext_reads_allowed = encryption.check_plaintext(&secret).is_ok();
        }
        if http_allowed {
            status.warn(
                "PlaintextHttpEnabled",
                "The primary API listener accepts plaintext HTTP.",
                "Migrate clients to verified HTTPS and remove --allow-http.",
            );
        }
        match mode {
            Mode::AlwaysAllow => status.warn(
                "AuthorizationAlwaysAllow",
                "The API authorization mode allows requests without RBAC enforcement.",
                "Use --authorization-mode RBAC and configure client credentials.",
            ),
            Mode::RbacAudit => status.warn(
                "AuthorizationAuditOnly",
                "RBAC denials are logged and requests are allowed.",
                "Use --authorization-mode RBAC after granting the required permissions.",
            ),
            Mode::Rbac => {}
        }
        status
    }

    fn warn(&mut self, reason: &'static str, message: &'static str, remediation: &'static str) {
        self.warnings.push(Warning {
            reason,
            severity: "warning",
            scope: self.scope,
            message,
            remediation,
        });
    }

    pub(super) fn local(&self, reload_failed: bool, audit_unhealthy: bool) -> serde_json::Value {
        let mut status = serde_json::json!(self);
        if reload_failed {
            status["warnings"].as_array_mut().unwrap().push(serde_json::json!({
                "reason": "AuthenticationConfigurationReloadFailed",
                "severity": "warning",
                "scope": "api-server",
                "message": "The authentication configuration could not be reloaded.",
                "remediation": "Correct the configuration. The previously loaded configuration is still in effect.",
            }));
        }
        if audit_unhealthy {
            status["warnings"].as_array_mut().unwrap().push(serde_json::json!({
                "reason": "AuditSinkUnhealthy",
                "severity": "warning",
                "scope": "api-server",
                "message": "The API server could not deliver recent audit records.",
                "remediation": "Check the audit log destination, file permissions and available disk space.",
            }));
        }
        status
    }

    pub(super) fn log(&self) {
        for warning in &self.warnings {
            eprintln!("apiserver: {}: {} {}", warning.reason, warning.message, warning.remediation);
        }
    }

    pub(super) fn events(&self, api: &ApiState) {
        let ns = "kube-system";
        let Some(namespace) = api.get_object("", "namespaces", "", ns) else { return };
        for warning in &self.warnings {
            let name = format!("litek8s-security.{}", warning.reason.to_ascii_lowercase());
            let message = format!("{} {}", warning.message, warning.remediation);
            let event = util::event_object(&namespace, &name, "Warning", warning.reason, &message, "litek8s-security");
            let _ = api.create_object("", "events", Some(ns), event);
        }
    }
}

pub(super) async fn report(api: &ApiState) -> serde_json::Value {
    use serde_json::json;
    let mut local = api.local_security();
    let Some(cluster) = api.ha() else { return local };
    let members = cluster.status().servers;
    let reports = futures_util::future::join_all(members.into_iter().map(|member| {
        let local = &local;
        let cluster = &cluster;
        async move {
            let status = if member.addr == cluster.addr {
                Some(local.clone())
            } else {
                cluster.peers.call(
                    &member.addr, hyper::Method::GET, "/apis/server.litek8s.dev/v1/security",
                    Default::default(), std::time::Duration::from_secs(2),
                ).await.ok().filter(|(code, _)| code.is_success())
                    .and_then(|(_, bytes)| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            };
            json!({"name": member.name, "available": status.is_some(), "status": status})
        }
    })).await;
    local["members"] = json!(reports);
    local
}
