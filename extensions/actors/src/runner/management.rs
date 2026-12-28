//! Mediated profile only. The cluster verifier supplies the one permitted
//! Pod snapshot, or a verified empty set. It must check all cumulative grants
//! and enforce withdrawal in admission, including indirect Job effects.
use super::*;
use crate::pods::Receipt;
use serde_json::json;

pub(super) struct Management {
    pub pod: Option<Value>,
    pub revision: Option<u64>,
    pub expiry: i64,
    pub cleanup: bool,
}

fn claims(a: &Assignment, proof: &str, keys: &Value, now: i64) -> Result<Value> {
    let c = gateway::signed(
        proof,
        keys,
        "litek8s.dev/site-verifier",
        "litek8s.dev/actors/runner",
        now,
        MAX_LEASE,
    )?;
    ensure!(
        c["check"] == "management"
            && c["runner"] == "system:serviceaccount:actors-system:litek8s-actors-runner"
            && c["subject"]
                == json!({"tenant":a.tenant,"placement":a.placement,"attempt":a.attempt,
        "generation":a.generation,"templateDigest":a.template_digest,"jobUid":a.job_uid,
        "accountUid":a.account_uid,"podUid":null})
            && [
                "controllerAuthorized",
                "exclusiveController",
                "noDirectPodAccess",
                "checkedDenials",
                "revisionEnforced",
                "ownerAccepted"
            ]
            .iter()
            .all(|k| c[*k] == true)
            && c["cleanupAuthorized"].is_boolean()
            && c["pods"].as_array().is_some_and(|v| v.len() <= 1),
        "unverified Pod management boundary"
    );
    Ok(c)
}

fn grant(a: &Assignment, c: &Value) -> Result<Receipt> {
    let item = &c["pods"][0];
    let r: Receipt = serde_json::from_value(item["receipt"].clone())?;
    let meta = &item["pod"]["metadata"];
    ensure!(
        meta["uid"] == r.uid
            && meta["name"] == r.name
            && a.grant_revision.is_none_or(|v| v == r.revision),
        "changed Pod or grant"
    );
    Ok(r)
}

/// Recheck the current signed management receipt at the coordinator. The
/// runner independently checks the admitted template before binding a Pod.
pub fn verify_management(a: &Assignment, proof: &str, keys: &Value, now: i64) -> Result<()> {
    ensure!(a.is_ready(now), "unready assignment");
    a.validate()?;
    let c = claims(a, proof, keys, now)?;
    grant(a, &c)?.verify_assignment(a)
}

pub(super) fn snapshot(a: &Assignment, proof: &str, keys: &Value, now: i64) -> Result<Management> {
    let mut c = claims(a, proof, keys, now)?;
    let mut snapshot = Management {
        pod: None,
        revision: None,
        expiry: c["exp"].as_i64().context("missing expiry")?,
        cleanup: c["cleanupAuthorized"] == true,
    };
    if c["pods"] != json!([]) {
        let r = grant(a, &c)?;
        let pod = c["pods"][0]["pod"].take();
        r.verify_job(a, &pod)?;
        snapshot.pod = Some(pod);
        snapshot.revision = Some(r.revision);
    }
    Ok(snapshot)
}

/// SSAR tests scoped and cumulative privileges. Named exceptions and
/// denials on real requests must additionally be checked by the verifier.
pub(super) async fn permissions(s: &impl reconcile::Site, p: &Placement) -> Result<()> {
    use http::Method;
    let ns = p.namespace.as_str();
    for (allowed, group, resource, namespace, name, verbs) in [
        (
            true,
            "batch",
            "jobs",
            ns,
            "",
            "create get list watch patch delete",
        ),
        (true, "", "serviceaccounts", ns, "", "create get delete"),
        (true, "", "namespaces", "", ns, "get"),
        (true, "", "namespaces", "", "kube-system", "get"),
        (false, "", "namespaces", "", "", "get list"),
        (
            false,
            "",
            "pods",
            ns,
            "",
            "create get list watch update patch delete deletecollection",
        ),
        (false, "", "pods/log", ns, "", "get"),
        (false, "", "pods/exec", ns, "", "create"),
        (false, "", "serviceaccounts/token", ns, "", "create"),
        (false, "", "secrets", ns, "", "get list watch"),
        (
            false,
            "",
            "serviceaccounts",
            ns,
            "",
            "impersonate patch update",
        ),
        (false, "batch", "jobs", ns, "", "update deletecollection"),
        (false, "batch", "jobs", "actors-system", "", "create get"),
        (
            false,
            "rbac.authorization.k8s.io",
            "rolebindings",
            ns,
            "",
            "create patch update",
        ),
    ] {
        let (resource, subresource) = resource.split_once('/').unwrap_or((resource, ""));
        for verb in verbs.split_whitespace() {
            let request = json!({"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview",
                "spec":{"resourceAttributes":{"group":group,"resource":resource,
                    "namespace":namespace,"subresource":subresource,"name":name,"verb":verb}}});
            let reply = s
                .kube(
                    Method::POST,
                    "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
                    request,
                )
                .await?
                .context("missing access review")?;
            let status = &reply["status"];
            ensure!(
                status["allowed"] == allowed
                    && (!allowed || status["denied"] != true)
                    && (status["evaluationError"].is_null() || status["evaluationError"] == ""),
                "missing or excessive runner permissions"
            );
        }
    }
    Ok(())
}
