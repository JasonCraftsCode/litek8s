//! A probe succeeds only on a complete grpc.health.v1.Health/Check RPC.

use std::time::Duration;

use anyhow::{Result, ensure};
use futures_util::StreamExt;
use hyper::http::uri::Scheme;
use prost::Message;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

use super::{Dial, PodRuntime, ProbeTarget, dial, host_port, mark_unroutable, probe_tls};
use crate::kube::grpc::GrpcClient;

#[derive(Message)]
struct HealthCheckRequest {
    #[prost(string, tag = "1")]
    service: String,
}

#[derive(Message)]
struct HealthCheckResponse {
    #[prost(int32, tag = "1")]
    status: i32,
}

const SERVING: i32 = 1;

pub(super) async fn check(
    rt: &impl PodRuntime,
    action: &Value,
    target: &ProbeTarget,
    timeout: Duration,
) -> Result<bool> {
    let Some(port) = action["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
    else {
        return Ok(false);
    };
    let host = &target.host;
    match dial(host, port, target).await {
        Dial::Refused => Ok(false),
        Dial::Direct(tcp) => health(tcp, host, port, action, timeout).await,
        Dial::InPod(sandbox, remember) => {
            // The sandbox supplies a byte stream, not the health verdict.
            // Keep the relay in the probe task so cancellation drops both ends.
            let command = vec!["nc".into(), host.clone(), port.to_string()];
            let mut session = rt.exec(&sandbox, command, false, true).await?;
            let (read, mut write) = tokio::io::duplex(8192);
            let relay = async move {
                while let Some(chunk) = session.output.next().await {
                    let (channel, bytes) = chunk?;
                    if channel == 1 {
                        write.write_all(&bytes).await?;
                    }
                }
                Ok::<_, anyhow::Error>(())
            };
            let io = tokio::io::join(read, session.input);
            let probe = health(io, host, port, action, timeout);
            tokio::pin!(probe);
            let ok = tokio::select! {
                result = &mut probe => result?,
                closed = relay => { closed?; probe.await? }
            };
            if let Some(key) = remember.filter(|_| ok) {
                mark_unroutable(&key);
            }
            Ok(ok)
        }
    }
}

async fn health(
    io: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    host: &str,
    port: u16,
    action: &Value,
    timeout: Duration,
) -> Result<bool> {
    let authority = host_port(host, port).parse()?;
    let client = match action["mode"].as_str().unwrap_or("Plaintext") {
        "Plaintext" => GrpcClient::connected(io, authority, Scheme::HTTP).await?,
        "TLS" => {
            let tls = probe_tls(io, host, vec![b"h2".to_vec()]).await?;
            ensure!(tls.get_ref().1.alpn_protocol() == Some(b"h2"), "missing h2");
            GrpcClient::connected(tls, authority, Scheme::HTTPS).await?
        }
        _ => return Ok(false),
    };
    let request = HealthCheckRequest {
        service: action["service"].as_str().unwrap_or_default().to_owned(),
    };
    let reply = client
        .unary(
            "/grpc.health.v1.Health/Check",
            request.encode_to_vec(),
            timeout,
        )
        .await?;
    Ok(HealthCheckResponse::decode(reply)?.status == SERVING)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use http_body_util::{BodyExt, StreamBody};
    use hyper::body::{Bytes, Frame, Incoming};
    use hyper::{Request, Response, service::service_fn};
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use serde_json::json;
    use std::sync::Arc;

    async fn serve(
        io: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
        status: u8,
        trailer: &'static str,
    ) {
        let service = service_fn(move |req: Request<Incoming>| async move {
            assert_eq!(req.uri().path(), "/grpc.health.v1.Health/Check");
            let body = req.into_body().collect().await?.to_bytes();
            // Uncompressed HealthCheckRequest { service: "db" }.
            assert_eq!(&body[..], &[0, 0, 0, 0, 4, 10, 2, b'd', b'b']);
            let mut trailers = hyper::HeaderMap::new();
            trailers.insert("grpc-status", trailer.parse().unwrap());
            let frames = stream::iter([
                Ok::<_, std::convert::Infallible>(Frame::data(Bytes::from(vec![
                    0, 0, 0, 0, 2, 8, status,
                ]))),
                Ok(Frame::trailers(trailers)),
            ]);
            Ok::<_, hyper::Error>(
                Response::builder()
                    .header("content-type", "application/grpc")
                    .body(StreamBody::new(frames))
                    .unwrap(),
            )
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(io), service)
            .await;
    }

    #[tokio::test]
    async fn only_serving_with_successful_trailers_is_healthy() {
        for (mode, status, trailer, expected) in [
            ("Plaintext", 1, "0", true),
            ("Plaintext", 2, "0", false),
            ("Plaintext", 1, "12", false),
            ("TLS", 1, "0", true),
            ("TLS", 2, "0", false),
        ] {
            let (server, client) = tokio::io::duplex(8192);
            let peer = async {
                if mode == "TLS" {
                    let cert =
                        rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
                    let key =
                        rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der());
                    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
                    let mut config = rustls::ServerConfig::builder_with_provider(provider)
                        .with_safe_default_protocol_versions()
                        .unwrap()
                        .with_no_client_auth()
                        .with_single_cert(vec![cert.cert.der().clone()], key.into())
                        .unwrap();
                    config.alpn_protocols = vec![b"h2".to_vec()];
                    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(config))
                        .accept(server)
                        .await
                        .unwrap();
                    serve(tls, status, trailer).await;
                } else {
                    serve(server, status, trailer).await;
                }
            };
            let action = json!({"mode":mode,"service":"db"});
            let limit = Duration::from_secs(3);
            let check = health(client, "127.0.0.1", 5000, &action, limit);
            let (result, ()) = tokio::time::timeout(limit, async { tokio::join!(check, peer) })
                .await
                .unwrap();
            if trailer == "0" {
                assert_eq!(result.unwrap(), expected);
            } else {
                assert!(result.is_err());
            }
        }
    }
}
