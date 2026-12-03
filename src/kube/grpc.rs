//! Bounded gRPC framing over a reusable HTTP/2 connection. The caller owns
//! protobuf schemas and decides how to recover from failed mutations.

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use http_body_util::{BodyExt, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Buf, Bytes, Frame, Incoming};
use hyper::client::conn::http2::{self, SendRequest};
use hyper::http::uri::{Authority, Scheme};
use hyper::{HeaderMap, Request, Response, Uri};
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, UnixStream};
use tokio::sync::{Mutex, mpsc};

const MAX_MESSAGE: usize = 16 * 1024 * 1024;
type Body = UnsyncBoxBody<Bytes, Infallible>;

#[derive(Debug)]
pub(crate) struct GrpcStatus {
    pub code: u32,
    pub message: String,
}

impl std::fmt::Display for GrpcStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "gRPC status {}: {}", self.code, self.message)
    }
}

impl std::error::Error for GrpcStatus {}

enum Endpoint {
    Unix(PathBuf),
    Tcp {
        tls: Option<Arc<rustls::ClientConfig>>,
    },
}

pub(crate) struct GrpcClient {
    endpoint: Endpoint,
    scheme: Scheme,
    authority: Authority,
    connection: Mutex<Option<SendRequest<Body>>>,
}

impl GrpcClient {
    pub fn unix(path: PathBuf) -> Self {
        Self {
            endpoint: Endpoint::Unix(path),
            scheme: Scheme::HTTP,
            authority: Authority::from_static("localhost"),
            connection: Mutex::new(None),
        }
    }

    pub fn tcp(endpoint: &str, tls: Option<Arc<rustls::ClientConfig>>) -> Result<Self> {
        let endpoint: Uri = endpoint.parse().context("invalid gRPC endpoint URL")?;
        let scheme = endpoint
            .scheme()
            .context("gRPC endpoint requires an http or https scheme")?
            .clone();
        ensure!(
            (scheme == Scheme::HTTPS && tls.is_some()) || (scheme == Scheme::HTTP && tls.is_none()),
            "gRPC endpoint scheme and TLS configuration disagree"
        );
        let authority = endpoint
            .authority()
            .context("gRPC endpoint requires a host")?
            .clone();
        ensure!(
            !authority.as_str().contains('@')
                && endpoint.path() == "/"
                && endpoint.query().is_none(),
            "gRPC endpoint must contain only the scheme, host and optional port"
        );
        Ok(Self {
            endpoint: Endpoint::Tcp { tls },
            scheme,
            authority,
            connection: Mutex::new(None),
        })
    }

    async fn connect(&self) -> Result<SendRequest<Body>> {
        let mut cached = self.connection.lock().await;
        if let Some(sender) = cached.as_ref().filter(|sender| !sender.is_closed()) {
            return Ok(sender.clone());
        }
        let sender = match &self.endpoint {
            Endpoint::Unix(path) => {
                let socket = UnixStream::connect(path)
                    .await
                    .with_context(|| format!("connect to {}", path.display()))?;
                handshake(socket).await?
            }
            Endpoint::Tcp { tls } => {
                let host = self.authority.host().trim_matches(['[', ']']);
                let port =
                    self.authority
                        .port_u16()
                        .unwrap_or(if tls.is_some() { 443 } else { 80 });
                let socket = TcpStream::connect((host, port))
                    .await
                    .context("connect to gRPC endpoint")?;
                socket.set_nodelay(true)?;
                match tls {
                    Some(tls) => {
                        let name = rustls::pki_types::ServerName::try_from(host.to_string())
                            .context("invalid gRPC TLS server name")?;
                        let mut config = (**tls).clone();
                        config.alpn_protocols = vec![b"h2".to_vec()];
                        let stream = tokio_rustls::TlsConnector::from(Arc::new(config))
                            .connect(name, socket)
                            .await
                            .context("gRPC TLS handshake")?;
                        ensure!(
                            stream.get_ref().1.alpn_protocol() == Some(b"h2"),
                            "gRPC endpoint did not negotiate HTTP/2"
                        );
                        handshake(stream).await?
                    }
                    None => handshake(socket).await?,
                }
            }
        };
        *cached = Some(sender.clone());
        Ok(sender)
    }

    /// Bound dialing the way kubelet bounds a device-plugin connection.
    /// The RPC that follows can use a background context.
    pub(crate) async fn establish(&self, timeout: Duration) -> Result<()> {
        tokio::time::timeout(timeout, self.connect())
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "timed out dialing gRPC endpoint after {}s",
                    timeout.as_secs()
                )
            })?
            .map(|_| ())
    }

    async fn request(
        &self,
        path: &str,
        body: Body,
        timeout: Option<Duration>,
        metadata: Option<(&'static str, &'static str)>,
    ) -> Result<Response<Incoming>> {
        let uri = Uri::builder()
            .scheme(self.scheme.clone())
            .authority(self.authority.clone())
            .path_and_query(path)
            .build()?;
        let mut request = Request::post(uri)
            .header("content-type", "application/grpc")
            .header("te", "trailers");
        if let Some(timeout) = timeout {
            let deadline_ms = timeout.as_millis().clamp(1, 99_999_999);
            request = request.header("grpc-timeout", format!("{deadline_ms}m"));
        }
        if let Some((name, value)) = metadata {
            request = request.header(name, value);
        }
        let request = request.body(body)?;
        let response = self
            .connect()
            .await?
            .send_request(request)
            .await
            .context("send gRPC request")?;
        ensure!(
            response.status().is_success(),
            "gRPC endpoint returned HTTP {}",
            response.status()
        );
        ensure!(
            response
                .headers()
                .get("content-type")
                .is_some_and(|value| value.as_bytes().starts_with(b"application/grpc")),
            "gRPC endpoint returned an invalid content type"
        );
        status(response.headers())?;
        Ok(response)
    }

    pub async fn unary(
        &self,
        path: &str,
        message: impl Into<Bytes>,
        timeout: Duration,
    ) -> Result<Bytes> {
        self.call(path, message, Some(timeout)).await
    }

    /// `timeout` of `None` matches kubelet device-plugin `Allocate` and
    /// `GetPreferredAllocation`: no `grpc-timeout` and no client deadline.
    pub(crate) async fn call(
        &self,
        path: &str,
        message: impl Into<Bytes>,
        timeout: Option<Duration>,
    ) -> Result<Bytes> {
        let message = record(message.into())?;
        let receive = async {
            let response = self
                .request(path, Full::new(message).boxed_unsync(), timeout, None)
                .await?;
            let mut stream = GrpcStream::new(response, None);
            let payload = stream
                .recv()
                .await?
                .context("missing gRPC response message")?;
            ensure!(
                stream.recv().await?.is_none(),
                "multiple gRPC unary response messages"
            );
            Ok(payload)
        };
        match timeout {
            Some(timeout) => tokio::time::timeout(timeout, receive)
                .await
                .with_context(|| format!("gRPC deadline expired for {path}"))?,
            None => receive.await,
        }
    }

    /// Start a bidirectional stream with an optional initial message. The
    /// timeout bounds opening the stream. A caller may impose its own timeout
    /// on subsequent sends and receives.
    pub async fn stream(
        &self,
        path: &str,
        initial: Option<Bytes>,
        timeout: Duration,
        metadata: (&'static str, &'static str),
    ) -> Result<GrpcStream> {
        let (tx, rx) = mpsc::channel(8);
        if let Some(message) = initial {
            tx.try_send(record(message)?)
                .context("queue initial gRPC message")?;
        }
        let frames = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv()
                .await
                .map(|message| (Ok::<_, Infallible>(Frame::data(message)), rx))
        });
        // The stream is expected to outlive the time allowed to open it.
        let request = self.request(
            path,
            StreamBody::new(frames).boxed_unsync(),
            Some(Duration::from_secs(86_400)),
            Some(metadata),
        );
        let response = tokio::time::timeout(timeout, request)
            .await
            .with_context(|| format!("gRPC deadline expired opening {path}"))??;
        Ok(GrpcStream::new(response, Some(tx)))
    }

    pub async fn server_stream(
        &self,
        path: &str,
        message: impl Into<Bytes>,
        timeout: Option<Duration>,
        deadline: Option<Duration>,
    ) -> Result<GrpcStream> {
        let body = Full::new(record(message.into())?).boxed_unsync();
        let request = self.request(path, body, deadline, None);
        let response = match timeout {
            Some(timeout) => tokio::time::timeout(timeout, request)
                .await
                .with_context(|| format!("gRPC deadline expired opening {path}"))??,
            None => request.await?,
        };
        Ok(GrpcStream::new(response, None))
    }
}

async fn handshake(
    io: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
) -> Result<SendRequest<Body>> {
    let (sender, conn) = http2::handshake(TokioExecutor::new(), TokioIo::new(io))
        .await
        .context("open gRPC HTTP/2 connection")?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    Ok(sender)
}

fn record(message: Bytes) -> Result<Bytes> {
    ensure!(
        message.len() <= MAX_MESSAGE,
        "gRPC request exceeds the message limit"
    );
    let mut out = Vec::with_capacity(5 + message.len());
    out.push(0);
    out.extend_from_slice(&(message.len() as u32).to_be_bytes());
    out.extend_from_slice(&message);
    Ok(out.into())
}

fn status(headers: &HeaderMap) -> Result<bool> {
    let Some(code) = headers.get("grpc-status") else {
        return Ok(false);
    };
    let code: u32 = code.to_str()?.parse().context("invalid gRPC status code")?;
    if code != 0 {
        let message = headers
            .get("grpc-message")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        return Err(GrpcStatus { code, message }.into());
    }
    Ok(true)
}

pub(crate) struct GrpcStream {
    tx: Option<mpsc::Sender<Bytes>>,
    body: Incoming,
    buffered: prost::bytes::BytesMut,
    done: bool,
}

impl GrpcStream {
    fn new(response: Response<Incoming>, tx: Option<mpsc::Sender<Bytes>>) -> Self {
        let done = response.headers().contains_key("grpc-status");
        Self {
            tx,
            body: response.into_body(),
            buffered: Default::default(),
            done,
        }
    }

    pub async fn send(&self, message: impl Into<Bytes>) -> Result<()> {
        self.tx
            .as_ref()
            .context("gRPC request stream closed")?
            .send(record(message.into())?)
            .await
            .context("gRPC request stream closed")
    }

    pub fn finish_send(&mut self) {
        self.tx.take();
    }

    pub async fn recv(&mut self) -> Result<Option<Bytes>> {
        loop {
            if self.buffered.len() >= 5 {
                ensure!(
                    self.buffered[0] == 0,
                    "unsupported compressed gRPC response"
                );
                let len = u32::from_be_bytes(self.buffered[1..5].try_into()?) as usize;
                ensure!(
                    len <= MAX_MESSAGE,
                    "gRPC response exceeds the message limit"
                );
                if self.buffered.len() >= 5 + len {
                    self.buffered.advance(5);
                    return Ok(Some(self.buffered.split_to(len).freeze()));
                }
            }
            if self.done {
                ensure!(self.buffered.is_empty(), "truncated gRPC response message");
                return Ok(None);
            }
            match self
                .body
                .frame()
                .await
                .transpose()
                .context("read gRPC response")?
            {
                Some(frame) => match frame.into_data() {
                    Ok(data) => self.buffered.extend_from_slice(&data),
                    Err(frame) => {
                        if let Ok(trailers) = frame.into_trailers() {
                            ensure!(status(&trailers)?, "missing gRPC status trailer");
                            self.done = true;
                        }
                    }
                },
                None => bail!("gRPC response ended without a status trailer"),
            }
        }
    }
}
