//! Real journal, review and Pod evidence. Inject only the private provider
//! result so cancellation can be interleaved precisely.
use super::*;
use crate::harness::{
    Catalog,
    worker::{Driver, Worker},
};
use std::fs;

fn setup(root: &Path) -> Result<(Coordinator, EncodingKey)> {
    let (verifier, keys) = key("verifier")?;
    fs::write(root.join("verifier.json"), keys.to_string())?;
    fs::write(root.join("gateway.json"), key("gateway")?.1.to_string())?;
    fs::write(root.join("proofs.json"), "{}")?;
    let image = format!("example.test/worker@sha256:{}", "c".repeat(64));
    let site = root.join("site.json");
    fs::write(&site,json!({"tenant":"shop-8","profile":"trusted-http","tlsConfig":"tls.json",
        "placement":{"clusterUid":"x","namespace":"actors-jobs","namespaceUid":"n","image":image,
            "route":"inventory","node":"worker","bridge":"10.42.0.1:9443"},
        "gatewayKeys":"gateway.json","database":"journal.db","verifierKeys":"verifier.json","evidence":"proofs.json"}).to_string())?;
    let mut settings = Settings::load(&site)?;
    let peer = |name: &str, port: u16| -> Result<Value> {
        let pair = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
        fs::write(root.join(format!("{name}.pem")), pair.cert.pem())?;
        fs::write(
            root.join(name),
            pair.cert.pem() + &pair.signing_key.serialize_pem(),
        )?;
        Ok(
            json!({"url":format!("https://127.0.0.1:{port}"),"ca":root.join(format!("{name}.pem")),"identity":root.join(name)}),
        )
    };
    let mut runtime: resident::Config = parse(json!({
        "generation":1,"tlsConfig":"unused","clusterKeys":"unused",
        "inventory":peer("delivery",8443)?,"reconciliation":peer("recovery",8443)?,
        "review":{"harness":"rig@1","image":image,"requester":"user/ana","owner":"user/mira",
            "tools":["read_file","propose_patch","request_test","load_skill"],"model":peer("model",8444)?,
            "snapshot":{"skills":{"stock-check":"Check the stock.","other":"Do not expose."},"files":{"src/lib.rs":"base","Cargo.toml":"private"},"editable":"src/lib.rs"}}
    }))?;
    let peers = runtime.peers()?;
    runtime
        .review
        .as_mut()
        .unwrap()
        .resolve(root, settings.placement.as_ref().unwrap(), peers)?;
    settings.gateway_keys = None;
    settings.execution = Some(runtime);
    let c = Coordinator::open(settings)?;
    accept(&c)?;
    Ok((c, verifier))
}

#[test]
fn reviewed_channel_rejects_extra_tools_replays_and_late_completions() -> Result<()> {
    for cancel in [true, false] {
        let trial = tempfile::tempdir()?;
        let root = trial.path();
        let (mut c, verifier) = setup(root)?;
        let now = i64::try_from(identity::now()?)?;
        let draft = json!({"requestKey":"review","actor":SUPPORT,"actorVersion":1,"profile":"review",
            "input":"Inspect this snapshot","deadline":now+240,"tools":["read_file","propose_patch","request_test"],
            "optionalTools":["shell"]});
        for (field, value) in [("tools", json!(["shell"])), ("harness", json!("goose@1"))] {
            let mut bad = draft.clone();
            bad[field] = value;
            call(&c, "requester", "runs", bad, 503)?;
        }
        let preview = call(&c, "requester", "access/preview", draft.clone(), 200)?;
        assert_eq!(preview["dispatch"], false);
        assert_eq!(
            call(&c, "reviewer", "requests", Value::Null, 200)?["items"],
            json!([])
        );
        let start = call(&c, "requester", "runs", draft.clone(), 202)?;
        assert_eq!(preview["digest"], start["digest"]);
        assert_eq!(
            call(&c, "reviewer", "requests", Value::Null, 200)?["items"][0]["requestId"],
            start["runId"]
        );
        assert_eq!(start["intent"]["omitted"], json!(["shell"]));
        assert_eq!(start, call(&c, "requester", "runs", draft, 200)?);
        assert_eq!(
            call(&c, "runner", "assignments", Value::Null, 200)?["items"],
            json!([])
        );
        approve(&c, &start)?;
        let a: Assignment =
            parse(call(&c, "runner", "assignments", Value::Null, 200)?["items"][0].clone())?;
        let (issuer, cluster) = key("cluster")?;
        let evidence = root.join("proofs.json");
        let observe = |rev, event| {
            call(
                &c,
                "runner",
                &format!("attempts/{}/observations", a.attempt),
                json!({"revision":rev,"generation":1,"observedAt":identity::now()?,"event":event}),
                200,
            )
        };
        observe(
            1,
            json!({"type":"registered","jobUid":"job","accountUid":"sa"}),
        )?;
        observe(2, json!({"type":"starting"}))?;
        let name = format!("agent-{}", a.attempt);
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some("cluster".into());
        let token = encode(
            &header,
            &json!({"iss":"https://kubernetes.default.svc.cluster.local",
        "aud":["litek8s.dev/agentgateway"],"nbf":now,"iat":now,"exp":now+600,
        "sub":format!("system:serviceaccount:actors-jobs:{name}"),
        "kubernetes.io":{"namespace":"actors-jobs","serviceaccount":{"name":name,"uid":"sa"},"pod":{"uid":"p","name":"worker-pod"}},
        "litek8s.dev":{"attempt":a.attempt,"route":"inventory","run":a.run,"jobUid":"job"}}),
            &issuer,
        )?;
        let running = json!({"type":"running","podUid":"p","podName":"worker-pod","guardExpiry":now+10,
        "grantRevision":1,"access":"fullControl"});
        let mut assigned = call(&c, "runner", "assignments", Value::Null, 200)?["items"][0].clone();
        assigned["podName"] = json!("worker-pod");
        assigned["podUid"] = json!("p");
        let projection = gateway::Projection::from_token(&a, &token, &cluster, now)?;
        let send = |c: &Coordinator, worker: Value, answer: Option<Value>| {
            let mut body = json!({"worker":worker});
            if let Some(v) = answer {
                body["completion"] = v;
            }
            c.handle_call(
                Caller {
                    role: "gateway".into(),
                    tenant: a.tenant.clone(),
                    subject: "service/gateway".into(),
                    fresh: false,
                },
                "POST",
                &format!("/v1alpha1/attempts/{}/readiness", a.attempt),
                body,
                Source::Local(Some(gateway::Handoff::Readiness(&projection))),
            )
        };
        let ready = json!({"kind":"ready","harness":"rig@1"});
        assert_eq!(send(&c, ready.clone(), None)?.0, 503);
        fs::write(
            &evidence,
            management::signed_snapshot(&assigned, 1, now, &verifier)?.to_string(),
        )?;
        observe(3, running)?;
        assert_eq!(
            send(&c, json!({"kind":"ready","harness":"pi@1"}), None)?.0,
            403
        );
        let (code, value) = send(&c, ready.clone(), None)?;
        assert_eq!(code, 200);
        assert!(!value.to_string().contains("private"));
        let plan = &value["plan"];
        let catalog: Catalog = parse(plan["catalog"].clone())?;
        let surface = api::parse_object(&Worker::project(Driver::Rig, &catalog)?.model_payload()?)?;
        let event = |sequence: u64, mut v: Value| {
            v["run"] = json!(a.run);
            v["generation"] = json!(1);
            v["sequence"] = json!(sequence);
            v
        };
        let model = |n| event(n, json!({"kind":"model","surface":surface}));
        assert_eq!(send(&c, model(1), None)?.0, 403);
        let list = event(
            1,
            json!({"kind":"mcp","request":{"id":1,"jsonrpc":"2.0","method":"tools/list","params":{}}}),
        );
        assert_eq!(send(&c, list, None)?.1["response"], catalog.discovery(1));
        let mut broader = model(2);
        broader["surface"]["tools"][0]["name"] = json!("shell");
        assert_eq!(send(&c, broader, None)?.0, 403);
        assert_eq!(send(&c, model(2), None)?.0, 201);
        // Reopen the journal while the outcome is unknown. No second send.
        c.db = Mutex::new(Journal::open(&root.join("journal.db"))?);
        assert_eq!(send(&c, model(2), None)?.0, 409);
        let answer = json!({"reply":{"tool":{"name":"read_file","arguments":{"path":"src/lib.rs"}}},
            "usage":{"providerRequest":"m1"}});
        let path = format!("runs/{}", a.run);
        if cancel {
            call(
                &c,
                "requester",
                &format!("{path}/cancel"),
                json!({"revision":1}),
                200,
            )?;
            assert_eq!(send(&c, model(2), Some(answer))?.0, 403);
            assert_eq!(
                call(&c, "requester", &path, Value::Null, 200)?["unresolved"],
                true
            );
            let usage = json!({"providerRequest":"m1"});
            c.late_model_usage(&a.run, "other-operation", &usage)?;
            assert_eq!(
                call(&c, "requester", &path, Value::Null, 200)?["unresolved"],
                true
            );
            for _ in 0..2 {
                c.late_model_usage(&a.run, &digest(&(&a.attempt, model(2)))?, &usage)?;
            }
            let v = call(&c, "requester", &path, Value::Null, 200)?;
            assert_eq!(v["unresolved"], false);
            assert_eq!(v["usage"], json!([usage]));
            assert_eq!(v["status"], "cancelled");
            assert!(v.get("result").is_none());
            continue;
        }
        let model_reply = send(&c, model(2), Some(answer))?;
        assert_eq!(model_reply.0, 200);
        assert_eq!(send(&c, model(2), None)?, model_reply);
        let read = |file: &str| {
            event(
                3,
                json!({"kind":"mcp","request":{"jsonrpc":"2.0","id":3,"method":"tools/call",
            "params":{"name":"read_file","arguments":{"path":file}}}}),
            )
        };
        assert_eq!(send(&c, read("Cargo.toml"), None)?.0, 403);
        assert_eq!(
            send(&c, read("src/lib.rs"), None)?.1["response"]["result"]["content"][0]["text"],
            "base"
        );
        let ticket = send(&c, model(4), None)?;
        assert_eq!(ticket.0, 201);
        assert_eq!(ticket.1["history"].as_array().unwrap().len(), 1);
        assert_eq!(
            send(
                &c,
                model(4),
                Some(json!({"reply":{"output":"ready"},"usage":{"providerRequest":"m2"}}))
            )?
            .0,
            200
        );
        let result = event(5, json!({"kind":"result","output":"ready"}));
        assert_eq!(send(&c, result.clone(), None)?.0, 200);
        assert_eq!(send(&c, result, None)?.0, 200);
        let view = call(&c, "requester", &path, Value::Null, 200)?;
        assert_eq!(view["result"]["output"], "ready");
        assert!(view.get("artifacts").is_none());
        assert_eq!(view["usage"].as_array().unwrap().len(), 2);
        assert_eq!(
            send(
                &c,
                event(5, json!({"kind":"result","output":"changed"})),
                None
            )?
            .0,
            409
        );
        assert_eq!(
            call(&c, "requester", &path, Value::Null, 200)?["status"],
            "quarantined"
        );
        assert_eq!(send(&c, ready, None)?.0, 403);
    }
    Ok(())
}

#[test]
fn review_only_admits_explicitly_selected_skills() -> Result<()> {
    let trial = tempfile::tempdir()?;
    let (c, _) = setup(trial.path())?;
    let now = i64::try_from(identity::now()?)?;
    let draft = json!({"requestKey":"skills","actor":SUPPORT,"actorVersion":1,"profile":"review",
        "input":"Review","deadline":now+240,"tools":["load_skill"],"skills":["stock-check"]});
    for (field, value) in [
        ("skills", json!([])),
        ("skills", json!(["other", "other"])),
        ("skills", json!(["local"])),
        ("tools", json!([])),
        ("optionalTools", json!(["load_skill"])),
    ] {
        let mut bad = draft.clone();
        bad[field] = value;
        call(&c, "requester", "access/preview", bad, 503)?;
    }
    let preview = call(&c, "requester", "access/preview", draft.clone(), 200)?;
    assert_eq!(
        preview["intent"]["skills"],
        json!({"stock-check":crate::environment::digest(&"Check the stock.")?})
    );
    assert!(!preview.to_string().contains("Check the stock."));
    assert!(!preview.to_string().contains("Do not expose."));
    let submitted = call(&c, "requester", "runs", draft.clone(), 202)?;
    assert_eq!(preview["digest"], submitted["digest"]);
    let mut changed = draft;
    changed["skills"] = json!(["other"]);
    call(&c, "requester", "runs", changed, 409)?;
    Ok(())
}
