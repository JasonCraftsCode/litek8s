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
        Self::events_from(api, &api.local_security(), api.ha().is_none() && api.etcd_multi().is_none());
    }

    fn events_from(api: &ApiState, report: &serde_json::Value, complete: bool) {
        use super::store::{StoreError, resource_version};
        let ns = "kube-system";
        let Some(namespace) = api.get_object("", "namespaces", "", ns) else { return };
        let mut warnings = std::collections::BTreeMap::new();
        let mut add = |view: &serde_json::Value| {
            for warning in view["warnings"].as_array().into_iter().flatten() {
                if let Some(reason) = warning["reason"].as_str() {
                    warnings.insert(reason.to_owned(), warning.clone());
                }
            }
        };
        add(report);
        for member in report["members"].as_array().into_iter().flatten() {
            add(&member["status"]);
        }
        let key = ObjectKey::new("internal.litek8s.dev", "securitywarnings", "", "api-server");
        let previous = api.store().get(&key);
        let mut reasons: std::collections::BTreeSet<_> = warnings.keys().cloned().collect();
        if !complete && let Some(previous) = &previous {
            reasons.extend(previous["active"].as_array().into_iter().flatten().filter_map(|reason| reason.as_str().map(str::to_owned)));
        }
        let active = serde_json::json!(reasons);
        if previous.as_ref().is_some_and(|previous| previous["active"] == active) || previous.is_none() && reasons.is_empty() {
            return;
        }
        for (reason, warning) in &warnings {
            if previous.as_ref().and_then(|state| state["active"].as_array())
                .is_some_and(|recorded| recorded.iter().any(|entry| entry == reason))
            {
                continue;
            }
            let name = format!("litek8s-security.{}", reason.to_ascii_lowercase());
            let message = format!("{} {}", warning["message"].as_str().unwrap_or_default(), warning["remediation"].as_str().unwrap_or_default());
            if let Some(mut event) = api.get_object("", "events", ns, &name) {
                event["count"] = serde_json::json!(event["count"].as_u64().unwrap_or(1).saturating_add(1));
                event["lastTimestamp"] = serde_json::json!(util::rfc3339(util::now()));
                if api.update_object("", "events", event).is_err() { return }
            } else {
                let event = util::event_object(&namespace, &name, "Warning", reason, &message, "litek8s-security");
                if let Err(error) = api.create_object("", "events", Some(ns), event)
                    && !error.is_already_exists()
                {
                    return;
                }
            }
        }
        let data = serde_json::json!({"metadata": {}, "active": active});
        let write = match previous {
            Some(previous) => api.store().update(key, data, resource_version(&previous)),
            None => api.store().create(key, data),
        };
        if let Err(error) = write && !matches!(error, StoreError::Conflict | StoreError::AlreadyExists) {
            eprintln!("apiserver: could not record the active security warnings");
        }
    }

    pub(super) async fn follow(&self, api: &ApiState) {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(10));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let status = report(api).await;
            let complete = status["membershipReportsComplete"] != false
                && status["members"].as_array().is_none_or(|members| members.iter().all(|m| m["available"] == true));
            Self::events_from(api, &status, complete);
        }
    }

}

pub(super) async fn report(api: &ApiState) -> serde_json::Value {
    use serde_json::json;
    let mut local = api.local_security();
    if let Some(backend) = api.etcd_backend() && let Some(multi) = backend.multi() {
        let (mut reports, complete) = multi.security_reports(backend).await.unwrap_or_default();
        reports.push(json!({"name": multi.address, "available": true, "status": local}));
        reports.sort_unstable_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str()));
        local["members"] = json!(reports);
        local["membershipReportsComplete"] = json!(complete);
        return local;
    }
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
