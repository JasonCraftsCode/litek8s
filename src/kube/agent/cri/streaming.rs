//! Connect only to the administrator-selected loopback CRI listener.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use futures_util::StreamExt;
use hyper::{Method, StatusCode, Uri, body::Bytes};
use rand_core::RngCore;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Semaphore, mpsc, watch};

use crate::kube::agent::crun::image::random_hex;
use crate::kube::agent::runtime::ExecSession;
use crate::ui::{client::Endpoint, exec_ws as websocket};

const V4: &str = "v4.channel.k8s.io";
const V5: &str = "v5.channel.k8s.io";

type Size = (u16, u16);

struct Session {
    code: watch::Receiver<Option<i64>>,
    resize: watch::Sender<Option<Size>>,
}

pub(super) struct Streams {
    address: SocketAddr,
    slots: Arc<Semaphore>,
    sessions: Arc<Mutex<HashMap<String, Session>>>,
}

#[derive(Clone, Copy)]
enum Kind {
    Exec { stdin: bool },
    Forward { port: u16 },
}

impl Streams {
    pub fn new(address: SocketAddr) -> Self {
        Self {
            address,
            slots: Arc::new(Semaphore::new(128)),
            sessions: Default::default(),
        }
    }

    pub async fn exec(&self, url: &str, stdin: bool) -> Result<ExecSession> {
        self.connect(url, Kind::Exec { stdin }).await
    }

    pub async fn forward(&self, url: &str, port: u16) -> Result<ExecSession> {
        self.connect(url, Kind::Forward { port }).await
    }

    pub fn exit_code(&self, id: &str) -> Option<i64> {
        self.sessions
            .lock()
            .unwrap()
            .remove(id)
            .and_then(|session| *session.code.borrow())
    }

    pub fn resize(&self, id: &str, width: u16, height: u16) {
        if let Some(session) = self.sessions.lock().unwrap().get(id) {
            session.resize.send_replace(Some((width, height)));
        }
    }

    async fn connect(&self, url: &str, kind: Kind) -> Result<ExecSession> {
        let endpoint = Endpoint::parse_http(&format!("http://{}", self.address), None)?;
        let path = stream_path(url, self.address, kind)?;
        let slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .context("too many concurrent CRI streams")?;
        let mut nonce = [0; 16];
        rand_core::OsRng.fill_bytes(&mut nonce);
        let key = base64::engine::general_purpose::STANDARD.encode(nonce);
        let protocols = if matches!(kind, Kind::Exec { .. }) {
            "v5.channel.k8s.io, v4.channel.k8s.io"
        } else {
            V4
        };
        let headers = [
            ("Sec-WebSocket-Key", key.as_str()),
            ("Sec-WebSocket-Version", "13"),
            ("Sec-WebSocket-Protocol", protocols),
        ];
        let (response, socket) = tokio::time::timeout(
            Duration::from_secs(5),
            endpoint.upgrade(Method::GET, &path, "websocket", &headers, None),
        )
        .await
        .context("CRI streaming handshake timed out")??;
        let accept = crate::kube::ws::accept_key(&key);
        ensure!(
            response.status() == StatusCode::SWITCHING_PROTOCOLS
                && response
                    .headers()
                    .get("sec-websocket-accept")
                    .is_some_and(|value| value == accept.as_str()),
            "invalid CRI WebSocket handshake"
        );
        let protocol = response
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|value| value.to_str().ok());
        let v5 = match protocol {
            Some(V5) if matches!(kind, Kind::Exec { .. }) => true,
            Some(V4) => false,
            _ => bail!("unsupported CRI WebSocket subprotocol"),
        };
        let id = random_hex(12);
        let (input, mut inbound) = tokio::io::duplex(32 * 1024);
        let (output, rx) = mpsc::channel(16);
        let (code, outcome) = watch::channel(None);
        let (resize, mut dimensions) = watch::channel::<Option<Size>>(None);
        self.sessions.lock().unwrap().insert(
            id.clone(),
            Session {
                code: outcome,
                resize,
            },
        );
        let sessions = Arc::downgrade(&self.sessions);
        let task_id = id.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let (mut reader, mut writer) = tokio::io::split(socket);
            let transfer = async {
                let mut stdin_open = !matches!(kind, Kind::Exec { stdin: false });
                let mut pending_port_headers = [true, true];
                let mut bytes = vec![0; 32 * 1024];
                loop {
                    // Reads a complete frame across wakeups from stdin and
                    // window resizes. Dropping a partial frame loses the
                    // framing on the wire.
                    let next_message = websocket::read_message(&mut reader);
                    tokio::pin!(next_message);
                    let (opcode, data) = loop {
                        tokio::select! {
                            _ = output.closed() => return Ok(()),
                            result = &mut next_message => break result?,
                            read = inbound.read(&mut bytes), if stdin_open => {
                                let count = read?;
                                if count == 0 {
                                    stdin_open = false;
                                    if v5 {
                                        writer.write_all(&websocket::frame(2, &[255, 0])).await?;
                                    }
                                } else {
                                    let mut payload = Vec::with_capacity(count + 1);
                                    payload.push(0);
                                    payload.extend_from_slice(&bytes[..count]);
                                    writer.write_all(&websocket::frame(2, &payload)).await?;
                                }
                            }
                            changed = dimensions.changed(), if matches!(kind, Kind::Exec { .. }) => {
                                if changed.is_ok() {
                                    let size = *dimensions.borrow_and_update();
                                    if let Some((width, height)) = size {
                                        let payload = format!("\u{4}{{\"Width\":{width},\"Height\":{height}}}");
                                        writer.write_all(&websocket::frame(2, payload.as_bytes())).await?;
                                    }
                                }
                            }
                        }
                    };
                    match opcode {
                        8 => return Ok(()),
                        9 => writer.write_all(&websocket::frame(10, &data)).await?,
                        2 => {
                            let Some((&channel, mut payload)) = data.split_first() else { continue };
                            let channel = match kind {
                                Kind::Exec { .. } => match channel {
                                    1 | 2 => channel,
                                    3 if !payload.is_empty() => {
                                        code.send_replace(Some(websocket::exit_code(payload)?));
                                        continue;
                                    }
                                    _ => continue,
                                },
                                Kind::Forward { port } => {
                                    ensure!(channel <= 1, "unexpected CRI port-forward channel");
                                    if std::mem::replace(&mut pending_port_headers[usize::from(channel)], false) {
                                        ensure!(payload.starts_with(&port.to_le_bytes()), "CRI port-forward returned a different port");
                                        payload = &payload[2..];
                                    }
                                    if channel == 1 && !payload.is_empty() {
                                        bail!("CRI port-forward failed: {}", String::from_utf8_lossy(payload));
                                    }
                                    1
                                }
                            };
                            if !payload.is_empty() && output.send(Ok((channel, Bytes::copy_from_slice(payload)))).await.is_err() {
                                return Ok(());
                            }
                        }
                        _ => {}
                    }
                }
            }.await;
            if let Err(error) = transfer {
                let closed = error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|err| err.kind() == std::io::ErrorKind::UnexpectedEof);
                if !closed || (matches!(kind, Kind::Exec { .. }) && code.borrow().is_none()) {
                    let _ = output.send(Err(error)).await;
                }
            }
            drop(output);
            drop(_slot);
            tokio::time::sleep(Duration::from_secs(30)).await;
            if let Some(sessions) = sessions.upgrade() {
                sessions.lock().unwrap().remove(&task_id);
            }
        });
        let output = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        })
        .boxed();
        Ok(ExecSession {
            id,
            input: Box::pin(input),
            output,
        })
    }
}

fn stream_path(url: &str, expected: SocketAddr, kind: Kind) -> Result<String> {
    let uri: Uri = url
        .parse()
        .map_err(|_| anyhow::anyhow!("runtime returned an invalid CRI streaming URL"))?;
    let address = uri
        .authority()
        .and_then(|value| value.as_str().parse::<SocketAddr>().ok());
    ensure!(
        uri.scheme_str() == Some("http")
            && address == Some(expected)
            && expected.ip().is_loopback(),
        "runtime returned a streaming URL outside its configured loopback listener"
    );
    let path = uri.path();
    let (operation, token) = path
        .strip_prefix('/')
        .and_then(|p| p.split_once('/'))
        .context("invalid CRI streaming path")?;
    let operation_ok = match kind {
        Kind::Exec { .. } => matches!(operation, "exec" | "attach"),
        Kind::Forward { .. } => operation == "portforward",
    };
    ensure!(
        operation_ok
            && !token.is_empty()
            && token.len() <= 256
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
        "invalid CRI streaming path"
    );
    ensure!(
        uri.query().is_none(),
        "unexpected query in CRI streaming URL"
    );
    Ok(path.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_uses_only_the_selected_listener_and_endpoint() {
        let local = "127.0.0.1:10010".parse().unwrap();
        let kind = Kind::Exec { stdin: false };
        assert_eq!(
            stream_path("http://127.0.0.1:10010/exec/token-1", local, kind).unwrap(),
            "/exec/token-1"
        );
        for path in [
            "http://127.0.0.1:10011/exec/token",
            "http://localhost:10010/exec/token",
            "http://127.0.0.2:10010/exec/token",
            "https://127.0.0.1:10010/exec/token",
            "http://127.0.0.1:10010/portforward/token",
            "http://127.0.0.1:10010/exec/%2f",
            "http://127.0.0.1:10010/exec/token?x=1",
        ] {
            assert!(stream_path(path, local, kind).is_err(), "{path}");
        }
    }
}
