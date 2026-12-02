use super::registration_io;
use super::{Manager, RPC_TIMEOUT, SOCKET_DIR, api, cdi};
use anyhow::{Context, Result, ensure};
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::server::conn::http2;
use hyper::service::service_fn;
use hyper::{Method, Request, Response};
use hyper_util::rt::{TokioExecutor, TokioIo};
use prost::Message;
use std::convert::Infallible;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::{JoinHandle, JoinSet};

pub(super) const SOCKET: &str = "kubelet.sock";
const REGISTER: &str = "/v1beta1.Registration/Register";
const MAX_REQUEST: usize = 8 * 1024;

pub(in crate::kube::agent) struct Registration {
    pub manager: Arc<Manager>,
    task: JoinHandle<()>,
    socket: PathBuf,
    identity: (u64, u64),
    _lock: File,
}

impl Registration {
    pub async fn start(dir: PathBuf, root: &Path, bundled: Arc<cdi::Devices>) -> Result<Self> {
        let manager = Arc::new(Manager::new(root, bundled)?);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o750)
            .create(&dir)
            .with_context(|| format!("create device plugin directory {}", dir.display()))?;
        let metadata = std::fs::symlink_metadata(&dir)?;
        ensure!(
            metadata.is_dir()
                && metadata.uid() == unsafe { libc::geteuid() }
                && metadata.mode() & 0o022 == 0,
            "device plugin directory must be owned by the agent user and writable only by its owner"
        );
        let lock = File::open(&dir)?;
        // A kubelet does not take this lock, so also check any existing socket.
        ensure!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0,
            "device plugin directory is already in use"
        );
        let socket = dir.join(SOCKET);
        match std::fs::symlink_metadata(&socket) {
            Ok(metadata) => {
                ensure!(
                    metadata.file_type().is_socket(),
                    "device plugin registration path is not a socket"
                );
                let result =
                    tokio::time::timeout(RPC_TIMEOUT, UnixStream::connect(&socket)).await?;
                ensure!(
                    result.is_err_and(|err| err.kind() == std::io::ErrorKind::ConnectionRefused),
                    "device plugin registration socket is already in use"
                );
                std::fs::remove_file(&socket)?;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err).context("inspect device plugin registration socket"),
        }
        let mut endpoints = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.file_type().is_socket() => {
                    endpoints.push((path, (metadata.dev(), metadata.ino())));
                }
                Ok(_) => (),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
                Err(err) => return Err(err).context("inspect device plugin endpoint"),
            }
        }
        let listener = UnixListener::bind(&socket)
            .with_context(|| format!("listen on {}", socket.display()))?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        let metadata = std::fs::symlink_metadata(&socket)?;
        let identity = (metadata.dev(), metadata.ino());
        // Some plugins re-register when their own endpoint is removed. Make
        // the registrar reachable first, and preserve replacements created
        // by plugins that already saw the new registrar socket.
        for (path, old_identity) in endpoints {
            if std::fs::symlink_metadata(&path)
                .is_ok_and(|m| m.file_type().is_socket() && (m.dev(), m.ino()) == old_identity)
            {
                match std::fs::remove_file(&path) {
                    Ok(()) => (),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
                    Err(err) => {
                        return Err(err)
                            .with_context(|| format!("remove stale endpoint {}", path.display()));
                    }
                }
            }
        }
        let task = tokio::spawn(serve(listener, Arc::downgrade(&manager), dir));
        Ok(Self {
            manager,
            task,
            socket,
            identity,
            _lock: lock,
        })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.task.abort();
        if std::fs::symlink_metadata(&self.socket)
            .is_ok_and(|m| (m.dev(), m.ino()) == self.identity)
        {
            let _ = std::fs::remove_file(&self.socket);
        }
    }
}

async fn serve(listener: UnixListener, manager: Weak<Manager>, dir: PathBuf) {
    let authorities = Arc::new([
        dir.join(SOCKET).to_string_lossy().replace('/', "%2F"),
        Path::new(SOCKET_DIR)
            .join(SOCKET)
            .to_string_lossy()
            .replace('/', "%2F"),
    ]);
    let dir = Arc::new(dir);
    let mut connections = JoinSet::new();
    let owner = unsafe { libc::geteuid() };
    loop {
        tokio::select! {
            result = listener.accept(), if connections.len() < 16 => match result {
                Ok((stream, _)) => {
                    if !stream.peer_cred().is_ok_and(|credentials| credentials.uid() == owner) {
                        continue;
                    }
                    let manager = manager.clone();
                    let dir = dir.clone();
                    let authorities = authorities.clone();
                    connections.spawn(async move {
                        let (server, bridge) = tokio::io::duplex(16 * 1024);
                        let service = service_fn(move |request| register(request, manager.clone(), dir.clone()));
                        let connection = http2::Builder::new(TokioExecutor::new()).max_concurrent_streams(16)
                            .serve_connection(TokioIo::new(server), service);
                        let result = tokio::try_join!(
                            async { connection.await.context("serve device plugin registration") },
                            registration_io::bridge(stream, bridge, &authorities[..], REGISTER),
                        );
                        if let Err(error) = result {
                            tracing::debug!(%error, "device plugin registration connection closed");
                        }
                    });
                }
                Err(error) => {
                    eprintln!("node-agent: accept device plugin registration: {error}");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            },
            _ = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

async fn register(
    request: Request<Incoming>,
    manager: Weak<Manager>,
    dir: Arc<PathBuf>,
) -> Result<Response<impl hyper::body::Body<Data = Bytes, Error = Infallible>>, Infallible> {
    let (status, message) = if request.method() != Method::POST || request.uri().path() != REGISTER
    {
        ("12", "unknown device plugin registration method")
    } else {
        let result = tokio::time::timeout(RPC_TIMEOUT, async {
            ensure!(
                request
                    .headers()
                    .get("content-type")
                    .is_some_and(|value| value.as_bytes().starts_with(b"application/grpc")),
                "registration requires a gRPC request"
            );
            let request = decode(request.into_body()).await?;
            let manager = manager
                .upgrade()
                .context("device plugin registrar is stopping")?;
            manager.register(&dir, request).await
        })
        .await;
        match result {
            Ok(Ok(())) => ("0", ""),
            Ok(Err(error)) => {
                eprintln!("node-agent: device plugin registration rejected: {error:#}");
                ("3", "device plugin registration rejected")
            }
            Err(_) => ("4", "device plugin registration timed out"),
        }
    };

    let mut frames = Vec::with_capacity(2);
    if status == "0" {
        frames.push(Ok(Frame::data(Bytes::from_static(&[0; 5]))));
    }
    let mut trailers = hyper::HeaderMap::new();
    trailers.insert(
        "grpc-status",
        hyper::header::HeaderValue::from_static(status),
    );
    if !message.is_empty() {
        trailers.insert(
            "grpc-message",
            hyper::header::HeaderValue::from_static(message),
        );
    }
    frames.push(Ok(Frame::trailers(trailers)));
    Ok(Response::builder()
        .header("content-type", "application/grpc")
        .body(StreamBody::new(futures_util::stream::iter(frames)))
        .unwrap())
}

async fn decode(body: Incoming) -> Result<api::RegisterRequest> {
    let bytes = http_body_util::Limited::new(body, MAX_REQUEST)
        .collect()
        .await
        .map_err(|err| anyhow::anyhow!("read device plugin registration request: {err}"))?
        .to_bytes();
    ensure!(
        bytes.len() >= 5 && bytes[0] == 0,
        "invalid gRPC request header"
    );
    let length = u32::from_be_bytes(bytes[1..5].try_into()?) as usize;
    ensure!(length == bytes.len() - 5, "invalid gRPC request length");
    api::RegisterRequest::decode(bytes.slice(5..)).context("decode device plugin registration")
}
