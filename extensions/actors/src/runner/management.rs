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
    let status = &c["pods"][0]["pod"]["status"];
    let state = &status["containerStatuses"][0]["state"];
    ensure!(
        c["cleanupAuthorized"] == false
            && c["stoppingRevision"].is_null()
            && c["jobOutcome"].is_null()
            && status["phase"] == "Running"
            && status["containerStatuses"]
                .as_array()
                .is_some_and(|v| v.len() == 1 && v[0]["name"] == "agent")
            && state["running"].is_object()
            && state["terminated"]["exitCode"].is_null(),
        "Pod no longer running"
    );
    grant(a, &c)?.verify_assignment(a)
}

/// A successful process exit must never be inferred from a missing host
/// guard. Compare the independent Job result with the exact Pod and exit.
pub(super) fn verified_exit(
    a: &Assignment,
    proof: &str,
    keys: &Value,
    now: i64,
) -> Result<Outcome> {
    a.validate()?;
    let c = claims(a, proof, keys, now)?;
    let receipt = grant(a, &c)?;
    let pod = &c["pods"][0]["pod"];
    receipt.verify_job(a, pod)?;
    a.verify_pod(pod)?;
    ensure!(c["cleanupAuthorized"] == false, "cleanup already permitted");
    let status = &pod["status"];
    let state = &status["containerStatuses"][0]["state"];
    ensure!(
        status["containerStatuses"]
            .as_array()
            .is_some_and(|v| v.len() == 1 && v[0]["name"] == "agent")
            && state["running"].is_null(),
        "invalid terminal container"
    );
    if a.phase == Phase::Stopping {
        ensure!(
            a.awaiting_exit(now) && c["stoppingRevision"] == a.revision,
            "not awaiting exit"
        );
        receipt.verify_assignment(a)?;
        // Do not reinterpret a job that subsequently exited after a fence.
        let finished = time::OffsetDateTime::parse(
            state["terminated"]["finishedAt"]
                .as_str()
                .context("missing finish time")?,
            &time::format_description::well_known::Rfc3339,
        )?
        .unix_timestamp();
        ensure!(
            finished <= a.observed_at && finished < a.deadline,
            "exit followed fence"
        );
    } else {
        ensure!(
            matches!(a.phase, Phase::Starting | Phase::Ready) && c["stoppingRevision"].is_null(),
            "inactive attempt"
        );
        if a.phase == Phase::Ready {
            receipt.verify_assignment(a)?;
        } else {
            ensure!(receipt.revision == 1, "grant changed before first report");
        }
    }
    match (
        c["jobOutcome"].as_str(),
        status["phase"].as_str(),
        state["terminated"]["exitCode"].as_i64(),
    ) {
        (Some("succeeded"), Some("Succeeded"), Some(0)) => Ok(Outcome::Succeeded),
        (Some("failed"), Some("Failed"), Some(_)) => Ok(Outcome::Failed),
        _ => anyhow::bail!("inconsistent Job and Pod result"),
    }
}

// A process can exit (or its launch can be cancelled) between admission
// and the first Running report. Recover only the original automatic grant
// from a new verifier snapshot for the exact, already stopped revision.
// This is evidence of identity only. Deletion requires a later, separate
// cleanup authorization from admission and the current signed feed.
pub(super) fn stopped_receipt(
    a: &Assignment,
    proof: &str,
    keys: &Value,
    now: i64,
) -> Result<Receipt> {
    ensure!(
        a.phase == Phase::Stopping
            && !a.activation_withheld
            && a.outcome.is_some()
            && a.valid_until == 0
            && a.job_uid.is_some()
            && a.account_uid.is_some()
            && a.pod_uid.is_none()
            && a.pod_name.is_none()
            && a.grant_revision.is_none(),
        "not an unbound stopped assignment"
    );
    a.validate()?;
    let c = claims(a, proof, keys, now)?;
    let receipt = grant(a, &c)?;
    let pod = &c["pods"][0]["pod"];
    ensure!(
        c["stoppingRevision"] == a.revision
            && c["cleanupAuthorized"] == false
            && receipt.revision == 1
            && identifier(&receipt.uid)
            && identifier(&receipt.name),
        "not a current original grant"
    );
    receipt.verify_job(a, pod)?;
    a.verify_pod(pod)?;
    Ok(receipt)
}

// The operator only emits a destruction proof once both API objects and
// the bound Pod are absent and host cleanup has been witnessed. Consume
// both statements from one read, never splice different verifier ticks.
pub(super) fn destroyed(a: &Assignment, feed: &Value, keys: &Value, now: i64) -> Result<()> {
    a.validate()?;
    ensure!(
        a.phase == Phase::Stopping && a.outcome.is_some() && a.valid_until == 0,
        "not awaiting cleanup"
    );
    ensure!(
        !a.activation_withheld
            && !a.awaiting_exit(now)
            && a.job_uid.is_some()
            && a.account_uid.is_some()
            && a.grant_revision.is_some_and(|v| v > 0)
            && a.pod_name.is_some(),
        "incomplete Pod binding"
    );
    let uid = a.pod_uid.as_deref().context("no registered Pod")?;
    let snapshot = claims(
        a,
        feed["management"]
            .as_str()
            .context("missing management proof")?,
        keys,
        now,
    )?;
    ensure!(
        snapshot["stoppingRevision"] == a.revision
            && snapshot["pods"] == json!([])
            && snapshot["cleanupAuthorized"] == false
            && snapshot["jobOutcome"].is_null(),
        "stale or nonempty cleanup snapshot"
    );
    let proof = client::guard_claims(
        a,
        Some(uid),
        "destroyed",
        feed["destroyed"]
            .as_str()
            .context("missing destruction proof")?,
        keys,
        now,
    )?;
    ensure!(
        proof["iat"] == snapshot["iat"] && proof["exp"] == snapshot["exp"],
        "mixed verification snapshots"
    );
    Ok(())
}

pub(super) fn snapshot(a: &Assignment, proof: &str, keys: &Value, now: i64) -> Result<Management> {
    let mut c = claims(a, proof, keys, now)?;
    let mut snapshot = Management {
        pod: None,
        revision: None,
        expiry: c["exp"].as_i64().context("missing expiry")?,
        cleanup: c["cleanupAuthorized"] == true
            && c["stoppingRevision"] == a.revision
            && a.phase == Phase::Stopping
            && !a.awaiting_exit(now),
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
