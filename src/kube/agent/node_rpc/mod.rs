//! Two separate, opt-in worker-local gRPC services. A PodResources client
//! must never gain the ability to stop a workload through the same socket.
mod images;
mod inspection;
mod resources;
mod socket;

use super::{
    Agent,
    runtime::{NodeRuntime, PodRuntime},
};
use anyhow::{Context, Result, ensure};
use http_body_util::{BodyExt, Limited, StreamBody};
use hyper::{
    Request, Response,
    body::{Bytes, Frame, Incoming},
    server::conn::http2,
    service::service_fn,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use prost::Message;
use std::{
    convert::Infallible,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{net::UnixListener, task::JoinSet};

#[allow(dead_code, clippy::doc_overindented_list_items)]
pub(super) mod api {
    include!(concat!(env!("OUT_DIR"), "/v1.rs"));
}

#[derive(Clone)]
enum Service {
    Resources,
    Inspection(Arc<super::crun::image::ImageStore>),
}

pub(super) struct Servers {
    tasks: JoinSet<()>,
    sockets: Vec<socket::Bound>,
}

pub(super) async fn start(agent: &Arc<Agent<NodeRuntime>>) -> Result<Servers> {
    let mut servers = Servers {
        tasks: JoinSet::new(),
        sockets: Vec::new(),
    };
    for key in ["LITEK8S_POD_RESOURCES_SOCKET", "LITEK8S_INSPECTION_SOCKET"] {
        let Some(path) = std::env::var_os(key) else {
            continue;
        };
        ensure!(
            cfg!(target_os = "linux") && unsafe { libc::geteuid() } == 0,
            "{key} requires a root Linux worker"
        );
        let service = if key == "LITEK8S_INSPECTION_SOCKET" {
            Service::Inspection(
                agent
                    .rt
                    .image_store()
                    .context("LITEK8S_INSPECTION_SOCKET requires native crun")?,
            )
        } else {
            Service::Resources
        };
        let (bound, listener) = socket::bind(path.into())
            .await
            .with_context(|| format!("bind {key}"))?;
        let name = bound.name().to_owned();
        servers.sockets.push(bound);
        servers
            .tasks
            .spawn(serve(Arc::downgrade(agent), listener, service, name));
    }
    Ok(servers)
}

async fn serve<R: PodRuntime>(
    agent: Weak<Agent<R>>,
    listener: UnixListener,
    service: Service,
    name: String,
) {
    let mut tasks = JoinSet::new();
    let owner = unsafe { libc::geteuid() };
    loop {
        tokio::select! {
            result=listener.accept(), if tasks.len()<16 => {
                let Ok((stream,_))=result else {tokio::time::sleep(Duration::from_secs(1)).await; continue};
                if !stream.peer_cred().is_ok_and(|p|p.uid()==owner) {continue}
                let agent = agent.clone();
                let name = name.clone();
                let service = service.clone();
                tasks.spawn(async move {
                    let methods: &[&str] = match &service {
                        Service::Resources => resources::METHODS,
                        Service::Inspection(_) => &[],
                    };
                    let (io, bridge) = tokio::io::duplex(16 * 1024);
                    let server = service_fn(move |req| handle(agent.clone(), service.clone(), req));
                    let mut builder = http2::Builder::new(TokioExecutor::new());
                    let connection = builder.max_concurrent_streams(8).serve_connection(TokioIo::new(io), server);
                    let _ = tokio::try_join!(
                        async { connection.await.context("node RPC") },
                        super::device_plugin::registration_io::bridge(stream, bridge, &name, methods),
                    );
                });
            }
            _=tasks.join_next(), if !tasks.is_empty()=>{}
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Error {
    Invalid = 3,
    Timeout = 4,
    Missing = 5,
    Unsupported = 12,
    Unavailable = 14,
    TooLarge = 8,
}
type Reply = std::result::Result<Vec<u8>, Error>;

fn decode<M: Message + Default>(data: &[u8]) -> std::result::Result<M, Error> {
    M::decode(data).map_err(|_| Error::Invalid)
}

async fn request<R: PodRuntime>(
    agent: Weak<Agent<R>>,
    service: Service,
    req: Request<Incoming>,
) -> Reply {
    if req.method() != hyper::Method::POST
        || !req
            .headers()
            .get("content-type")
            .is_some_and(|h| h.as_bytes().starts_with(b"application/grpc"))
    {
        return Err(Error::Invalid);
    }
    let (parts, body) = req.into_parts();
    let data = tokio::time::timeout(
        Duration::from_secs(5),
        Limited::new(body, 64 * 1024).collect(),
    )
    .await
    .map_err(|_| Error::Timeout)?
    .map_err(|_| Error::Invalid)?
    .to_bytes();
    if data.len() < 5
        || data[0] != 0
        || u32::from_be_bytes(data[1..5].try_into().unwrap()) as usize != data.len() - 5
    {
        return Err(Error::Invalid);
    }
    let agent = agent.upgrade().ok_or(Error::Unavailable)?;
    let path = parts.uri.path();
    match service {
        Service::Resources => resources::call(&agent, path, &data[5..]),
        Service::Inspection(store) if path.starts_with("/runtime.v1.ImageService/") => {
            images::call(store, path, &data[5..]).await
        }
        Service::Inspection(_) => inspection::call(&agent, path, &data[5..]).await,
    }
}

async fn handle<R: PodRuntime>(
    agent: Weak<Agent<R>>,
    service: Service,
    req: Request<Incoming>,
) -> Result<Response<impl hyper::body::Body<Data = Bytes, Error = Infallible>>, Infallible> {
    let result = tokio::time::timeout(Duration::from_secs(80), request(agent, service, req))
        .await
        .unwrap_or(Err(Error::Timeout));
    let mut frames = Vec::new();
    let status = match result {
        Ok(data) if data.len() <= 4 * 1024 * 1024 => {
            let mut buf = Vec::with_capacity(data.len() + 5);
            buf.push(0);
            buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
            buf.extend(data);
            frames.push(Ok(Frame::data(Bytes::from(buf))));
            0
        }
        Ok(_) => Error::TooLarge as u8,
        Err(e) => e as u8,
    };
    let mut trailers = hyper::HeaderMap::new();
    trailers.insert("grpc-status", u16::from(status).into());
    frames.push(Ok(Frame::trailers(trailers)));
    Ok(Response::builder()
        .header("content-type", "application/grpc")
        .body(StreamBody::new(futures_util::stream::iter(frames)))
        .unwrap())
}

#[cfg(test)]
mod tests;
