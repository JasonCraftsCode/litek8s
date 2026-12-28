use super::{Operation::*, Owner, Profile, journal::Journal, template, workflow::*};
use crate::kube::{podsecurity, validation};
use anyhow::Result;
use clap::ValueEnum;
use serde_json::json;

fn owner() -> Owner {
    Owner {
        cluster_uid: "cluster-1".into(),
        namespace: "demo".into(),
        namespace_uid: "ns-1".into(),
        principal: "alice".into(),
        uid: "user-1".into(),
    }
}

fn options() -> super::Start {
    serde_json::from_value(json!({"profile":"mock"})).unwrap()
}

#[test]
fn trusted_route_only_projects_an_attempt_scoped_gateway_token() -> Result<()> {
    let args = serde_json::from_value(json!({"profile":"trusted-oci"}))?;
    let mut run = Run::new(owner(), &args, 10)?;
    run.live = Some(serde_json::from_value(json!({
        "image":format!("example.test/agent@sha256:{}", "1".repeat(64)),
        "requires_image_grant":false
    }))?);
    let plain = run.template();
    let pod = &plain["job"]["spec"]["template"];
    assert_eq!(pod["spec"]["volumes"].as_array().unwrap().len(), 1);
    assert!(pod["metadata"]["annotations"].is_null());
    run.live.as_mut().unwrap().route = Some("approved".into());
    let routed = run.template();
    let pod = &routed["job"]["spec"]["template"];
    assert_eq!(pod["metadata"]["annotations"], json!({"litek8s.dev/egress-route":"approved"}));
    assert_eq!(pod["spec"]["automountServiceAccountToken"], false);
    assert_eq!(pod["spec"]["volumes"][1]["projected"]["sources"][0]["serviceAccountToken"],
        json!({"audience":"litek8s.dev/egress","expirationSeconds":600,"path":"token"}));
    assert_eq!(pod["spec"]["containers"][0]["resources"], plain["job"]["spec"]["template"]["spec"]["containers"][0]["resources"]);
    run.live.as_mut().unwrap().shared_gateway = true;
    let shared = run.template();
    let projected = &shared["job"]["spec"]["template"]["spec"]["volumes"][1]["projected"]["sources"];
    assert_eq!(projected, &json!([{"serviceAccountToken":{
        "audience":"litek8s.dev/agentgateway","expirationSeconds":600,"path":"token"
    }}]));
    Ok(())
}

#[test]
fn fixed_template_and_closed_profiles() -> Result<()> {
    assert!(serde_json::from_value::<super::Start>(json!({})).is_err());
    for field in ["image", "hostPath", "pod", "privileged", "untrusted", "qualified", "pvc"] {
        assert!(serde_json::from_value::<super::Start>(json!({"profile":"mock", (field):true})).is_err());
    }
    for p in Profile::value_variants() {
        if !matches!(p, Profile::Mock | Profile::TrustedOci) {
            assert!(p.qualify().unwrap_err().to_string().contains("effective runtime: none"));
        }
    }
    let run = Run::new(owner(), &options(), 10)?;
    let template = run.template();
    let sa = &template["service_account"];
    let job = &template["job"];
    let spec = &job["spec"];
    let pod = &spec["template"];
    let container = &pod["spec"]["containers"][0];
    assert!(validation::validate("batch", "Job", job, None).is_empty());
    assert!(podsecurity::violations(podsecurity::Level::Restricted, pod).is_empty());
    assert_eq!(spec["suspend"], true);
    assert_eq!(spec["backoffLimit"], 0);
    assert_eq!(spec["activeDeadlineSeconds"], 900);
    assert_eq!(spec["ttlSecondsAfterFinished"], 300);
    assert_eq!(container["resources"]["limits"], json!({"cpu":"250m","memory":"128Mi","ephemeral-storage":"64Mi"}));
    assert_eq!(container["resources"]["limits"], container["resources"]["requests"]);
    assert_eq!(sa["metadata"]["name"], pod["spec"]["serviceAccountName"]);
    assert_eq!(sa["automountServiceAccountToken"], false);
    assert_eq!(pod["spec"]["automountServiceAccountToken"], false);
    let annotations = &pod["metadata"]["annotations"];
    assert_eq!(annotations["litek8s.dev/attempt-id"], run.attempt_id);
    assert_eq!(annotations["litek8s.dev/run-id"], run.run_id);
    assert_eq!(annotations["litek8s.dev/egress-route"], template::ROUTE);
    let volumes = pod["spec"]["volumes"].as_array().unwrap();
    assert_eq!(volumes.len(), 2);
    assert_eq!(volumes[0]["emptyDir"]["sizeLimit"], "64Mi");
    assert_eq!(
        volumes[1]["projected"]["sources"][0]["serviceAccountToken"],
        json!({"expirationSeconds":600, "path":"token", "audience":"litek8s.dev/egress"})
    );
    for forbidden in ["hostPID", "hostIPC", "hostNetwork", "hostPath", "kubeconfig", "secretKeyRef", "docker.sock"] {
        assert!(!template.to_string().contains(forbidden));
    }
    Ok(())
}

#[test]
fn approvals_and_hard_caps_fail_closed() -> Result<()> {
    for key in ["requests", "cost_micros", "tokens", "outbound_bytes"] {
        let opts = serde_json::from_value(json!({"profile":"mock",(key):0}))?;
        assert!(Run::new(owner(), &opts, 1).is_err());
    }
    assert!(Run::new(owner(), &super::Start { seconds: 3601, ..options() }, 1).is_err());
    let mut run = Run::new(owner(), &options(), 1)?;
    run.phase = Phase::WaitingForApproval;
    let attempt = run.attempt_id.clone();
    let mut wrong = run.intent();
    wrong["arguments"]["artifact"] = json!("different.json");
    assert!(run.approve(&digest(&wrong), 2).is_err());
    let hash = digest(&run.intent());
    assert!(run.approve(&hash, run.deadline).is_err());
    run.approve(&hash, 2)?;
    assert!(run.reserve(&attempt, 2, false).is_err());
    run.owner.principal = "bob".into();
    assert!(run.reserve(&attempt, 2, true).is_err());
    run.owner = owner();
    run.reserve(&attempt, 2, true)?;
    assert!(run.reserve(&attempt, 2, true).is_err());
    assert!(run.reconcile(Some(Usage { tokens: 129, ..ACTUAL })).is_err());
    run.reconcile(None)?;
    assert_eq!(run.phase, Phase::Review);
    assert!(run.reserved.is_some());
    assert!(run.retry(3).is_err());
    assert!(run.check_lease(&attempt, 3).is_err());
    Ok(())
}

#[test]
fn lost_reply_retry_partition_cancel_restart_and_cleanup() -> Result<()> {
    let root = tempfile::tempdir()?;
    let actor = owner();
    let run = Run::new(actor.clone(), &options(), 100)?;
    let id = run.run_id.clone();
    let first = run.attempt_id.clone();
    let status = || Status { run_id: id.clone() };
    let step = |attempt: &str| Step { run_id: id.clone(), attempt_id: attempt.to_owned() };
    // Reopen and reacquire the lock for every transition as separate clients do.
    let apply = |op| Journal::open(root.path(), &actor)?.apply(&actor, op, None, 110);
    Journal::open(root.path(), &actor)?.apply(&actor, Start(options()), Some(run), 100)?;
    for stranger in [
        Owner { principal: "bob".into(), ..owner() },
        Owner { uid: "recreated".into(), ..owner() },
        Owner { namespace_uid: "recreated".into(), ..owner() },
        Owner { cluster_uid: "other".into(), ..owner() },
    ] {
        assert!(Journal::open(root.path(), &stranger)?.apply(&stranger, status(), None, 100).is_err());
    }
    assert_eq!(apply(step(&first))?["phase"], "running");
    let pending = apply(step(&first))?;
    let approval_digest = pending["approval_digest"].as_str().unwrap().to_owned();
    apply(Approve { run_id: id.clone(), approval_digest })?;
    let dropped = apply(step(&first))?;
    assert_eq!(dropped["reserved"]["requests"], 1);
    assert_eq!(dropped["spent"]["requests"], 0);
    let replacement = apply(Retry { run_id: id.clone(), attempt_id: first.clone() })?;
    assert_eq!(replacement["budget"], dropped["budget"]);
    assert_eq!(replacement["operation"], dropped["operation"]);
    assert_eq!(replacement["deadline"], dropped["deadline"]);
    let second = replacement["attempt_id"].as_str().unwrap();
    assert_ne!(first, second);
    assert!(apply(step(&first)).is_err());
    apply(step(second))?;
    let cancelled = apply(Cancel { run_id: id.clone() })?;
    assert_eq!(cancelled["phase"], "cancelling");
    assert!(cancelled["lease"].is_null());
    assert_eq!(apply(status())?["cleanup_pending"], true);
    assert!(apply(Retry { run_id: id.clone(), attempt_id: second.to_owned() }).is_err());
    let dir = std::fs::read_dir(root.path())?.next().unwrap()?.path();
    let count = |ext: &str| std::fs::read_dir(&dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|x| x == ext)).count();
    assert_eq!(count("sandbox"), 2);
    let done = apply(step(second))?;
    assert_eq!(done["phase"], "cancelled");
    assert_eq!(done["cleanup_pending"], false);
    assert_eq!(done["spent"], json!(ACTUAL));
    assert_eq!(apply(step(second))?, done);
    assert_eq!(count("receipt"), 1);
    assert_eq!(count("sandbox"), 0);
    assert!(apply(Export { run_id: id }).is_err());
    Ok(())
}

#[test]
fn concurrency_deadline_and_lease_fencing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let actor = owner();
    let journal = Journal::open(root.path(), &actor)?;
    let start = |now| journal.apply(&actor, Start(options()), Some(Run::new(owner(), &options(), now)?), now);
    let first = start(1)?;
    start(1)?;
    assert!(start(2).is_err());
    let expired = journal.apply(&actor, Status { run_id: first["run_id"].as_str().unwrap().into() }, None, 901)?;
    assert_eq!(expired["phase"], "expired");
    assert!(expired["lease"].is_null());
    start(901)?;
    let mut run = Run::new(owner(), &options(), 1)?;
    let old = run.attempt_id.clone();
    run.phase = Phase::Running;
    assert!(run.check_lease(&old, run.deadline).is_err());
    run.retry(2)?;
    run.phase = Phase::Running;
    assert!(run.check_lease(&old, 3).is_err());
    assert!(run.finish(&old, 3).is_err());
    assert!(run.reserve(&old, 3, true).is_err());
    run.cancel();
    assert!(run.check_lease(&run.attempt_id, 3).is_err());
    Ok(())
}

#[test]
fn profile_permissions_and_explicit_caps() -> Result<()> {
    use super::permissions;
    for key in ["tokens", "requests", "outbound_bytes", "cost_micros"] {
        let args = serde_json::from_value(json!({"profile":"trusted-oci",(key):1}))?;
        assert!(Run::new(owner(), &args, 1).is_err());
    }
    assert!(permissions(&Start(options()), "system:serviceaccount:demo:worker", None).is_err());
    let logs = permissions(&Logs { run_id: "id".into() }, "alice", None)?;
    assert!(logs.contains(&("", "pods", "list", "")));
    assert!(logs.contains(&("", "pods", "get", "log")));
    Ok(())
}
