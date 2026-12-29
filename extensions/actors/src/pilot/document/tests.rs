use super::*;
use crate::{environment::demo_binding, harness::connected::Snapshot};
use rustls::pki_types::PrivatePkcs8KeyDer;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_rustls::TlsAcceptor;

const HOST: &str = "docs.example.org";
const TEXT: &str = "A plain documentation example.\n";

fn document() -> Document {
    Document {
        origin: format!("https://{HOST}"),
        path: "/library/guide.txt".into(),
        addresses: vec![Ipv4Addr::new(93, 184, 216, 34)],
        ca_pem: String::new(),
        max_bytes: 2048,
        sha256: hash(TEXT.as_bytes()),
    }
}

#[test]
fn only_exact_dns_names_and_unambiguous_paths_are_accepted() -> Result<()> {
    assert_eq!(document().host()?, HOST);
    for origin in [
        "http://docs.example.org",
        "https://docs.example.org:443",
        "https://docs.example.org/",
        "https://user@docs.example.org",
        "https://127.0.0.1",
        "https://0x7f.0.0.1",
        "https://docs.example.org?query",
        "https://docs.example.org#fragment",
        "https://metadata",
        "https://metadata.google.internal",
        "https://docs.local",
    ] {
        assert!(
            Document {
                origin: origin.into(),
                ..document()
            }
            .host()
            .is_err(),
            "{origin}"
        );
    }
    for path in [
        "/../secret",
        "//metadata",
        "/a%2fb",
        "/file?x=secret",
        "/file#anchor",
        "/line\r\nCookie: secret",
        "/a\\b",
    ] {
        assert!(
            Document {
                path: path.into(),
                ..document()
            }
            .host()
            .is_err(),
            "{path}"
        );
    }
    Ok(())
}

#[test]
fn a_single_unapproved_dns_answer_blocks_the_entire_request() -> Result<()> {
    let doc = document();
    let approved = "93.184.216.34:443".parse()?;
    assert_eq!(doc.destination([approved].into_iter())?, approved);
    assert!(doc.destination([].into_iter()).is_err());
    for extra in [
        "93.184.216.35:443",
        "93.184.216.34:80",
        "[::1]:443",
        "[::ffff:127.0.0.1]:443",
    ] {
        assert!(
            doc.destination([approved, extra.parse()?].into_iter())
                .is_err()
        );
    }
    for ip in [
        "0.0.0.0",
        "10.1.2.3",
        "100.100.100.200",
        "127.0.0.1",
        "168.63.129.16",
        "169.254.169.254",
        "172.16.0.1",
        "192.0.0.1",
        "192.168.1.1",
        "198.18.0.1",
        "203.0.113.9",
        "224.0.0.1",
        "255.255.255.255",
    ] {
        let mut bad = document();
        bad.addresses.push(ip.parse()?);
        assert!(bad.host().is_err());
        let other = SocketAddr::new(ip.parse()?, 443);
        assert!(bad.destination([approved, other].into_iter()).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn reject_modified_policy_and_context_before_dns() -> Result<()> {
    let path = tempfile::NamedTempFile::new()?;
    let raw = br#"{"origin":"https://docs.example.org","addresses":["93.184.216.34"],
        "path":"/file","maxBytes":200,"caPem":"fixture","sha256":"invalid","context":"project"}"#;
    std::fs::write(path.path(), raw)?;
    let error = stage(path.path(), &"0".repeat(64)).await.unwrap_err();
    assert_eq!(error.to_string(), "document_approval_changed");
    let error = stage(path.path(), &hash(raw)).await.unwrap_err();
    assert!(error.to_string().contains("unknown field"));
    Ok(())
}

// Exercise the direct TLS transport separately from the public address
// check. No production option can select this loopback listener.
async fn exchange(
    mut doc: Document,
    status: &str,
    headers: &str,
    body: &str,
) -> Result<Result<Value>> {
    let key = rcgen::KeyPair::generate()?;
    let cert = rcgen::CertificateParams::new(vec![HOST.into()])?.self_signed(&key)?;
    doc.ca_pem = cert.pem();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.der().clone()],
        PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
    )?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let serve = async {
        let (socket, _) = listener.accept().await?;
        let mut stream = TlsAcceptor::from(Arc::new(config)).accept(socket).await?;
        let mut bytes = vec![];
        while !bytes.ends_with(b"\r\n\r\n") {
            ensure!(bytes.len() < 1024, "oversized fixture request");
            bytes.push(stream.read_u8().await?);
        }
        let request = String::from_utf8(bytes)?;
        let mut lines = request.lines();
        assert_eq!(lines.next(), Some("GET /library/guide.txt HTTP/1.1"));
        let mut fields = lines.filter(|s| !s.is_empty()).collect::<Vec<_>>();
        fields.sort_unstable();
        assert_eq!(
            fields,
            [
                "accept: text/plain",
                "connection: close",
                "host: docs.example.org"
            ]
        );
        stream
            .write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{headers}\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await?;
        stream.shutdown().await?;
        Ok::<_, anyhow::Error>(())
    };
    let (served, reply) = timeout(Duration::from_secs(3), async {
        tokio::join!(serve, doc.get(doc.host().unwrap(), address, "test-pin"))
    })
    .await?;
    served?;
    Ok(reply)
}

#[tokio::test]
async fn pinned_text_is_only_a_readable_blob_in_the_next_snapshot() -> Result<()> {
    let result = exchange(
        document(),
        "200 OK",
        "Content-Type: text/plain; charset=utf-8",
        TEXT,
    )
    .await??;
    assert_eq!(result["source"]["sha256"], document().sha256);
    let mut files = result["files"].clone();
    files["src/lib.rs"] = json!("pub const VALUE: u8 = 0;");
    let snapshot: Snapshot =
        serde_json::from_value(json!({"files":files,"editable":"src/lib.rs"}))?;
    let binding = demo_binding();
    let pin = snapshot.catalog(&binding, &["read_file".into(), "propose_patch".into()])?;
    let mut request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "name":"read_file","arguments":{"path":TARGET}}});
    let reply = snapshot.mcp(&binding, &pin, None, &request)?;
    assert_eq!(reply["response"]["result"]["content"][0]["text"], TEXT);
    request["params"] = json!({"name":"propose_patch","arguments":{"path":TARGET,"before":"example","after":"other"}});
    assert!(snapshot.mcp(&binding, &pin, None, &request).is_err());
    Ok(())
}

#[tokio::test]
async fn reject_redirects_encodings_unpinned_bytes_and_unsafe_text() -> Result<()> {
    let plain = "Content-Type: text/plain";
    for (status, headers) in [
        (
            "302 Found",
            "Content-Type: text/plain\r\nLocation: https://127.0.0.1/",
        ),
        (
            "200 OK",
            "Content-Type: text/plain\r\nContent-Encoding: gzip",
        ),
        ("200 OK", "Content-Type: text/html"),
        (
            "200 OK",
            "Content-Type: text/plain\r\nContent-Type: text/plain",
        ),
    ] {
        assert!(exchange(document(), status, headers, TEXT).await?.is_err());
    }
    assert!(
        exchange(document(), "200 OK", plain, "changed")
            .await?
            .is_err()
    );
    for body in [
        "a\0b".to_owned(),
        "\x1b[1m".to_owned(),
        "x".repeat(2049),
        "\n".repeat(2048),
    ] {
        let doc = Document {
            sha256: hash(body.as_bytes()),
            ..document()
        };
        assert!(exchange(doc, "200 OK", plain, &body).await?.is_err());
    }
    Ok(())
}
