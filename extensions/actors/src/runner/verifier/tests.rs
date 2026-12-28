use super::*;
use crate::runner::tests::{admitted_pod, request, signing_key};

fn assigned() -> Result<Assignment> {
    let db = rusqlite::Connection::open_in_memory()?;
    Queue::migrate(&db)?;
    let mut a: Assignment =
        serde_json::from_value(Queue::enqueue(&db, "tenant", request(), 1000)?)?;
    a.phase = Phase::Starting;
    a.job_uid = Some("j".into());
    a.account_uid = Some("sa".into());
    Ok(a)
}

#[test]
fn discovery_refuses_duplicates_and_partial_results_and_never_selects_labels() -> Result<()> {
    let a = assigned()?;
    let pod = admitted_pod(&a);
    let mut other = pod.clone();
    other["metadata"]["uid"] = json!("neighbor");
    other["metadata"]["ownerReferences"][0]["uid"] = json!("other");
    other["metadata"]["ownerReferences"][0]["name"] = json!("other");
    other["spec"]["serviceAccountName"] = json!("other");
    let one = discover(&a, &json!({"items":[pod,other]}))?.unwrap();
    assert_eq!(one.uid, "p");
    assert!(discover(&a, &json!({"items":[other]}))?.is_none());
    assert!(discover(&a, &json!({"items":[pod,pod]})).is_err());
    assert!(discover(&a, &json!({"items":[pod],"metadata":{"continue":"next"}})).is_err());
    other["spec"]["serviceAccountName"] = json!(a.name());
    assert!(discover(&a, &json!({"items":[other]})).is_err());
    Ok(())
}

#[test]
fn producer_signs_redacted_exact_receipts_accepted_by_runner_and_coordinator() -> Result<()> {
    let mut a = assigned()?;
    let (key, public) = signing_key("site")?;
    let mut header = Header::new(Algorithm::ES256);
    header.kid = Some("site".into());
    let signer = Signer {
        header,
        key,
        public,
    };
    let mut pod = admitted_pod(&a);
    pod["metadata"]["annotations"]["private"] = json!("redact-me");
    pod["status"]["message"] = json!("redact-me");
    let receipt = pods::Receipt {
        cluster_uid: a.placement.cluster_uid.clone(),
        namespace_uid: a.placement.namespace_uid.clone(),
        namespace: a.placement.namespace.clone(),
        tenant: a.tenant.clone(),
        attempt: a.attempt.clone(),
        controller_uid: "j".into(),
        name: "agent-a-123".into(),
        uid: "p".into(),
        revision: 7,
        access: pods::Access::FullControl,
        verbs: pods::Access::FullControl.verbs().to_vec(),
    };
    let admitted = redact(&pod);
    assert!(!admitted.to_string().contains("redact-me"));
    a.verify_pod(&admitted)?;
    let claims = json!({"runner":pods::RUNNER,"ownerAccepted":true,"controllerAuthorized":true,
        "exclusiveController":true,"checkedDenials":true,"revisionEnforced":true,
        "noDirectPodAccess":true,"cleanupAuthorized":false,"pods":[{"receipt":receipt,"pod":admitted}]});
    let mut stopped = a.clone();
    stopped.phase = Phase::Stopping;
    stopped.outcome = Some(Outcome::Failed);
    let mut initial = claims.clone();
    initial["pods"][0]["receipt"]["revision"] = json!(1);
    let proof = signer.issue(&stopped, "management", None, initial, 1000)?;
    assert_eq!(
        management::stopped_receipt(&stopped, &proof, &signer.public, 1001)?.uid,
        "p"
    );
    stopped.revision += 1;
    assert!(management::stopped_receipt(&stopped, &proof, &signer.public, 1001).is_err());
    let proof = signer.issue(&a, "management", None, claims.clone(), 1000)?;
    let snapshot = management::snapshot(&a, &proof, &signer.public, 1001)?;
    assert_eq!(snapshot.revision, Some(7));
    assert!(!snapshot.cleanup);
    a.phase = Phase::Ready;
    a.pod_uid = Some(receipt.uid);
    a.pod_name = Some(receipt.name);
    a.grant_revision = Some(receipt.revision);
    a.observed_at = 1001;
    a.valid_until = 1011;
    verify_management(&a, &proof, &signer.public, 1002)?;
    assert!(verify_management(&a, &proof, &signer.public, 1010).is_err());
    let mut drained = a.clone();
    drained.outcome = Some(Outcome::Cancelled);
    drained.phase = Phase::Stopping;
    drained.valid_until = 0;
    drained.revision += 1;
    let mut empty = claims;
    empty["pods"] = json!([]);
    empty["jobOutcome"] = Value::Null;
    let feed = json!({"management":signer.issue(&drained, "management", None, empty, 1012)?,
        "destroyed":signer.issue(&drained, "destroyed", Some("p"),
            json!({"stopped":true,"workspaceRemoved":true}), 1012)?});
    management::destroyed(&drained, &feed, &signer.public, 1013)?;
    assert!(management::destroyed(&drained, &feed, &signer.public, 1022).is_err());
    a.grant_revision = Some(8);
    assert!(verify_management(&a, &proof, &signer.public, 1002).is_err());
    assert!(
        signer
            .issue(&a, "running", Some("p"), json!({"rbac":true}), 1000)
            .is_err()
    );
    Ok(())
}

#[test]
fn require_ready_enrolled_node_with_guard_and_bundled_runtime() -> Result<()> {
    let p = assigned()?.placement;
    let node = json!({"metadata":{"uid":"node","name":p.node,"annotations":{"litek8s.dev/workload-guard-ready":"true"}},
        "spec":{"podCIDR":"10.42.0.0/24","podCIDRs":["10.42.0.0/24"]},
        "status":{"nodeInfo":{"containerRuntimeVersion":"crun://1","operatingSystem":"linux"},"conditions":[{"type":"Ready","status":"True"}]}});
    approved_node(&node, &p, "node")?;
    for (ptr, bad) in [
        ("/metadata/uid", json!("different")),
        (
            "/metadata/annotations/litek8s.dev~1workload-guard-ready",
            json!("false"),
        ),
        ("/status/nodeInfo/containerRuntimeVersion", json!("other")),
        ("/status/nodeInfo/operatingSystem", json!("other")),
        ("/spec/podCIDR", json!("10.42.0.1/24")),
        ("/spec/podCIDR", json!("10.42.0.0/32")),
        ("/spec/podCIDRs", json!(["10.42.0.0/24", "fd00::/64"])),
        (
            "/status/conditions",
            json!([{"type":"Ready","status":"True"},{"type":"Ready","status":"False"}]),
        ),
        ("/status/conditions/0/status", json!("False")),
    ] {
        let mut broken = node.clone();
        *broken.pointer_mut(ptr).unwrap() = bad;
        assert!(approved_node(&broken, &p, "node").is_err());
    }
    for field in [
        "litek8s.dev/pod-network-profile",
        "litek8s.dev/service-dataplane",
    ] {
        let mut broken = node.clone();
        broken["metadata"]["annotations"][field] = json!("external");
        assert!(approved_node(&broken, &p, "node").is_err());
    }
    let mut foreign = p.clone();
    foreign.bridge = "10.42.0.2:9443".parse()?;
    assert!(approved_node(&node, &foreign, "node").is_err());
    Ok(())
}

#[test]
fn terminal_proof_needs_one_matching_job_result_and_preserves_finish_time() -> Result<()> {
    let a = assigned()?;
    let mut j = crate::runner::tests::admitted_job(&a);
    j["spec"]["suspend"] = json!(false);
    j["status"] = json!({"conditions":[{"type":"Complete","status":"True"}]});
    assert!(job_outcome(&a, &j).is_none());
    j["status"]["completionTime"] = json!("1970-01-01T00:16:43Z");
    assert_eq!(job_outcome(&a, &j), Some(Outcome::Succeeded));
    j["status"]["conditions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"Failed","status":"True"}));
    assert!(job_outcome(&a, &j).is_none());
    j["status"] = json!({"conditions":[{"type":"Failed","status":"True"}]});
    assert_eq!(job_outcome(&a, &j), Some(Outcome::Failed));
    j["metadata"]["uid"] = json!("other");
    assert!(job_outcome(&a, &j).is_none());
    let mut p = admitted_pod(&a);
    p["status"]["containerStatuses"][0]["state"] = json!({
        "terminated":{"exitCode":0,"finishedAt":"1970-01-01T00:16:43Z","message":"secret"}});
    let out = redact(&p);
    assert_eq!(
        out["status"]["containerStatuses"][0]["state"]["terminated"],
        json!({"exitCode":0,"finishedAt":"1970-01-01T00:16:43Z"})
    );
    Ok(())
}
