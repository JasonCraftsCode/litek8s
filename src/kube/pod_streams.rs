//! Pod subresources that stream: `log` (plain HTTP, optionally following)
//! and `exec`/`attach` (WebSocket, `v5.channel.k8s.io`). The bytes come from
//! the pod's node agent over its persistent connection (see `agent::hub`).

use std::sync::Arc;
use std::time::Duration;

use futures_util::stream;
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Bytes, Frame};
use hyper::header::{CONNECTION, CONTENT_TYPE, HeaderValue, UPGRADE};
use hyper::{Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};

use super::agent::hub::{StreamEvent, StreamHandle};
use super::agent::protocol::Message;
use super::controllers::util;
use super::server::{ApiError, ApiState, Body, Req};
use super::ws;

/// The pod, its node and the container a request targets.
fn target(state: &ApiState, ns: &str, name: &str, container: Option<&str>) -> Result<(Value, String, String), ApiError> {
    let pod = state
        .get_object("", "pods", ns, name)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NotFound", format!("pods \"{name}\" not found")))?;
    let node = util::s(&pod, "/spec/nodeName").to_string();
    if node.is_empty() {
        return Err(ApiError::bad_request(format!("pod {name} does not have a host assigned")));
    }
    let names: Vec<String> = ["/spec/containers", "/spec/initContainers", "/spec/ephemeralContainers"]
        .iter()
        .filter_map(|p| pod.pointer(p).and_then(Value::as_array))
        .flatten()
        .map(|c| util::s(c, "/name").to_string())
        .collect();
    let main: Vec<&String> = pod
        .pointer("/spec/containers")
        .and_then(Value::as_array)
        .map(|cs| cs.iter().filter_map(|c| c.get("name").and_then(Value::as_str)).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|n| names.iter().find(|x| *x == n))
        .collect();
    let container = match container {
        Some(c) if names.iter().any(|n| n == c) => c.to_string(),
        Some(c) => return Err(ApiError::bad_request(format!("container {c} is not valid for pod {name}"))),
        None if main.len() == 1 => main[0].clone(),
        None => {
            let choices: Vec<&str> = main.iter().map(|s| s.as_str()).collect();
            return Err(ApiError::bad_request(format!(
                "a container name must be specified for pod {name}, choose one of: [{}]",
                choices.join(" ")
            )));
        }
    };
    if !state.hub.is_connected(&node) {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "ServiceUnavailable",
            format!("node \"{node}\" is not connected"),
        ));
    }
    Ok((pod, node, container))
}

fn open_error(e: anyhow::Error) -> ApiError {
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable", format!("{e:#}"))
}

pub(crate) async fn log(state: &Arc<ApiState>, ns: &str, name: &str, req: &Req) -> Result<Response<Body>, ApiError> {
    let (pod, node, container) = target(state, ns, name, req.q("container"))?;
    let uid = util::uid(&pod);
    let truthy = |k: &str| matches!(req.q(k), Some("true" | "1"));
    let num = |k: &str| req.q(k).and_then(|v| v.parse::<i64>().ok());
    let follow = super::server::first_query_bool(req.raw_query(), "follow");
    let (previous, timestamps) = (truthy("previous"), truthy("timestamps"));
    let (tail_lines, since_seconds, limit_bytes) = (num("tailLines"), num("sinceSeconds"), num("limitBytes"));
    let mut handle = state
        .hub
        .open_stream(&node, |stream| Message::Logs {
            stream,
            pod_uid: uid,
            container,
            follow,
            previous,
            timestamps,
            tail_lines,
            since_seconds,
            limit_bytes,
        })
        .await
        .map_err(open_error)?;
    // Wait for the first event so a missing container is a proper error.
    let first = match tokio::time::timeout(Duration::from_secs(30), handle.events.recv()).await {
        Ok(Some(e)) => Some(e),
        Ok(None) => None,
        Err(_) if follow => None,
        Err(_) => return Err(ApiError::new(StatusCode::GATEWAY_TIMEOUT, "Timeout", "timed out reading logs")),
    };
    if let Some(StreamEvent::Done { error: Some(error), .. }) = &first {
        return Err(ApiError::bad_request(error.clone()));
    }
    // Logs over a WebSocket (`binary.k8s.io`, or base64 text frames).
    if req.header(UPGRADE.as_str()).eq_ignore_ascii_case("websocket") {
        let offered = req.header("sec-websocket-protocol").to_string();
        let base64 = offered.split(',').any(|p| p.trim() == "base64.binary.k8s.io") && !offered.split(',').any(|p| p.trim() == "binary.k8s.io");
        let protocol = if base64 { "base64.binary.k8s.io" } else { "binary.k8s.io" };
        let key = req.header("sec-websocket-key").to_string();
        let on_upgrade = req.take_upgrade().ok_or_else(|| ApiError::bad_request("connection cannot be upgraded"))?;
        tokio::spawn(async move {
            let Ok((upgraded, _audit)) = on_upgrade.wait().await else { return };
            let (mut reader, mut writer) = ws::split(TokioIo::new(upgraded));
            let mut client_closed = tokio::spawn(async move {
                let _ = reader.read_until_close().await;
            });
            let mut pending = first;
            loop {
                let event = match pending.take() {
                    Some(e) => Some(e),
                    None => tokio::select! {
                        event = handle.events.recv() => event,
                        _ = &mut client_closed => break,
                    },
                };
                let Some(StreamEvent::Data { bytes, .. }) = event else { break };
                let sent = if base64 {
                    use base64::Engine;
                    writer.text(base64::engine::general_purpose::STANDARD.encode(&bytes).as_bytes()).await
                } else {
                    writer.binary(&bytes).await
                };
                if sent.is_err() {
                    break;
                }
            }
            client_closed.abort();
            let _ = writer.close().await;
        });
        let mut resp = Response::new(super::server::full(Bytes::new()));
        *resp.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
        let h = resp.headers_mut();
        h.insert(UPGRADE, HeaderValue::from_static("websocket"));
        h.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
        h.insert("sec-websocket-accept", HeaderValue::from_str(&ws::accept_key(&key)).unwrap());
        if !offered.is_empty() {
            h.insert("sec-websocket-protocol", HeaderValue::from_static(protocol));
        }
        return Ok(resp);
    }
    let body = stream::unfold((handle, first), |(mut handle, pending): (StreamHandle, Option<StreamEvent>)| async move {
        let event = match pending {
            Some(e) => Some(e),
            None => handle.events.recv().await,
        };
        match event {
            Some(StreamEvent::Data { bytes, .. }) => Some((Ok::<_, std::io::Error>(Frame::data(bytes)), (handle, None))),
            _ => None,
        }
    });
    let mut resp = Response::new(StreamBody::new(body).boxed_unsync());
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    Ok(resp)
}

/// `exec` and `attach` over WebSocket (kubectl 1.30+) or SPDY/3.1
/// (client-go's `NewSPDYExecutor`, older kubectl).
pub(crate) async fn exec(state: &Arc<ApiState>, ns: &str, name: &str, req: &Req, attach: bool, options: Option<&Value>) -> Result<Response<Body>, ApiError> {
    let container = match options {
        Some(obj) => obj.get("container").and_then(Value::as_str).filter(|c| !c.is_empty()),
        None => req.q("container"),
    };
    let truthy = |key: &str| match options {
        Some(obj) => obj[key] == true,
        None => matches!(req.q(key), Some("true" | "1")),
    };
    let command = match options {
        Some(obj) => obj.get("command").and_then(Value::as_array).into_iter().flatten()
            .filter_map(Value::as_str).map(str::to_owned).collect(),
        None => req.query_all("command"),
    };
    let want = super::spdy::ExecStreams { stdin: truthy("stdin"), stdout: truthy("stdout"), stderr: truthy("stderr"), tty: truthy("tty") };
    let target = target(state, ns, name, container)?;
    let upgrade = req.header(UPGRADE.as_str()).to_ascii_lowercase();
    if upgrade.starts_with("spdy/3.1") {
        return exec_spdy(state, target, req, attach, command, want).await;
    }
    let (pod, node, container) = target;
    if upgrade != "websocket" {
        return Err(ApiError::bad_request("streaming requires a WebSocket or SPDY/3.1 upgrade"));
    }
    let offered: Vec<String> = req
        .header("sec-websocket-protocol")
        .split(',')
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    let protocol = ["v5.channel.k8s.io", "v4.channel.k8s.io", "channel.k8s.io"]
        .into_iter()
        .find(|p| offered.iter().any(|o| o == p))
        .ok_or_else(|| ApiError::bad_request("no supported streaming protocol offered (want v5.channel.k8s.io or v4.channel.k8s.io)"))?;
    let key = req.header("sec-websocket-key");
    if key.is_empty() {
        return Err(ApiError::bad_request("missing Sec-WebSocket-Key"));
    }
    if !attach && command.is_empty() {
        return Err(ApiError::bad_request("you must specify at least 1 command"));
    }
    let (stdin, tty) = (want.stdin, want.tty);
    let cancel_on_disconnect = attach && microvm_container(&pod, &container);
    let on_upgrade = req.take_upgrade().ok_or_else(|| ApiError::bad_request("connection cannot be upgraded"))?;
    let uid = util::uid(&pod);
    let command = if attach { Vec::new() } else { command };
    let handle = state
        .hub
        .open_stream(&node, |stream| Message::Exec { stream, pod_uid: uid, container, command, stdin, tty })
        .await
        .map_err(open_error)?;
    let v5 = protocol == "v5.channel.k8s.io";
    let v1 = protocol == "channel.k8s.io";
    tokio::spawn(async move {
        let Ok((upgraded, _audit)) = on_upgrade.wait().await else { return };
        bridge(TokioIo::new(upgraded), handle, v5, v1, cancel_on_disconnect).await;
    });
    let mut resp = Response::new(super::server::full(Bytes::new()));
    *resp.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let h = resp.headers_mut();
    h.insert(UPGRADE, HeaderValue::from_static("websocket"));
    h.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
    h.insert("sec-websocket-accept", HeaderValue::from_str(&ws::accept_key(key)).unwrap());
    h.insert("sec-websocket-protocol", HeaderValue::from_static(protocol));
    Ok(resp)
}

/// exec/attach over a `SPDY/3.1` upgrade (`spdy::serve_exec`).
async fn exec_spdy(state: &Arc<ApiState>, (pod, node, container): (Value, String, String), req: &Req, attach: bool, command: Vec<String>, want: super::spdy::ExecStreams) -> Result<Response<Body>, ApiError> {
    let offered = req.header_all("x-stream-protocol-version");
    let protocol = ["v4.channel.k8s.io", "v3.channel.k8s.io", "v2.channel.k8s.io", "channel.k8s.io"]
        .into_iter()
        .find(|p| offered.iter().any(|o| o == p) || (*p == "v4.channel.k8s.io" && offered.iter().any(|o| o == "v5.channel.k8s.io")))
        .ok_or_else(|| ApiError::bad_request("no supported streaming protocol offered (want v4.channel.k8s.io)"))?;
    if !attach && command.is_empty() {
        return Err(ApiError::bad_request("you must specify at least 1 command"));
    }
    if !want.stdin && !want.stdout && !want.stderr {
        return Err(ApiError::bad_request("you must specify at least one of stdin, stdout, stderr"));
    }
    let on_upgrade = req.take_upgrade().ok_or_else(|| ApiError::bad_request("connection cannot be upgraded"))?;
    let uid = util::uid(&pod);
    let cancel_on_disconnect = attach && microvm_container(&pod, &container);
    let command = if attach { Vec::new() } else { command };
    let (stdin, tty) = (want.stdin, want.tty);
    let handle = state
        .hub
        .open_stream(&node, |stream| Message::Exec { stream, pod_uid: uid, container, command, stdin, tty })
        .await
        .map_err(open_error)?;
    let json_status = protocol == "v4.channel.k8s.io";
    tokio::spawn(async move {
        let Ok((upgraded, _audit)) = on_upgrade.wait().await else { return };
        let _ = super::spdy::serve_exec(TokioIo::new(upgraded), handle, want, json_status, cancel_on_disconnect).await;
    });
    let mut resp = Response::new(super::server::full(Bytes::new()));
    *resp.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let h = resp.headers_mut();
    h.insert(UPGRADE, HeaderValue::from_static("SPDY/3.1"));
    h.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
    h.insert("x-stream-protocol-version", HeaderValue::from_static(protocol));
    Ok(resp)
}

fn microvm_container(pod: &Value, name: &str) -> bool {
    ["containerStatuses", "initContainerStatuses", "ephemeralContainerStatuses"].into_iter()
        .flat_map(|field| pod["status"][field].as_array().into_iter().flatten())
        .any(|status| status["name"] == name && status["containerID"].as_str().is_some_and(|id| id.starts_with("microvm://")))
}

/// Shuttle bytes between the WebSocket (channel-prefixed messages) and the
/// node's exec stream.
async fn bridge<S>(socket: S, mut handle: StreamHandle, v5: bool, v1: bool, cancel_on_disconnect: bool)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + 'static,
{
    let (mut reader, mut writer) = ws::split(socket);
    let input = handle.input();
    let mut reader_task = tokio::spawn(async move {
        loop {
            match reader.next().await {
                Ok(ws::Incoming::Binary(msg)) | Ok(ws::Incoming::Text(msg)) => {
                    let Some((&channel, data)) = msg.split_first() else { continue };
                    match channel {
                        0 => {
                            if !input.send(0, Bytes::copy_from_slice(data)).await {
                                break;
                            }
                        }
                        4 => {
                            if let Ok(size) = serde_json::from_slice::<Value>(data) {
                                let w = size.get("Width").and_then(Value::as_u64).unwrap_or(80) as u16;
                                let h = size.get("Height").and_then(Value::as_u64).unwrap_or(24) as u16;
                                input.resize(w, h).await;
                            }
                        }
                        255 if v5 => {
                            if data.first() == Some(&0) {
                                input.close().await;
                            }
                        }
                        _ => {}
                    }
                }
                Ok(ws::Incoming::Close) | Err(_) => break,
            }
        }
        if !cancel_on_disconnect {
            input.close().await;
        }
    });
    loop {
        let event = tokio::select! {
            event = handle.events.recv() => event,
            _ = &mut reader_task, if cancel_on_disconnect => None,
        };
        let Some(event) = event else { break };
        match event {
            StreamEvent::Data { channel, bytes } => {
                let mut msg = Vec::with_capacity(bytes.len() + 1);
                msg.push(if channel == 2 { 2 } else { 1 });
                msg.extend_from_slice(&bytes);
                if writer.binary(&msg).await.is_err() {
                    break;
                }
            }
            StreamEvent::Done { exit_code, error } => {
                let status = match (exit_code, error) {
                    (_, Some(error)) => json!({"metadata": {}, "status": "Failure", "message": error, "reason": "InternalError", "code": 500}),
                    (Some(0) | None, None) => json!({"metadata": {}, "status": "Success"}),
                    (Some(code), None) => json!({
                        "metadata": {},
                        "status": "Failure",
                        "message": format!("command terminated with non-zero exit code: exit status {code}"),
                        "reason": "NonZeroExitCode",
                        "details": {"causes": [{"reason": "ExitCode", "message": code.to_string()}]},
                    }),
                };
                // channel.k8s.io (v1) carries an error text, nothing on success.
                if v1 {
                    if status["status"] != "Success" {
                        let mut msg = vec![3u8];
                        msg.extend_from_slice(status["message"].as_str().unwrap_or_default().as_bytes());
                        let _ = writer.binary(&msg).await;
                    }
                    break;
                }
                let mut msg = vec![3u8];
                msg.extend_from_slice(status.to_string().as_bytes());
                let _ = writer.binary(&msg).await;
                break;
            }
        }
    }
    if cancel_on_disconnect {
        drop(handle);
    }
    let _ = writer.close().await;
    reader_task.abort();
}

#[tokio::test]
async fn microvm_attach_disconnect_cancels_a_quiet_websocket_stream() {
    let (server, client) = tokio::io::duplex(64);
    let handle = StreamHandle::echo_upper_for_tests();
    drop(client);
    tokio::time::timeout(std::time::Duration::from_secs(1), bridge(server, handle, true, false, true))
        .await.expect("quiet attach retained the relay after the WebSocket disconnected");
}

const TUNNEL: &str = "SPDY/3.1+portforward.k8s.io";
const PORT_CHANNELS: &str = "v4.channel.k8s.io";

fn port_protocol(offered: &str) -> Result<&'static str, ApiError> {
    [TUNNEL, PORT_CHANNELS].into_iter()
        .find(|protocol| offered.split(',').any(|p| p.trim() == *protocol))
        .ok_or_else(|| ApiError::bad_request("no supported WebSocket port forwarding protocol offered"))
}

fn channel_ports(values: Vec<String>) -> Result<Vec<u16>, ApiError> {
    let mut ports = Vec::new();
    for raw in &values {
        for field in raw.split(',') {
            // Each port occupies a data/error pair in the one-byte channel space.
            if ports.len() >= 128 {
                return Err(ApiError::bad_request("at most 128 ports may be forwarded over WebSocket"));
            }
            let port = field.parse::<u16>().ok()
                .filter(|p| *p > 0 && field.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| ApiError::bad_request("ports must be integers between 1 and 65535"))?;
            ports.push(port);
        }
    }
    if ports.is_empty() {
        return Err(ApiError::bad_request("ports is required for channel port forwarding"));
    }
    Ok(ports)
}

/// Kubernetes binary WebSocket port forwarding. Announce every pair before
/// any Pod can send a response. Dropping the forwarding futures on disconnect
/// cancels their agent streams, including a quiet or backpressured port.
async fn forward_channels<S>(socket: S, ports: Vec<u16>, open: super::spdy::Opener) -> anyhow::Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite,
{
    let (mut reader, mut writer) = ws::split(socket);
    for (i, port) in ports.iter().enumerate() {
        let [lo, hi] = port.to_le_bytes();
        let channel = (2 * i) as u8;
        writer.binary(&[channel, lo, hi]).await?;
        writer.binary(&[channel + 1, lo, hi]).await?;
    }

    let writer = tokio::sync::Mutex::new(writer);
    let mut inputs = Vec::new();
    let mut forwards = Vec::new();
    for (i, port) in ports.into_iter().enumerate() {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Bytes>(1);
        inputs.push(tx);
        let writer = &writer;
        let open = &open;
        forwards.push(async move {
            let channel = (2 * i) as u8;
            let error = match open(port).await {
                Err(e) => Some(format!("{e:#}")),
                Ok(mut handle) => {
                    let input = handle.input();
                    let upload = async {
                        while let Some(bytes) = rx.recv().await {
                            let _ = input.send(0, bytes).await;
                        }
                    };
                    let download = async {
                        while let Some(event) = handle.events.recv().await {
                            match event {
                                StreamEvent::Data { channel: 2, .. } => continue,
                                StreamEvent::Data { bytes, .. } => {
                                    let mut msg = vec![channel];
                                    msg.extend_from_slice(&bytes);
                                    writer.lock().await.binary(&msg).await?;
                                }
                                StreamEvent::Done { error, .. } => return Ok::<_, anyhow::Error>(error),
                            }
                        }
                        Ok(None)
                    };
                    tokio::select! {
                        _ = upload => None,
                        result = download => result?,
                    }
                }
            };
            if let Some(error) = error {
                let mut msg = vec![channel + 1];
                msg.extend_from_slice(error.as_bytes());
                writer.lock().await.binary(&msg).await?;
            }
            Ok::<_, anyhow::Error>(())
        });
    }
    let incoming = async {
        while let ws::Incoming::Binary(msg) | ws::Incoming::Text(msg) = reader.next().await? {
            if let Some(&channel) = msg.first()
                && channel % 2 == 0
                && let Some(input) = inputs.get(usize::from(channel / 2))
            {
                let _ = input.send(Bytes::from(msg).slice(1..)).await;
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    tokio::select! {
        result = incoming => result?,
        result = futures_util::future::try_join_all(forwards) => { result?; }
    }
    writer.into_inner().close().await
}

#[test]
fn port_forward_websocket_validates_channel_numbers() {
    assert_eq!(channel_ports(vec!["80,443".into(), "65535".into()]).unwrap(), [80, 443, 65535]);
    for raw in ["", "0", "65536", "80,", "+80", "abc"] {
        assert!(channel_ports(vec![raw.into()]).is_err());
    }
    assert!(channel_ports(Vec::new()).is_err());
    assert!(channel_ports(vec!["1".into(); 129]).is_err());
}

#[tokio::test]
async fn port_forward_websocket_routes_pairs_and_closes_quiet_streams() -> anyhow::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let open: super::spdy::Opener = Arc::new(|port| Box::pin(async move {
        if port == 443 {
            anyhow::bail!("refused");
        }
        Ok(StreamHandle::echo_upper_for_tests())
    }));
    let (server, mut client) = tokio::io::duplex(512);
    let server = tokio::spawn(forward_channels(server, vec![443, 80], open));
    tokio::time::timeout(Duration::from_secs(2), async {
        // WebSocket binary frames, each containing a channel and little-endian port.
        let mut buf = [0; 5];
        for frame in [[0, 187, 1], [1, 187, 1], [2, 80, 0], [3, 80, 0]] {
            client.read_exact(&mut buf).await?;
            assert_eq!(&buf[..2], &[0x82, 3]);
            assert_eq!(buf[2..], frame);
        }
        let mut error = [0; 10];
        client.read_exact(&mut error).await?;
        assert_eq!(&error, b"\x82\x08\x01refused");
        // A fragmented, masked message. The Pod receives only the payload.
        client.write_all(&[0x02, 0x82, 0, 0, 0, 0, 2, b'd', 0x80, 0x82, 0, 0, 0, 0, b'e', b'f']).await?;
        let mut data = [0; 6];
        client.read_exact(&mut data).await?;
        assert_eq!(&data, b"\x82\x04\x02DEF");
        client.write_all(&[0x88, 0x80, 0, 0, 0, 0]).await?;
        server.await??;
        Ok::<_, anyhow::Error>(())
    }).await?
}

#[tokio::test]
async fn port_forward_websocket_drains_all_chunks_before_close() -> anyhow::Result<()> {
    use tokio::io::AsyncReadExt;

    // The upstream v4 port-forward client can succeed on the first 10 bytes.
    // Queue all 100 bytes and EOF, then force the relay to wait for the reader.
    let open: super::spdy::Opener = Arc::new(|port| Box::pin(async move {
        assert_eq!(port, 80);
        let handle = StreamHandle::echo_upper_for_tests();
        for digit in b'0'..=b'9' {
            assert!(handle.send(0, Bytes::from(vec![digit; 10])).await);
        }
        handle.close_input().await;
        Ok(handle)
    }));
    let (server, mut client) = tokio::io::duplex(16);
    let mut received = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), async {
        tokio::try_join!(forward_channels(server, vec![80], open), async {
            client.read_to_end(&mut received).await?;
            Ok::<_, anyhow::Error>(())
        })
    }).await??;

    let mut expected = vec![0x82, 3, 0, 80, 0, 0x82, 3, 1, 80, 0];
    for digit in b'0'..=b'9' {
        expected.extend([0x82, 11, 0]);
        expected.extend([digit; 10]);
    }
    expected.extend([0x88, 2, 3, 232]); // Normal close (1000).
    assert_eq!(received, expected);
    Ok(())
}

#[test]
fn port_forward_websocket_negotiates_direct_channels_and_prefers_tunnel() {
    assert_eq!(port_protocol(PORT_CHANNELS).unwrap(), PORT_CHANNELS);
    assert_eq!(port_protocol(&format!("{PORT_CHANNELS}, {TUNNEL}")).unwrap(), TUNNEL);
    assert!(port_protocol("v5.channel.k8s.io").is_err());
}

/// Direct WebSocket channels, SPDY over WebSocket, or a plain SPDY upgrade.
pub(crate) async fn port_forward(state: &Arc<ApiState>, ns: &str, name: &str, req: &Req) -> Result<Response<Body>, ApiError> {
    let pod = state
        .get_object("", "pods", ns, name)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "NotFound", format!("pods \"{name}\" not found")))?;
    let node = util::s(&pod, "/spec/nodeName").to_string();
    if node.is_empty() || !state.hub.is_connected(&node) {
        return Err(ApiError::bad_request(format!("pod {name} is not running on a connected node")));
    }
    let uid = util::uid(&pod);
    let hub = state.hub.clone();
    let open: super::spdy::Opener = Arc::new(move |port| {
        let hub = hub.clone();
        let node = node.clone();
        let uid = uid.clone();
        Box::pin(async move { hub.open_stream(&node, |stream| Message::PortForward { stream, pod_uid: uid, port }).await })
    });
    let upgrade = req.header(UPGRADE.as_str()).to_ascii_lowercase();
    let on_upgrade = req.take_upgrade().ok_or_else(|| ApiError::bad_request("port-forward requires a connection upgrade"))?;
    let mut resp = Response::new(super::server::full(Bytes::new()));
    *resp.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    if upgrade == "websocket" {
        let protocol = port_protocol(req.header("sec-websocket-protocol"))?;
        let ports = (protocol == PORT_CHANNELS).then(|| channel_ports(req.query_all("ports"))).transpose()?;
        let key = req.header("sec-websocket-key");
        let h = resp.headers_mut();
        h.insert(UPGRADE, HeaderValue::from_static("websocket"));
        h.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
        h.insert("sec-websocket-accept", HeaderValue::from_str(&ws::accept_key(key)).unwrap());
        h.insert("sec-websocket-protocol", HeaderValue::from_static(protocol));
        tokio::spawn(async move {
            let Ok((upgraded, _audit)) = on_upgrade.wait().await else { return };
            if let Some(ports) = ports {
                let _ = forward_channels(TokioIo::new(upgraded), ports, open).await;
                return;
            }
            let (mut reader, mut writer) = ws::split(TokioIo::new(upgraded));
            // The SPDY byte stream is carried in binary messages.
            let (spdy_side, tunnel_side) = tokio::io::duplex(256 * 1024);
            let (mut from_spdy, mut to_spdy) = tokio::io::split(tunnel_side);
            let inbound = tokio::spawn(async move {
                use tokio::io::AsyncWriteExt;
                while let Ok(ws::Incoming::Binary(m) | ws::Incoming::Text(m)) = reader.next().await {
                    if to_spdy.write_all(&m).await.is_err() {
                        break;
                    }
                }
                let _ = to_spdy.shutdown().await;
            });
            let outbound = tokio::spawn(async move {
                use tokio::io::AsyncReadExt;
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    match from_spdy.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if writer.binary(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
                let _ = writer.close().await;
            });
            let _ = super::spdy::serve(spdy_side, open).await;
            inbound.abort();
            outbound.abort();
        });
    } else if upgrade.starts_with("spdy/3.1") {
        let h = resp.headers_mut();
        h.insert(UPGRADE, HeaderValue::from_static("SPDY/3.1"));
        h.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
        h.insert("x-stream-protocol-version", HeaderValue::from_static("portforward.k8s.io"));
        tokio::spawn(async move {
            let Ok((upgraded, _audit)) = on_upgrade.wait().await else { return };
            let _ = super::spdy::serve(TokioIo::new(upgraded), open).await;
        });
    } else {
        return Err(ApiError::bad_request("port-forward requires a WebSocket or SPDY/3.1 upgrade"));
    }
    Ok(resp)
}
