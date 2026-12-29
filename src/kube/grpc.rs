//! Bounded gRPC framing over a reusable HTTP/2 connection. The caller owns
//! protobuf schemas and decides how to recover from failed mutations.

use std::convert::Infallible;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use http_body_util::{BodyExt, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Buf, Bytes, Frame, Incoming};
use hyper::client::conn::http2::{self, SendRequest};
use hyper::http::uri::{Authority, Scheme};
use hyper::{HeaderMap, Request, Response, Uri};
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpStream, UnixStream};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;

/// Kubelet blocks a device-plugin dial for ten seconds, until the transport
/// itself is usable. hyper's h2 handshake returns after the client preface is
/// written and does not wait for the peer SETTINGS frame.
const HTTP2_SETTINGS_TIMEOUT: Duration = Duration::from_secs(10);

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
    Connected,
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
    /// Use a caller-supplied transport (for example a Pod network namespace).
    /// Never redial through the node if that transport closes.
    pub(crate) async fn connected(
        io: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
        authority: Authority,
        scheme: Scheme,
    ) -> Result<Self> {
        Ok(Self {
            endpoint: Endpoint::Connected,
            scheme,
            authority,
            connection: Mutex::new(Some(handshake(io).await?)),
        })
    }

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
            Endpoint::Connected => bail!("gRPC transport closed"),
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

    /// Bound dialing the way kubelet's ten-second blocking dial does.
    /// The handshake waits for the peer's HTTP/2 SETTINGS, and that wait is
    /// also capped at ten seconds when a later RPC reconnects. An RPC that
    /// follows on the established transport, including stock
    /// `GetDevicePluginOptions`, keeps its own deadline.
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
    let (prelude_tx, prelude_rx) = tokio::sync::oneshot::channel();
    let io = SettingsWatch::new(io, prelude_tx);
    let (sender, conn) = http2::handshake(TokioExecutor::new(), TokioIo::new(io))
        .await
        .context("open gRPC HTTP/2 connection")?;
    let mut driver = AbortOnDrop(Some(tokio::spawn(async move {
        let _ = conn.await;
    })));
    match tokio::time::timeout(HTTP2_SETTINGS_TIMEOUT, prelude_rx).await {
        Ok(Ok(true)) => {
            driver.disarm();
            Ok(sender)
        }
        Ok(Ok(false) | Err(_)) => bail!("gRPC connection closed before HTTP/2 settings"),
        Err(_) => bail!(
            "timed out waiting for gRPC HTTP/2 settings after {}s",
            HTTP2_SETTINGS_TIMEOUT.as_secs()
        ),
    }
}

/// Dropping the driver aborts it. A SETTINGS-complete connection disarms the
/// guard so the task keeps reading the established transport.
struct AbortOnDrop(Option<JoinHandle<()>>);

impl AbortOnDrop {
    fn disarm(&mut self) {
        self.0.take();
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

/// Copies the socket and reports the first complete non-ACK SETTINGS frame.
struct SettingsWatch<T> {
    inner: T,
    scan: SettingsScan,
    signal: Option<tokio::sync::oneshot::Sender<bool>>,
}

impl<T> SettingsWatch<T> {
    fn new(inner: T, signal: tokio::sync::oneshot::Sender<bool>) -> Self {
        Self { inner, scan: SettingsScan::default(), signal: Some(signal) }
    }

    fn report(&mut self, ready: bool) {
        if let Some(signal) = self.signal.take() {
            let _ = signal.send(ready);
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for SettingsWatch<T> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut TaskContext<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        match Pin::new(&mut this.inner).poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                let filled = buf.filled();
                if filled.len() == before {
                    this.report(false);
                } else if this.scan.push(&filled[before..]) {
                    this.report(true);
                }
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(error)) => {
                this.report(false);
                Poll::Ready(Err(error))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for SettingsWatch<T> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut TaskContext<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

#[derive(Default)]
struct SettingsScan {
    header: [u8; 9],
    header_len: usize,
    need: usize,
    awaiting_settings_payload: bool,
    done: bool,
}

impl SettingsScan {
    /// True once a complete peer SETTINGS frame (not a SETTINGS ACK) has been
    /// observed. Later frames are ignored.
    fn push(&mut self, mut chunk: &[u8]) -> bool {
        if self.done {
            return false;
        }
        while !chunk.is_empty() {
            if self.need > 0 {
                let take = self.need.min(chunk.len());
                chunk = &chunk[take..];
                self.need -= take;
                if self.need == 0 && self.awaiting_settings_payload {
                    self.awaiting_settings_payload = false;
                    self.done = true;
                    return true;
                }
                continue;
            }
            let take = (9 - self.header_len).min(chunk.len());
            self.header[self.header_len..self.header_len + take].copy_from_slice(&chunk[..take]);
            self.header_len += take;
            chunk = &chunk[take..];
            if self.header_len < 9 {
                break;
            }
            let length = u32::from_be_bytes([0, self.header[0], self.header[1], self.header[2]]) as usize;
            let kind = self.header[3];
            let flags = self.header[4];
            let stream = u32::from_be_bytes([self.header[5], self.header[6], self.header[7], self.header[8]]) & 0x7fff_ffff;
            self.header_len = 0;
            self.need = length;
            let settings = kind == 0x4 && stream == 0 && flags & 0x1 == 0;
            if settings && length == 0 {
                self.done = true;
                return true;
            }
            self.awaiting_settings_payload = settings;
        }
        false
    }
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

#[cfg(test)]
mod settings_tests {
    use super::*;
    use std::convert::Infallible;

    use http_body_util::Full;
    use hyper::server::conn::http2;
    use hyper::service::service_fn;
    use tokio::net::UnixListener;

    #[test]
    fn settings_scan_waits_for_a_complete_non_ack_frame() {
        let frame = |length: u32, flags: u8| {
            let mut bytes = vec![
                (length >> 16) as u8,
                (length >> 8) as u8,
                length as u8,
                0x4,
                flags,
                0,
                0,
                0,
                0,
            ];
            bytes.extend(std::iter::repeat_n(0, length as usize));
            bytes
        };
        let mut scan = SettingsScan::default();
        assert!(!scan.push(&frame(0, 0x1)), "a SETTINGS ACK is not the preface");
        let payload = frame(6, 0);
        assert!(!scan.push(&payload[..4]));
        assert!(scan.push(&payload[4..]));
        assert!(!scan.push(&frame(0, 0)), "readiness is reported once");
    }

    #[tokio::test]
    async fn silent_peer_does_not_become_an_established_transport() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silent.sock");
        let listener = UnixListener::bind(&path).unwrap();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let _held = stream;
                    std::future::pending::<()>().await;
                });
            }
        });
        tokio::task::yield_now().await;
        let started = std::time::Instant::now();
        let error = GrpcClient::unix(path)
            .establish(Duration::from_secs(30))
            .await
            .expect_err("a silent accepted socket is not HTTP/2");
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_secs(9), "{elapsed:?} {error:#}");
        assert!(elapsed < Duration::from_secs(14), "{elapsed:?} {error:#}");
        assert!(
            format!("{error:#}").contains("HTTP/2 settings"),
            "{error:#}"
        );
    }

    #[tokio::test]
    async fn settings_readiness_returns_before_the_dial_budget() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ready.sock");
        let listener = UnixListener::bind(&path).unwrap();
        tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let service = service_fn(|_request| async {
                Ok::<_, Infallible>(Response::new(Full::new(Bytes::new())))
            });
            let _ = http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(socket), service)
                .await;
        });
        tokio::task::yield_now().await;
        let started = std::time::Instant::now();
        GrpcClient::unix(path)
            .establish(HTTP2_SETTINGS_TIMEOUT)
            .await
            .expect("peer SETTINGS establish the transport");
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
