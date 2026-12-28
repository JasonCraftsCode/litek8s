//! One process per synthetic site. Both processes serve exactly the same
//! continuously authorized HTTP and MCP paths through the real signer.
use super::*;
use std::sync::{Condvar, atomic::AtomicBool};
use tokio::sync::Notify;

struct Projections {
    original: String,
    next: String,
    overlap: Value,
    retired: Value,
    invalid: Vec<(&'static str, String)>,
}

fn projections() -> Result<Projections> {
    let (old, first) = super::super::key("cluster")?;
    let (new, second) = super::super::key("cluster-next")?;
    let mut h = Header::new(Algorithm::ES256);
    h.kid = Some("cluster".into());
    let now = now();
    let claims = json!({"iss":"https://kubernetes.default.svc.cluster.local",
        "aud":["litek8s.dev/agentgateway"],"nbf":now,"iat":now,"exp":now+600,
        "sub":"system:serviceaccount:actors-jobs:agent-a",
        "kubernetes.io":{"namespace":"actors-jobs","serviceaccount":{"name":"agent-a","uid":"sa"},
            "pod":{"name":"agent-a-123","uid":"p"}},
        "litek8s.dev":{"route":"inventory","run":"r","attempt":"a","jobUid":"j"}});
    let original = encode(&h, &claims, &old)?;
    let mut invalid = vec![];
    for (name, path, value) in [
        ("issuer", "/iss", json!("https://other.invalid")),
        ("audience", "/aud", json!(["litek8s.dev/actors/inventory"])),
        (
            "extraAudience",
            "/aud",
            json!(["litek8s.dev/agentgateway", "another"]),
        ),
        (
            "duplicateAudience",
            "/aud",
            json!(["litek8s.dev/agentgateway", "litek8s.dev/agentgateway"]),
        ),
        ("expired", "/exp", json!(now - 1)),
        ("future", "/nbf", json!(now + 300)),
        ("overlong", "/exp", json!(now + 601)),
        (
            "accountSubject",
            "/sub",
            json!("system:serviceaccount:actors-jobs:agent-b"),
        ),
        ("namespace", "/kubernetes.io/namespace", json!("other-jobs")),
        (
            "accountName",
            "/kubernetes.io/serviceaccount/name",
            json!("agent-b"),
        ),
        (
            "accountUid",
            "/kubernetes.io/serviceaccount/uid",
            json!("old-sa"),
        ),
        ("podUid", "/kubernetes.io/pod/uid", json!("old-pod")),
        ("podName", "/kubernetes.io/pod/name", json!("agent-a-789")),
        ("route", "/litek8s.dev/route", json!("unapproved")),
        ("jobUid", "/litek8s.dev/jobUid", json!("prior-job")),
        ("run", "/litek8s.dev/run", json!("prior-run")),
        ("attempt", "/litek8s.dev/attempt", json!("prior-attempt")),
    ] {
        let mut changed = claims.clone();
        *changed
            .pointer_mut(path)
            .context("invalid fixture pointer")? = value;
        invalid.push((name, encode(&h, &changed, &old)?));
    }
    let mut modified = claims.clone();
    modified["kubernetes.io"]["node"] = json!({"name":"old-worker"});
    invalid.push(("node", encode(&h, &modified, &old)?));
    let mut modified = claims.clone();
    modified["kubernetes.io"]["secret"] = json!({"name":"unbound"});
    invalid.push(("secretBound", encode(&h, &modified, &old)?));
    let (unrelated, _) = super::super::key("unrelated")?;
    invalid.push(("otherIssuerKey", encode(&h, &claims, &unrelated)?));
    h.kid = Some("not-enrolled".into());
    invalid.push(("unknownKeyId", encode(&h, &claims, &old)?));
    h.kid = Some("cluster-next".into());
    let next = encode(&h, &claims, &new)?;
    Ok(Projections {
        original,
        next,
        overlap: json!({"keys":[first["keys"][0],second["keys"][0]]}),
        retired: second,
        invalid,
    })
}

async fn start(mode: Mode, dir: &Path, proxy: SocketAddr, signer: SocketAddr) -> Result<Listener> {
    match mode {
        Mode::Agentgateway => launch(dir, proxy, signer, false).await,
        Mode::Direct => launch_direct(dir, proxy, signer, false).await,
    }
}
fn job_client(directory: &Path) -> Result<Client> {
    Ok(Client::builder()
        .no_proxy()
        .https_only(true)
        .http1_only()
        .tls_certs_only([Certificate::from_pem(&fs::read(directory.join("ca.pem"))?)?])
        .tls_version_min(reqwest::tls::Version::TLS_1_3)
        .pool_max_idle_per_host(1)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(4))
        .build()?)
}

fn atomic_keys(directory: &Path, name: &str, keys: &Value) -> Result<()> {
    let temp = directory.join("jwks.new");
    fs::write(&temp, serde_json::to_vec(keys)?)?;
    fs::rename(temp, directory.join(name))?;
    Ok(())
}

struct Gate {
    pause: AtomicBool,
    entered: Notify,
    release: (Mutex<bool>, Condvar),
    calls: AtomicUsize,
}

impl Gate {
    fn accept(&self, path: &str, body: &Value, expected: &Value) -> Result<(u16, Value)> {
        self.calls.fetch_add(1, SeqCst);
        ensure!(
            path == OP && body == expected,
            "identity or request changed en route"
        );
        if self.pause.swap(false, SeqCst) {
            self.entered.notify_one();
            let (lock, condition) = &self.release;
            let (release, _) = condition
                .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(3), |flag| !*flag)
                .unwrap();
            ensure!(*release, "ingress shutdown was not observed");
        }
        Ok((202, summary("pending")))
    }
}

pub(super) async fn exercise(mode: Mode) -> Result<Value> {
    let site = Site::new()?;
    let dir = site.dir.path();
    let provider = site.inventory().await?;
    let proxy = free_port()?;
    let signer = free_port()?;
    ensure!(proxy != signer, "listener and signer addresses conflict");
    let jwt = projections()?;
    let mut bridge = Bridge::new()?;
    bridge.projection = jwt.original.clone();
    bridge.cluster = jwt.overlap.clone();
    configure_signing(&site, &mut bridge)?;
    let next_pem = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?.serialize_pem();
    let next_signer = EncodingKey::from_ec_pem(next_pem.as_bytes())?;
    let mut next_key = json!(Jwk::from_encoding_key(&next_signer, Algorithm::ES256)?);
    next_key["kid"] = json!("bridge-next");
    bridge.keys["keys"]
        .as_array_mut()
        .unwrap()
        .push(next_key.clone());
    let mut request = bridge.signed(false)?;
    request.as_object_mut().unwrap().remove("assertion");
    let gate = Arc::new(Gate {
        pause: AtomicBool::new(false),
        entered: Notify::new(),
        release: (Mutex::new(false), Condvar::new()),
        calls: AtomicUsize::new(0),
    });
    let inspect = gate.clone();
    let expected = request.clone();
    let url = site
        .protected(&bridge, &provider, move |path, body| {
            inspect.accept(path, &body, &expected)
        })
        .await?;
    let initial = start_signer(&site, &bridge, &url, signer).await?;
    let directory = listener_directory(dir)?;
    for forbidden in [
        "signing.pem",
        "gateway.pem",
        "ready.pem",
        "dispatch.pem",
        "adapter.json",
    ] {
        ensure!(
            !directory.join(forbidden).try_exists()?,
            "unexpected listener credential"
        );
    }
    let check_log = || -> Result<()> {
        let log = fs::read_to_string(directory.join("gateway.log"))?;
        ensure!(
            !log.contains(&jwt.original)
                && !log.contains(&jwt.next)
                && jwt.invalid.iter().all(|(_, token)| !log.contains(token)),
            "credential logged"
        );
        Ok(())
    };
    let listener = start(mode, &directory, proxy, signer).await?;
    let job = job_client(dir)?;
    let target = format!("https://{proxy}{OP}");
    let mcp = format!("https://{proxy}/v1alpha1/mcp");
    let submit = |token: &str| job.post(&target).bearer_auth(token).json(&request);
    let list = |token: &str| {
        job.post(&mcp)
            .bearer_auth(token)
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18")
            .json(&json!({"jsonrpc":"2.0","method":"tools/list","id":1,"params":{}}))
    };
    for token in [&jwt.original, &jwt.next] {
        assert_eq!(list(token).send().await?.status(), 200);
        let result = submit(token)
            .header("x-tenant", "unrelated")
            .header("x-actor", "untrusted")
            .header("x-user", "other")
            .header("impersonate-user", "other")
            .header("x-forwarded-client-cert", "unexpected")
            .header("x-actor-assertion", "provided")
            .send()
            .await?;
        ensure!(
            result.status() == 202,
            "identity headers changed a valid pending operation: {}",
            result.status()
        );
        let data = result.json::<Value>().await?;
        ensure!(
            data["status"] == "pending" && data.get("intent").is_none(),
            "unexpected disclosure"
        );
    }
    assert_eq!(gate.calls.load(SeqCst), 2);
    for (name, token) in &jwt.invalid {
        for (path, req) in [("http", submit(token)), ("mcp", list(token))] {
            let code = req.send().await?.status();
            ensure!(
                matches!(code.as_u16(), 401 | 403),
                "{name} on {path} returned {code}"
            );
        }
    }
    for req in [
        job.post(&target)
            .header("x-actor-assertion", "forged")
            .json(&request),
        job.post(&target).bearer_auth("malformed").json(&request),
        job.post(&target)
            .bearer_auth(&jwt.next)
            .json(&bridge.signed(false)?),
        job.post(&target)
            .bearer_auth(&jwt.next)
            .json(&json!({"attempt":"stale"})),
    ] {
        let code = req.send().await?.status();
        ensure!(
            matches!(code.as_u16(), 401 | 403),
            "bad credentials or envelope: {code}"
        );
    }
    let signer_url = format!("https://{signer}{OP}");
    let inventory_url = format!("{provider}/v1alpha1/inventory/deliver");
    let signed = bridge.signed(false)?;
    for (dst, body) in [
        (&signer_url, &request),
        (&url, &signed),
        (&inventory_url, &order()),
    ] {
        ensure!(
            job.post(dst)
                .bearer_auth(&jwt.next)
                .json(body)
                .send()
                .await
                .is_err(),
            "direct TLS hop accepted an uncredentialed Job"
        );
        let code = site
            .client("ready")?
            .post(dst)
            .bearer_auth(&jwt.next)
            .json(body)
            .send()
            .await?
            .status();
        ensure!(code == 403, "wrong private caller accepted: {code}");
    }
    assert_eq!(
        site.client("other")?
            .post(&url)
            .json(&signed)
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(
        site.client("gateway")?
            .post(&url)
            .header("x-tenant", "another")
            .json(&signed)
            .send()
            .await?
            .status(),
        403
    );
    assert_eq!(gate.calls.load(SeqCst), 2);

    // Leave the outer listener on its overlapping snapshot. The signer
    // already requires the replacement, even on an existing front end.
    atomic_keys(dir, "cluster-jwks.json", &jwt.retired)?;
    for req in [submit(&jwt.original), list(&jwt.original)] {
        assert_eq!(req.send().await?.status(), 403);
    }
    assert_eq!(submit(&jwt.next).send().await?.status(), 202);
    assert_eq!(gate.calls.load(SeqCst), 3);
    // Withdraw the old assertion verifier at the connector. The coordinator
    // still trusts both. Stale signer output must not cross the connector.
    atomic_keys(dir, "gateway.json", &json!({"keys":[next_key]}))?;
    assert_eq!(submit(&jwt.next).send().await?.status(), 403);
    assert_eq!(gate.calls.load(SeqCst), 3);
    initial.abort();
    timeout(Duration::from_secs(2), async {
        while !initial.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    let cfg = dir.join("adapter.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&cfg)?)?;
    settings["keyId"] = json!("bridge-next");
    fs::write(dir.join("signing.pem"), next_pem)?;
    fs::write(&cfg, serde_json::to_vec(&settings)?)?;
    let task = tokio::spawn(async move { gateway::run(&cfg).await });
    let active = task.abort_handle();
    wait_ready(signer, task).await?;
    assert_eq!(submit(&jwt.next).send().await?.status(), 202);
    assert_eq!(gate.calls.load(SeqCst), 4);

    // Stop exactly one listener while an authenticated proposal awaits its
    // reply. The workload must observe transport loss with no fallback.
    gate.pause.store(true, SeqCst);
    let inflight = tokio::spawn(submit(&jwt.next).send());
    timeout(Duration::from_secs(2), gate.entered.notified()).await?;
    drop(listener);
    *gate.release.0.lock().unwrap() = true;
    gate.release.1.notify_one();
    ensure!(
        inflight.await?.is_err() && submit(&jwt.next).send().await.is_err(),
        "listener loss was hidden"
    );
    assert_eq!(gate.calls.load(SeqCst), 5);
    check_log()?;
    atomic_keys(&directory, "cluster-jwks.json", &jwt.retired)?;
    let listener = start(mode, &directory, proxy, signer).await?;
    ensure!(
        matches!(
            submit(&jwt.original).send().await?.status().as_u16(),
            401 | 403
        ),
        "retired projection accepted"
    );
    assert_eq!(submit(&jwt.next).send().await?.status(), 202);
    assert_eq!(gate.calls.load(SeqCst), 6);
    let mut captured = request.clone();
    captured["assertion"] = json!(gateway::sign(
        &bridge.assignment,
        &jwt.next,
        &jwt.retired,
        &next_signer,
        "bridge-next",
        "POST",
        &request,
        now()
    )?);
    Queue::cancel(&bridge.db.lock().unwrap(), "shop-8", "r")?;
    for req in [
        submit(&jwt.next),
        list(&jwt.next),
        site.client("gateway")?.post(&url).json(&captured),
    ] {
        assert_eq!(req.send().await?.status(), 403);
    }
    assert_eq!(gate.calls.load(SeqCst), 6);
    let db = Inventory::open(&dir.join("inventory.db"))?;
    assert_eq!(db.counts("shop-8", "inventory/shop-8")?, (0, 0));
    drop(listener);
    active.abort();
    check_log()?;
    Ok(
        json!({"invalidProjectionsPerProtocol":jwt.invalid.len(),"pendingProposals":6,
        "plainJobPrivateHopsRejected":3,"wrongPeerPrivateHopsRejected":3,
        "clusterRotation":true,"assertionRotation":true,"inFlightDisconnect":true,
        "staleJobRejected":true,"claims":0,"providerEffects":0}),
    )
}
