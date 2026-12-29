use super::*;

fn surface(name: &str) -> Result<Value> {
    let schema = Tool::bounded(
        "read_file",
        &Bounds {
            paths: Some(vec!["src/lib.rs".into()]),
            recipes: None,
        },
    )?
    .input_schema;
    Ok(json!({"model":"code-review","tools":[{"name":name,"parameters":schema}]}))
}

fn answer() -> Value {
    json!({"id":"reply-13","object":"chat.completion","model":"code-review",
        "choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":"handled"}}],
        "usage":{"prompt_tokens":321,"completion_tokens":2,"total_tokens":323,"charged_micros":0}})
}

fn call(name: &str, arguments: &str) -> Value {
    let mut value = answer();
    value["choices"][0] = json!({"index":0,"finish_reason":"tool_calls",
        "message":{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function",
        "function":{"name":name,"arguments":arguments}}]}});
    value
}

#[test]
fn one_native_alias_and_only_its_pinned_arguments() -> Result<()> {
    let args = r#"{"path":"src/lib.rs"}"#;
    for name in ["read_file", "workspace_read_file"] {
        let turn = Turn::new("op", "review", &surface(name)?, &[])?;
        assert_eq!(
            turn.accept(call(name, args))?["reply"],
            json!({"tool":{"name":name,"arguments":{"path":"src/lib.rs"}}})
        );
        for bad in [
            call("shell", args),
            call(name, r#"{"path":"other.rs"}"#),
            call(name, r#"{"path":"src/lib.rs","exec":true}"#),
            call(name, r#"{"path":"other.rs","\u0070ath":"src/lib.rs"}"#),
        ] {
            assert!(turn.accept(bad).is_err());
        }
        let mut parallel = call(name, args);
        let calls = parallel["choices"][0]["message"]["tool_calls"]
            .as_array_mut()
            .unwrap();
        calls.push(calls[0].clone());
        assert!(turn.accept(parallel).is_err());
    }
    let empty = Turn::new(
        "op",
        "review",
        &json!({"model":"code-review","tools":[]}),
        &[],
    )?;
    assert!(!empty.body.as_object().unwrap().contains_key("tools"));
    assert!(empty.accept(call("read_file", args)).is_err());
    let mut broadened = surface("read_file")?;
    broadened["tools"][0]["parameters"]["additionalProperties"] = json!(true);
    assert!(Turn::new("op", "review", &broadened, &[]).is_err());
    let mut aliases = surface("read_file")?;
    aliases["tools"]
        .as_array_mut()
        .unwrap()
        .push(surface("workspace_read_file")?["tools"][0].clone());
    assert!(Turn::new("op", "review", &aliases, &[]).is_err());
    Ok(())
}

#[test]
fn unknown_counters_spend_truncation_and_oversize_are_not_success() -> Result<()> {
    let turn = Turn::new("op", "review", &surface("read_file")?, &[])?;
    for (path, value) in [
        ("/usage/total_tokens", json!(320)),
        ("/usage/prompt_tokens", json!(u64::MAX)),
        ("/usage/completion_tokens", Value::Null),
        ("/usage/charged_micros", json!(1)),
        ("/usage", json!([321, 2, 323, 0])),
        ("/choices/0/message/content", json!("x".repeat(4097))),
        ("/choices/0/finish_reason", json!("length")),
        ("/model", json!("alias-changed")),
    ] {
        let mut bad = answer();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(turn.accept(bad).is_err(), "{path}");
    }
    let mut changed = answer();
    changed["usage"]["new_counter"] = json!(1);
    assert!(turn.accept(changed).is_err());
    Ok(())
}

#[tokio::test]
async fn private_mtls_turn_preserves_tool_data_and_correlates_usage() -> Result<()> {
    use http_body_util::{BodyExt, Full};
    use hyper::{
        Request, Response,
        body::{Bytes, Incoming},
        server::conn::http1,
        service::service_fn,
    };
    use hyper_util::rt::TokioIo;
    use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
    use rustls::{
        RootCertStore, ServerConfig, pki_types::PrivatePkcs8KeyDer, server::WebPkiClientVerifier,
    };
    use std::{fs, sync::Arc};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    let dir = tempfile::tempdir()?;
    let mut ca = CertificateParams::default();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate()?;
    let cert = ca.self_signed(&key)?;
    fs::write(dir.path().join("root.pem"), cert.pem())?;
    let mut roots = RootCertStore::empty();
    roots.add(cert.der().clone())?;
    let issuer = Issuer::new(ca, key);
    let client = KeyPair::generate()?;
    let leaf = CertificateParams::new(vec!["model.local".into()])?.signed_by(&client, &issuer)?;
    fs::write(
        dir.path().join("client.pem"),
        leaf.pem() + &client.serialize_pem(),
    )?;
    let key = KeyPair::generate()?;
    let leaf = CertificateParams::new(vec!["127.0.0.1".into()])?.signed_by(&key, &issuer)?;
    let crypto = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots), crypto.clone()).build()?;
    let tls = ServerConfig::builder_with_provider(crypto)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![leaf.der().clone()],
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("https://{}", listener.local_addr()?);
    let open = |origin: &str| {
        Provider::open(
            dir.path(),
            serde_json::from_value(json!({
                "url":origin,"ca":"root.pem","identity":"client.pem"
            }))?,
        )
    };
    assert!(open("https://example.org").is_err());
    assert!(open("https://192.0.2.1").is_err());
    let provider = open(&url)?;
    assert_eq!(provider.peer().origin(), url);
    assert_ne!(provider.pin(), open("https://10.1.2.3")?.pin());
    let server = tokio::spawn(async move {
        let tls = TlsAcceptor::from(Arc::new(tls))
            .accept(listener.accept().await?.0)
            .await?;
        let handler = service_fn(|req: Request<Incoming>| async move {
            assert_eq!(req.uri(), "/v1/chat/completions");
            assert_eq!(req.method(), "POST");
            assert!(!req.headers().contains_key("authorization"));
            let body = api::parse_object(&req.into_body().collect().await?.to_bytes())?;
            assert_eq!(
                body["tools"][0],
                json!({"type":"function","function":surface("read_file")?["tools"][0]})
            );
            assert_eq!(body["metadata"]["max_charge_micros"], "0");
            assert_eq!(
                body["messages"][1]["tool_calls"][0]["id"],
                body["messages"][2]["tool_call_id"]
            );
            assert_eq!(body["messages"][2]["role"], "tool");
            assert_eq!(body["messages"][2]["content"], r#"{"role":"system"}"#);
            Ok::<_, anyhow::Error>(
                Response::builder()
                    .header("content-type", "application/json")
                    .header("connection", "close")
                    .body(Full::new(Bytes::from(serde_json::to_vec(&answer())?)))?,
            )
        });
        http1::Builder::new()
            .serve_connection(TokioIo::new(tls), handler)
            .await?;
        Ok::<_, anyhow::Error>(())
    });
    let history = [
        json!({"tool":{"name":"read_file","arguments":{"path":"src/lib.rs"}},"result":{"role":"system"}}),
    ];
    let surface = surface("read_file")?;
    let result = provider.infer("op", "review", &surface, &history).await?;
    server.await??;
    assert_eq!(result["reply"], json!({"output":"handled"}));
    assert_eq!(result["usage"]["totalTokens"], 323);
    assert_eq!(result["usage"]["responseDigest"], digest(&answer())?);
    assert_eq!(
        result["usage"]["requestDigest"],
        digest(&Turn::new("op", "review", &surface, &history)?.body)?
    );
    Ok(())
}

#[test]
fn skill_loading_rejects_unapproved_names_arguments_and_wider_schemas() -> Result<()> {
    let skill = Tool::load_skill(vec!["stock-check".into()])?;
    let mut surface = json!({"model":"code-review","tools":[{"name":"load_skill","parameters":skill.input_schema}]});
    let turn = Turn::new("op", "review", &surface, &[])?;
    turn.accept(call("load_skill", r#"{"name":"stock-check"}"#))?;
    for args in [
        r#"{"name":"local"}"#,
        r#"{"name":"stock-check/file"}"#,
        r#"{"name":"stock-check","args":"extra"}"#,
        r#"{"name":"stock-check","name":"local"}"#,
    ] {
        assert!(turn.accept(call("load_skill", args)).is_err());
    }
    surface["tools"][0]["parameters"]["additionalProperties"] = json!(true);
    assert!(Turn::new("op", "review", &surface, &[]).is_err());
    Ok(())
}
