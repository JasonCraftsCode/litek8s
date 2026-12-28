use super::*;
use ed25519_dalek::SigningKey;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

struct Fixture {
    root: tempfile::TempDir,
    coordinator: Coordinator,
    session: Session,
    signer: SigningKey,
}

fn budget() -> Budget {
    Budget {
        parent: None,
        ceiling: Amount {
            micros: 120,
            tokens: 100,
            outbound_bytes: 4096,
            requests: 4,
        },
        requests_per_minute: 4,
        concurrent: 2,
    }
}

fn setup(cap: Budget) -> Result<Fixture> {
    let root = tempfile::tempdir()?;
    let coordinator = Coordinator::open(&root.path().join("private.db"))?;
    let mut binding = crate::environment::demo_binding();
    binding.expires_at = now()? + 300;
    coordinator.create_budget(&binding.tenant, "shared", &cap)?;
    for child in ["child-a", "child-b"] {
        coordinator.create_budget(
            &binding.tenant,
            child,
            &Budget {
                parent: Some("shared".into()),
                ceiling: Amount {
                    micros: 1000,
                    ..budget().ceiling
                },
                ..budget()
            },
        )?;
    }
    binding.budget = "child-a".into();
    let signer = SigningKey::from_bytes(&[7; 32]);
    let route = Route {
        alias: "code-review".into(),
        origin: "https://provider.invalid".into(),
        model: "review-2026-12".into(),
        provider_account: "private/test".into(),
        region: "local".into(),
        data_policy: "ephemeral".into(),
        price: Price {
            revision: "price-1".into(),
            input: 2,
            output: 4,
            reasoning: 5,
            cache_read: 1,
            cache_write: 3,
        },
        ca_sha256: digest(&"fixture-ca")?,
        invoice_key: hex::encode(signer.verifying_key().to_bytes()),
        enforced_limits_evidence: digest(&"fixture-upstream-contract")?,
        verified_until: binding.expires_at,
        max_input_tokens: 16,
        max_output_tokens: 8,
        max_output_bytes: 32,
        cache_in_input: true,
        reasoning_in_output: true,
    };
    let session = Session {
        binding,
        subject: "user/mira".into(),
        rights_sha256: digest(&"narrow")?,
        session: "s1".into(),
        route,
    };
    Ok(Fixture {
        root,
        coordinator,
        session,
        signer,
    })
}

fn invoice(permit: &Permit, session: &Session) -> Invoice {
    Invoice {
        operation: permit.operation.clone(),
        request_sha256: permit.request.clone(),
        provider_account: session.route.provider_account.clone(),
        model: session.route.model.clone(),
        price_revision: session.route.price.revision.clone(),
        provider_request: "chatcmpl-1".into(),
        receipt: "inv-1".into(),
        native: Tokens {
            input: Some(8),
            output: Some(4),
            reasoning: Some(1),
            cache_read: Some(2),
            cache_write: Some(1),
            cache_in_input: true,
            reasoning_in_output: true,
        },
        charged_micros: 32,
    }
}

#[test]
fn durable_shared_ceiling_serializes_sibling_replicas_and_signed_late_billing() -> Result<()> {
    let f = setup(budget())?;
    let mut other = f.session.clone();
    other.binding.run = "sibling".into();
    other.binding.budget = "child-b".into();
    let a = f.coordinator.enroll(&f.session)?;
    let b = f.coordinator.enroll(&other)?;
    assert_ne!(a, b);
    let replica = Coordinator::open(&f.root.path().join("private.db"))?;
    let (one, two) = std::thread::scope(|scope| {
        let one = scope.spawn(|| f.coordinator.issue(&f.session, "k", "secret prompt"));
        let two = scope.spawn(|| replica.issue(&other, "k", "secret prompt"));
        (one.join().unwrap(), two.join().unwrap())
    });
    assert_ne!(one.is_ok(), two.is_ok());
    let (permit, winner, loser) = match (one, two) {
        (Ok(p), Err(_)) => (p, &f.session, &other),
        (Err(_), Ok(p)) => (p, &other, &f.session),
        _ => unreachable!(),
    };
    let operation = permit.operation.clone();
    let invoice = invoice(&permit, winner);
    f.coordinator.revoke(&permit.scope)?;
    drop(permit);
    let resumed = Coordinator::open(&f.root.path().join("private.db"))?;
    assert_eq!(resumed.exposure(&operation)?.0.micros, 88);
    assert!(resumed.issue(loser, "k", "after restart").is_err());
    let mut changed = invoice.clone();
    changed.native.cache_write = None;
    let sign = |i| Signed::issue(i, INVOICE_DOMAIN, &f.signer);
    assert!(resumed.settle(&sign(changed)?).is_err());
    assert!(
        resumed
            .settle(&Signed::issue(
                invoice.clone(),
                INVOICE_DOMAIN,
                &SigningKey::from_bytes(&[5; 32])
            )?)
            .is_err()
    );
    for field in ["price", "account", "digest", "charge", "model"] {
        let mut changed = invoice.clone();
        match field {
            "price" => changed.price_revision = "new".into(),
            "account" => changed.provider_account = "other".into(),
            "digest" => changed.request_sha256 = digest(&"other")?,
            "charge" => changed.charged_micros = 31,
            _ => changed.model = "fallback".into(),
        }
        assert!(resumed.settle(&sign(changed)?).is_err());
    }
    assert!(resumed.exposure(&operation)?.1);
    let signed = sign(invoice.clone())?;
    assert!(resumed.settle(&signed)?);
    assert!(!replica.settle(&signed)?);
    let (amount, pending) = resumed.exposure(&operation)?;
    assert_eq!((amount.micros, amount.tokens, pending), (32, 12, false));
    let second = resumed.issue(loser, "k", "after invoice")?;
    let mut reused = invoice;
    reused.operation = second.operation;
    reused.request_sha256 = second.request;
    assert!(resumed.settle(&sign(reused)?).is_err());
    let disk = std::fs::read(f.root.path().join("private.db"))?;
    assert!(!disk.windows(13).any(|v| v == b"secret prompt"));
    Ok(())
}

#[test]
fn scope_fences_route_rights_and_revoked_generations_without_carrying_history() -> Result<()> {
    let f = setup(budget())?;
    let scope = f.coordinator.enroll(&f.session)?;
    let permit = f.coordinator.issue(&f.session, "k", "red")?;
    for kind in [
        "model", "policy", "tenant", "owner", "subject", "rights", "session", "region", "price",
    ] {
        let mut changed = f.session.clone();
        match kind {
            "model" => changed.route.model = "fallback".into(),
            "policy" => changed.binding.policy_revision += 1,
            "tenant" => changed.binding.tenant = "foreign".into(),
            "owner" => changed.binding.owner = "new".into(),
            "subject" => changed.subject = "group/b".into(),
            "rights" => changed.rights_sha256 = digest(&"new")?,
            "session" => changed.session = "other".into(),
            "region" => changed.route.region = "us".into(),
            _ => changed.route.price.input += 1,
        }
        assert_ne!(changed.scope()?, scope);
        assert!(f.coordinator.issue(&changed, "b", "blue").is_err());
        assert!(f.coordinator.enroll(&changed).is_err());
    }
    let mut changed = f.session.clone();
    changed.binding.generation += 1;
    changed.binding.attempt = "fresh".into();
    changed.route.model = "review-next".into();
    f.coordinator.enroll(&changed)?;
    assert!(f.coordinator.live(&scope).is_err());
    f.coordinator.settle(&Signed::issue(
        invoice(&permit, &f.session),
        INVOICE_DOMAIN,
        &f.signer,
    )?)?;
    assert!(f.coordinator.issue(&changed, "k", "replayed").is_err());
    let next = f.coordinator.issue(&changed, "fresh", "blue")?;
    let body: Value = serde_json::from_slice(&next.body)?;
    assert_eq!(body["messages"], json!([{"role":"user","content":"blue"}]));
    assert_ne!(body["prompt_cache_key"], scope);
    assert_eq!(body["model"], changed.route.model);
    Ok(())
}

#[test]
fn distinct_rate_concurrency_and_inclusion_rules_fail_closed() -> Result<()> {
    for rate in [true, false] {
        let mut caps = budget();
        caps.ceiling.micros = 1000;
        if rate {
            caps.requests_per_minute = 1
        } else {
            caps.concurrent = 1
        }
        let f = setup(caps)?;
        f.coordinator.enroll(&f.session)?;
        f.coordinator.issue(&f.session, "k1", "one")?;
        let fail = f.coordinator.issue(&f.session, "k2", "two").err().unwrap();
        assert_eq!(
            fail.to_string(),
            if rate {
                "model_rate_limited"
            } else {
                "model_concurrency_limited"
            }
        );
    }
    let mut f = setup(budget())?;
    f.session.route.cache_in_input = false;
    f.session.route.reasoning_in_output = false;
    let native = Tokens {
        input: Some(5),
        output: Some(3),
        reasoning: Some(1),
        cache_read: Some(2),
        cache_write: Some(1),
        cache_in_input: false,
        reasoning_in_output: false,
    };
    assert_eq!(
        f.session.route.charge(native, 17)?,
        Amount::call(32, 12, 17)
    );
    f.session.route.enforced_limits_evidence.clear();
    assert!(f.coordinator.enroll(&f.session).is_err());
    Ok(())
}

#[derive(Clone, Copy)]
enum Reply {
    Complete,
    Partial,
    Stall,
    Redirect,
    Tool,
}

async fn provider(
    f: &mut Fixture,
    reply: Reply,
) -> Result<(Connector, tokio::task::JoinHandle<Result<()>>)> {
    let key = rcgen::KeyPair::generate()?;
    let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".into()])?.self_signed(&key)?;
    let ca = cert.pem();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.der().clone()],
        rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
    )?;
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    f.session.route.origin = format!("https://{}", listener.local_addr()?);
    f.session.route.ca_sha256 = hex::encode(Sha256::digest(ca.as_bytes()));
    let scope = f.coordinator.enroll(&f.session)?;
    let operation = f.session.operation("turn")?;
    let connector = Connector::new(f.session.route.clone(), ca.as_bytes(), "private-fixture")?;
    assert!(Connector::new(f.session.route.clone(), b"other", "private-fixture").is_err());
    let server = tokio::spawn(async move {
        let (socket, _) = timeout(Duration::from_secs(3), listener.accept()).await??;
        let mut socket = tls.accept(socket).await?;
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            ensure!(request.len() < 4096, "headers");
            request.push(socket.read_u8().await?);
        }
        let headers = String::from_utf8(request)?.to_ascii_lowercase();
        ensure!(
            headers.starts_with("post /v1/chat/completions http/1.1")
                && headers.contains("authorization: bearer private-fixture")
                && headers.contains(&format!("idempotency-key: {operation}")),
            "wrong_headers"
        );
        let len: usize = headers
            .lines()
            .find_map(|l| l.strip_prefix("content-length: "))
            .context("missing_length")?
            .parse()?;
        ensure!(len <= 65536, "request_limit");
        let mut body = vec![0; len];
        socket.read_exact(&mut body).await?;
        let message: Value = serde_json::from_slice(&body)?;
        ensure!(
            message
                == json!({"model":"review-2026-12","messages":[{"role":"user","content":"hello"}],
            "max_completion_tokens":8,"stream":true,"stream_options":{"include_usage":true},"store":false,
            "prompt_cache_key":scope}),
            "request_changed"
        );
        if matches!(reply, Reply::Redirect) {
            socket.write_all(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /foreign\r\nContent-Length: 0\r\n\r\n").await?;
        } else {
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").await?;
            let chunk = |delta: Value, stop: Value| {
                format!(
                    "data: {}\r\n\r\n",
                    json!({"id":"chatcmpl-1","object":"chat.completion.chunk",
                "created":1,"model":"review-2026-12","choices":[{"index":0,"delta":delta,"finish_reason":stop}]})
                )
            };
            let first = if matches!(reply, Reply::Tool) {
                json!({"tool_calls":[{"name":"bash"}]})
            } else {
                json!({"role":"assistant","content":"hél"})
            };
            let bytes = chunk(first, Value::Null);
            let split = bytes.find('é').map_or(12, |i| i + 1);
            socket.write_all(&bytes.as_bytes()[..split]).await?;
            tokio::task::yield_now().await;
            socket.write_all(&bytes.as_bytes()[split..]).await?;
            if matches!(reply, Reply::Stall) {
                let mut buf = [0u8; 4];
                let closed = timeout(Duration::from_secs(3), socket.read(&mut buf)).await?;
                ensure!(closed.is_err() || closed? == 0, "stream_not_closed");
                return Ok(());
            }
            if matches!(reply, Reply::Complete) {
                socket
                    .write_all(chunk(json!({"content":"lo"}), json!("stop")).as_bytes())
                    .await?;
                let usage = json!({"id":"chatcmpl-1","object":"chat.completion.chunk","created":1,
                    "model":"review-2026-12","choices":[],"usage":{"prompt_tokens":8,"completion_tokens":4,
                    "total_tokens":12,"prompt_tokens_details":{"cached_tokens":2},
                    "completion_tokens_details":{"reasoning_tokens":1}}});
                socket
                    .write_all(format!("data: {usage}\n\ndata: [DONE]\n\n").as_bytes())
                    .await?;
            }
        }
        socket.shutdown().await?;
        ensure!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err(),
            "transparent_retry"
        );
        Ok(())
    });
    Ok((connector, server))
}

#[tokio::test]
async fn real_tls_streams_split_text_and_requires_a_consistent_signed_invoice() -> Result<()> {
    let mut f = setup(budget())?;
    let (connector, server) = provider(&mut f, Reply::Complete).await?;
    let permit = f.coordinator.issue(&f.session, "turn", "hello")?;
    let invoice = invoice(&permit, &f.session);
    let mut text = String::new();
    connector
        .stream(permit, &f.coordinator, |piece| {
            text.push_str(piece);
            Ok(())
        })
        .await?;
    server.await??;
    assert_eq!(text, "héllo");
    assert!(f.coordinator.exposure(&invoice.operation)?.1);
    let mut wrong = invoice.clone();
    wrong.provider_request = "chatcmpl-other".into();
    assert!(
        f.coordinator
            .settle(&Signed::issue(wrong, INVOICE_DOMAIN, &f.signer)?)
            .is_err()
    );
    let mut wrong = invoice.clone();
    wrong.native.output = Some(3);
    wrong.charged_micros = 28;
    assert!(
        f.coordinator
            .settle(&Signed::issue(wrong, INVOICE_DOMAIN, &f.signer)?)
            .is_err()
    );
    assert!(
        f.coordinator
            .settle(&Signed::issue(invoice, INVOICE_DOMAIN, &f.signer)?)?
    );
    Ok(())
}

#[tokio::test]
async fn revocation_closes_a_stalled_socket_without_releasing_its_charge() -> Result<()> {
    let mut f = setup(budget())?;
    let (connector, server) = provider(&mut f, Reply::Stall).await?;
    let permit = f.coordinator.issue(&f.session, "turn", "hello")?;
    let invoice = invoice(&permit, &f.session);
    let scope = permit.scope.clone();
    let mut seen = 0;
    let result = timeout(
        Duration::from_secs(2),
        connector.stream(permit, &f.coordinator, |_| {
            seen += 1;
            f.coordinator.revoke(&scope)
        }),
    )
    .await?;
    assert!(result.is_err());
    server.await??;
    assert_eq!(seen, 1);
    assert!(f.coordinator.exposure(&invoice.operation)?.1);
    assert!(
        f.coordinator
            .settle(&Signed::issue(invoice, INVOICE_DOMAIN, &f.signer)?)?
    );
    Ok(())
}

#[tokio::test]
async fn denied_redirect_tool_and_incomplete_stream_preserve_the_entire_hold() -> Result<()> {
    for kind in [Reply::Redirect, Reply::Tool, Reply::Partial] {
        let mut f = setup(budget())?;
        let (connector, server) = provider(&mut f, kind).await?;
        let permit = f.coordinator.issue(&f.session, "turn", "hello")?;
        let id = permit.operation.clone();
        let mut emitted = Vec::new();
        assert!(
            connector
                .stream(permit, &f.coordinator, |s| {
                    emitted.push(s.to_owned());
                    Ok(())
                })
                .await
                .is_err()
        );
        server.await??;
        assert_eq!(emitted.len(), usize::from(matches!(kind, Reply::Partial)));
        assert_eq!(f.coordinator.exposure(&id)?.0.micros, 88);
        assert!(f.coordinator.issue(&f.session, "turn", "hello").is_err());
    }
    Ok(())
}
