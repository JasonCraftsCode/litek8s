//! Native, wall-clock operation counts for Spec 18. The default window is a
//! smoke test. Run the same workloads with SPEC18_QUIET_SECONDS=62 on both builds.
use std::{
    collections::BTreeMap,
    convert::Infallible,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::Result;
use futures_util::{StreamExt, stream};
use http_body_util::{BodyExt, StreamBody};
use hyper::{
    HeaderMap, Request, Response,
    body::{Bytes, Frame, Incoming},
    server::conn::http2,
    service::service_fn,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::net::UnixListener;

pub(crate) fn window() -> Duration {
    match std::env::var("SPEC18_QUIET_SECONDS") {
        Ok(seconds) => {
            let seconds = seconds.parse::<u64>().unwrap();
            assert!(seconds >= 31, "measure at least one full CSI report period");
            Duration::from_secs(seconds)
        }
        Err(_) => Duration::from_millis(150),
    }
}

#[derive(Default, Clone)]
pub(crate) struct Calls(Arc<Mutex<BTreeMap<String, usize>>>);

impl Calls {
    pub fn take(&self) -> BTreeMap<String, usize> {
        std::mem::take(&mut self.0.lock().unwrap())
    }

    /// Real Unix HTTP/2 connections. A None response holds the event stream
    /// open without sending any hints, including when a process exits.
    pub fn serve(
        &self,
        path: &Path,
        reply: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync + 'static,
    ) -> Result<()> {
        let listener = UnixListener::bind(path)?;
        let calls = self.0.clone();
        let reply = Arc::new(reply);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let reply = reply.clone();
                let calls = calls.clone();
                tokio::spawn(async move {
                    let serve = service_fn(move |request: Request<Incoming>| {
                        let calls = calls.clone();
                        let reply = reply.clone();
                        async move {
                            let (parts, body) = request.into_parts();
                            let method = parts.uri.path().rsplit('/').next().unwrap();
                            let _ = body.collect().await?;
                            *calls.lock().unwrap().entry(method.to_owned()).or_default() += 1;
                            let body = if let Some(bytes) = reply(method) {
                                let mut record = vec![0];
                                record.extend((bytes.len() as u32).to_be_bytes());
                                record.extend(bytes);
                                let mut trailers = HeaderMap::new();
                                trailers.insert("grpc-status", "0".parse().unwrap());
                                stream::iter([
                                    Ok::<_, Infallible>(Frame::data(Bytes::from(record))),
                                    Ok(Frame::trailers(trailers)),
                                ])
                                .boxed()
                            } else {
                                stream::pending().boxed()
                            };
                            Ok::<_, hyper::Error>(
                                Response::builder()
                                    .header("content-type", "application/grpc")
                                    .body(StreamBody::new(body))
                                    .unwrap(),
                            )
                        }
                    });
                    let _ = http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(socket), serve)
                        .await;
                });
            }
        });
        Ok(())
    }
}
