//! The wire protocol between the API server and node agents.
//!
//! One persistent, bidirectional byte stream per node (an upgraded HTTP
//! connection for remote nodes, an in-memory pipe for the local one) carries
//! length-prefixed frames:
//!
//! ```text
//! u32 length (big endian, of what follows) | u8 kind | u32 stream | payload
//! ```
//!
//! - kind 0, stream 0: a JSON [`Message`] (pod assignments, status, lookups)
//! - kind 1: stream data; the payload starts with a channel byte
//!   (0 stdin, 1 stdout, 2 stderr) followed by raw bytes
//! - kind 2: end of input on a stream (half close)
//!
//! Streams multiplex `kubectl logs`, `exec` and `port-forward` over the same
//! connection, so a remote node needs no inbound port and no extra
//! connections, and the API server never opens anything towards it.

use anyhow::{Context, Result, bail};
use hyper::body::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Largest frame accepted (pod objects and log chunks stay far below).
pub(super) const MAX_FRAME: usize = 16 * 1024 * 1024;

pub const PROTOCOL_VERSION: &str = "litek8s-agent/v1";

/// The agent answers [`Message::MachineReport`].
pub const MACHINE_FEATURE: &str = "machine";
/// A fixed read of the worker views on this connection's node.
pub const KUBELET_PODS_FEATURE: &str = "kubelet-pods-v1";
pub(crate) const MAX_KUBELET_PODS: usize = 4096;
pub(crate) const MAX_KUBELET_PODS_BYTES: usize = 1024 * 1024;
/// The agent can serve its two Prometheus endpoints over the node connection.
pub const KUBELET_METRICS_FEATURE: &str = "kubelet-metrics-v1";
pub(crate) const MAX_KUBELET_METRICS_BYTES: usize = 4 * 1024 * 1024;
pub const KUBELET_READ_FEATURE: &str = "kubelet-reads-v1";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum NodeRead {
    RunningPods,
    Summary,
    Cadvisor,
    Probes,
    Logs,
}

impl NodeRead {
    pub(crate) fn content_type(self) -> &'static str {
        match self {
            Self::Summary | Self::RunningPods => "application/json",
            Self::Probes | Self::Cadvisor => "text/plain; version=0.0.4",
            Self::Logs => "text/plain; charset=utf-8",
        }
    }
}

/// One bounded, sandbox-local application sample for a rollout.
pub const ROLLOUT_SAMPLE_FEATURE: &str = "rollout-sample-v1";
/// The agent sends [`Message::PodEvent`]s.
pub const POD_EVENTS_FEATURE: &str = "pod-events";
/// All Pod handlers enforce Strict and report initial Linux credentials.
pub const SUPPLEMENTAL_GROUPS_POLICY_FEATURE: &str = "supplemental-groups-policy";
/// The agent applies [`Message::ServiceSnapshot`] before rebuilding a container environment.
pub const SERVICE_SNAPSHOT_FEATURE: &str = "service-snapshot";
/// Batched snapshots use a separate feature so one-frame decoders receive
/// incremental ServiceUpdates and cannot publish a partial list.
pub const SERVICE_SNAPSHOT_BATCHES_FEATURE: &str = "service-snapshot-batches";

/// The agent can remove a node-local PersistentVolume.
pub const VOLUME_RECLAIM_FEATURE: &str = "local-volume-reclaim";
/// The agent honors the backing choice on static local PVs.
pub const LOCAL_BACKING_FEATURE: &str = "local-volume-backing";
/// The agent respects the cluster's LoadBalancer owner.
pub const LOAD_BALANCER_OWNER_FEATURE: &str = "load-balancer-owner";

/// Identity of the Pod whose current assignment authorizes a lookup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PodIdentity {
    pub namespace: String,
    pub name: String,
    pub uid: String,
}

/// The kubelet PodList deliberately contains only identity, IP and phase.
/// The server decodes this schema before returning any agent-supplied data.
#[derive(Serialize, Deserialize)]
pub(crate) struct KubeletPod {
    pub metadata: PodIdentity,
    pub status: KubeletPodStatus,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct KubeletPodStatus {
    #[serde(rename = "podIP")]
    pub pod_ip: Option<String>,
    pub phase: String,
}

pub(crate) fn kubelet_pod_list(items: Vec<KubeletPod>) -> Value {
    serde_json::json!({"kind": "PodList", "apiVersion": "v1", "items": items})
}

impl PodIdentity {
    pub(super) fn of(pod: &Value) -> Self {
        use crate::kube::controllers::util::{name, s, uid};
        Self {
            namespace: s(pod, "/metadata/namespace").to_owned(),
            name: name(pod),
            uid: uid(pod).to_owned(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    // ---- agent → server
    /// First message: the Node object to register (labels, capacity, ...),
    /// and what this agent can do beyond the base protocol (`metrics`,
    /// `logs`): the server only uses those with agents that announce them.
    Hello {
        node: Value,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        features: Vec<String>,
    },
    PodStatus { namespace: String, name: String, uid: String, status: Value },
    /// A Pod has stopped. The agent confirms CSI and DRA cleanup separately.
    PodTerminated {
        namespace: String,
        name: String,
        uid: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        csi_released: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        dra_released: bool,
    },
    /// Look up an object a pod needs (configmaps, secrets, claims, volumes)
    /// or mint a service account token (`resource: "token"`).
    Get {
        id: u64,
        resource: String,
        namespace: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pod: Option<PodIdentity>,
    },
    /// The registered CSI drivers and their topology on this node.
    CsiNode { drivers: Vec<super::csi::DriverReport> },
    /// Complete local registration inventory after a successful registry scan.
    DraDrivers { drivers: Vec<String> },
    /// The complete set of extended resources supplied by device plugins.
    DevicePluginResources { resources: super::device_plugin::Resources },
    NodeResources { report: Box<super::pressure::Report> },
    /// Sent every few seconds: renews the node's Lease. The server answers
    /// each with `HeartbeatAck`, so both ends notice a dead connection.
    Heartbeat,
    /// Selected runtimes report dependency health independently of the Lease.
    RuntimeHeartbeat {
        ready: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        microvm_ready: Option<bool>,
        /// None retains the previous report. An empty map releases all groups.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shared_reservations: Option<crate::kube::microvm_shared::Reservations>,
    },
    /// A batch of samples (see `crate::obs::node`): series not sent on this
    /// connection before come with their labels, then only by id.
    Metrics {
        ts: i64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        series: Vec<(u32, Vec<(String, String)>)>,
        values: Vec<(u32, f64)>,
        /// IDs evicted by the agent, distinct from series missing for one tick.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        retired: Vec<u32>,
    },
    /// How this node's WireGuard peers get through (peer name → state;
    /// `crate::kube::agent::relay`), sent when it changes and after each
    /// (re)connection, only to servers whose `Welcome` asked for it.
    OverlayStatus { peers: super::relay::Reports },
    /// The exact origin mappings successfully installed on this destination.
    HostSourcesApplied { sources: std::collections::BTreeMap<String, super::overlay::HostSourceMapping> },
    /// An event about one of this node's pods only the node sees (a probe
    /// failed, a container is killed for it), recorded by the server as the
    /// kubelet's. Only to servers whose `Welcome` asked for them.
    PodEvent {
        namespace: String,
        name: String,
        uid: String,
        /// `Normal` or `Warning`.
        event_type: String,
        reason: String,
        message: String,
    },
    /// A stream finished; for exec, with the command's exit code.
    StreamDone {
        stream: u32,
        #[serde(default)]
        exit_code: Option<i64>,
        #[serde(default)]
        error: Option<String>,
    },

    // ---- server → agent
    /// Accepted. `api_host`/`api_port` are where pods reach the API server.
    Welcome {
        node: String,
        api_host: String,
        api_port: u16,
        #[serde(default, skip_serializing_if = "super::ServiceDataplane::is_builtin")]
        service_dataplane: super::ServiceDataplane,
        /// Cluster DNS answers on port 53.
        #[serde(default)]
        cluster_dns: bool,
        /// A specific DNS listener address. Otherwise pods use `api_host`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cluster_dns_ip: Option<std::net::IpAddr>,
        /// Observability is on: send metrics this often, keep the log
        /// archive this way. Absent: send none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        obs: Option<crate::obs::ObsSettings>,
        /// Send `OverlayStatus` reports (the agent announced `overlay-status`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        overlay_status: bool,
        /// This server accepts HostSourcesApplied.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        host_source_ack: bool,
        /// `NetPolicy` messages follow (the agent announced `network-policy`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        network_policy: bool,
        /// Send `PodEvent`s (the agent announced `pod-events`).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        pod_events: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        csi_enabled: bool,
        /// The server repairs empty CSINode state from its change feed.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        csi_empty_repair: bool,
        /// A [`Message::ServiceSnapshot`] replaces the Service list before pods are sent.
        /// Absent on older servers: the agent keeps the incremental [`Message::ServiceUpdate`] flow.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        service_snapshot: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        device_plugin_reports: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        resource_reports: bool,
        /// Cluster-wide owner of classless LoadBalancers. Absent on older servers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        loadbalancer_owner: Option<crate::integrations::LoadBalancerOwner>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        dra_enabled: bool,
        /// Older servers cannot decode DraDrivers.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        dra_driver_reports: bool,
    },
    HeartbeatAck,
    /// The other nodes of the pod overlay (all of them, each time), with
    /// the relay to use for those this node has no direct path to.
    /// `relay`: this node forwards between nodes that have none.
    Peers {
        peers: Vec<super::overlay::NodePeer>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        relay: bool,
        /// Peer NodePort destinations when Pod routes are external.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        node_port_ips: Vec<std::net::Ipv4Addr>,
        /// The full Service list follows and is committed by SyncDone.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        service_sync: bool,
    },
    /// The server lost track of this node for a while (its pods were marked
    /// not ready): report every pod's status again.
    Resync,
    /// NetworkPolicy rules of this node's pods (pod uid → rules; `None`:
    /// no longer isolated), always sent before the `PodUpsert` they matter
    /// for. `full`: the whole set, replacing the agent's. Only to agents
    /// that announce `network-policy`.
    NetPolicy {
        #[serde(default)]
        pods: std::collections::BTreeMap<String, Option<super::netpol::PodRules>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        full: bool,
    },
    /// A pod bound to this node was created or changed.
    PodUpsert { pod: Value },
    PodDelete {
        uid: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        force: bool,
    },
    /// Every pod of this node has been sent; anything else running is stale.
    SyncDone,
    /// Legacy server notification for a PersistentVolume deleted from the API.
    VolumeDelete { name: String },
    /// Remove a terminating local PV's runtime volume, then acknowledge it.
    VolumeReclaim { name: String, uid: String },
    VolumeReclaimed { name: String, uid: String },
    /// A projected object changed or a claim became ready for CSI node expansion.
    ObjectChanged { resource: String, namespace: String, name: String },
    /// A Service changed; `service: None` is a delete. Bundled forwarding
    /// also needs backends in the shape of Endpoints. Both modes use Services
    /// for Pod environment variables.
    ServiceUpdate {
        namespace: String,
        name: String,
        #[serde(default)]
        service: Option<Value>,
        #[serde(default)]
        endpoints: Option<Value>,
    },
    /// One batch of the Service list for Pod environment variables. Sent only
    /// to agents that announce [`SERVICE_SNAPSHOT_BATCHES_FEATURE`], and before their
    /// pods. `more` means further batches from the same store revision follow.
    /// The agent keeps its previous list until a batch with `more: false`.
    /// Absent `more` is a complete list, which is what a sender of one snapshot
    /// still means. Older agents never receive this variant.
    ServiceSnapshot {
        services: Vec<ServiceLink>,
        /// Further batches from this list follow.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        more: bool,
    },
    GetResult {
        id: u64,
        #[serde(default)]
        object: Option<Value>,
    },
    Exec {
        stream: u32,
        pod_uid: String,
        container: String,
        command: Vec<String>,
        stdin: bool,
        tty: bool,
    },
    Logs {
        stream: u32,
        pod_uid: String,
        container: String,
        follow: bool,
        previous: bool,
        timestamps: bool,
        #[serde(default)]
        tail_lines: Option<i64>,
        #[serde(default)]
        since_seconds: Option<i64>,
        #[serde(default)]
        limit_bytes: Option<i64>,
    },
    PortForward { stream: u32, pod_uid: String, port: u16 },
    RolloutSample {
        stream: u32,
        pod_uid: String,
        port: u16,
        signal: crate::obs::application::Signal,
    },
    /// Search this node's container logs; matching lines come back as JSON
    /// lines on the stream (`crate::obs::logs`).
    LogQuery { stream: u32, query: crate::obs::logs::LogQuery },
    /// This node's machine as the API server's own reports it (`what`:
    /// `cpu`, `memory` or `disk`, the bodies of `/litek8s/v1/<what>`): one
    /// JSON document on the stream. Agents announce [`MACHINE_FEATURE`].
    MachineReport { stream: u32, what: String },
    /// One JSON array of KubeletPod on stdout, followed by StreamDone.
    /// No path, address, HTTP headers or credentials cross this boundary.
    KubeletPods { stream: u32 },
    /// One Prometheus text frame for /metrics or /metrics/resource.
    KubeletMetrics { stream: u32, resource: bool },
    KubeletRead { stream: u32, endpoint: NodeRead, query: String },
    Resize { stream: u32, width: u16, height: u16 },
    /// The client went away: stop the stream.
    Cancel { stream: u32 },
}

/// One Service in a [`Message::ServiceSnapshot`]. Endpoints stay on
/// [`Message::ServiceUpdate`]: external forwarding does not use them for
/// Pod environment variables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceLink {
    pub namespace: String,
    pub name: String,
    pub service: Value,
}

#[derive(Debug, Clone)]
pub enum Frame {
    Control(Message),
    Data { stream: u32, channel: u8, bytes: Bytes },
    CloseInput { stream: u32 },
}

/// Split one store revision into frames the agent will accept.
///
/// Every batch but the last has `more: true`. The encoded frame, including
/// its 5-byte kind and stream prefix, stays within `max_frame`. A single
/// Service that cannot fit is an error: a partial list is not sent in its place.
#[cfg(test)]
fn service_snapshot_frames(links: Vec<ServiceLink>) -> Result<Vec<Message>> {
    service_snapshot_frames_limited(links, MAX_FRAME)
}

pub(crate) fn service_snapshot_frames_limited(links: Vec<ServiceLink>, max_frame: usize) -> Result<Vec<Message>> {
    let empty = Message::ServiceSnapshot { services: Vec::new(), more: false };
    let last_overhead = serde_json::to_vec(&empty)?.len() + 5;
    let last_limit = max_frame.checked_sub(last_overhead).context("agent frame limit cannot hold a Service snapshot")?;
    if links.is_empty() {
        return Ok(vec![empty]);
    }
    let continuation_overhead = serde_json::to_vec(&Message::ServiceSnapshot { services: Vec::new(), more: true })?.len() + 5;
    let continuation_limit = max_frame.saturating_sub(continuation_overhead);
    let count = links.len();
    let mut batches = Vec::new();
    let mut current = Vec::new();
    let mut used = 0;
    for (index, link) in links.into_iter().enumerate() {
        let limit = if index + 1 == count { last_limit } else { continuation_limit };
        let len = serde_json::to_vec(&link).context("encode Service snapshot link")?.len();
        if len > limit {
            bail!("Service {}/{} does not fit in one agent frame", link.namespace, link.name);
        }
        if !current.is_empty() && used + 1 + len > limit {
            batches.push(Message::ServiceSnapshot { services: std::mem::take(&mut current), more: true });
            used = 0;
        }
        used += len + usize::from(!current.is_empty());
        current.push(link);
    }
    batches.push(Message::ServiceSnapshot { services: current, more: false });
    Ok(batches)
}

pub async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, frame: &Frame) -> Result<()> {
    let (kind, stream, payload): (u8, u32, Vec<u8>) = match frame {
        Frame::Control(msg) => (0, 0, serde_json::to_vec(msg)?),
        Frame::Data { stream, channel, bytes } => {
            let mut p = Vec::with_capacity(bytes.len() + 1);
            p.push(*channel);
            p.extend_from_slice(bytes);
            (1, *stream, p)
        }
        Frame::CloseInput { stream } => (2, *stream, Vec::new()),
    };
    write_wire_frame(w, kind, stream, &payload).await
}

async fn write_wire_frame<W: AsyncWrite + Unpin>(w: &mut W, kind: u8, stream: u32, payload: &[u8]) -> Result<()> {
    let len = (payload.len() + 5) as u32;
    let mut header = [0u8; 9];
    header[..4].copy_from_slice(&len.to_be_bytes());
    header[4] = kind;
    header[5..9].copy_from_slice(&stream.to_be_bytes());
    w.write_all(&header).await?;
    w.write_all(payload).await?;
    Ok(())
}

pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Option<Frame>> {
    read_frame_limited(r, MAX_FRAME).await
}

pub(super) async fn read_frame_limited<R: AsyncRead + Unpin>(r: &mut R, max_frame: usize) -> Result<Option<Frame>> {
    let Some(buf) = read_wire_frame(r, max_frame).await? else { return Ok(None) };
    let kind = buf[0];
    let stream = u32::from_be_bytes([buf[1], buf[2], buf[3], buf[4]]);
    let payload = &buf[5..];
    Ok(Some(match kind {
        0 => Frame::Control(serde_json::from_slice(payload).context("invalid control message")?),
        1 => {
            let (&channel, rest) = payload.split_first().context("empty data frame")?;
            Frame::Data { stream, channel, bytes: Bytes::copy_from_slice(rest) }
        }
        2 => Frame::CloseInput { stream },
        other => bail!("unknown frame kind {other}"),
    }))
}

async fn read_wire_frame<R: AsyncRead + Unpin>(r: &mut R, max_frame: usize) -> Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_be_bytes(len) as usize;
    if !(5..=max_frame).contains(&len) {
        bail!("invalid frame length {len}");
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await.context("truncated frame")?;
    Ok(Some(buf))
}

#[cfg(any(all(target_os = "linux", target_arch = "x86_64"), test))]
pub(super) async fn read_control<R, M>(r: &mut R, max_frame: usize) -> Result<M>
where
    R: AsyncRead + Unpin,
    M: serde::de::DeserializeOwned,
{
    let buf = read_wire_frame(r, max_frame).await?.context("missing control frame")?;
    anyhow::ensure!(buf.starts_with(&[0; 5]), "expected a control frame on stream 0");
    serde_json::from_slice(&buf[5..]).context("invalid control message")
}

#[cfg(any(all(target_os = "linux", target_arch = "x86_64"), test))]
pub(super) async fn write_control<W: AsyncWrite + Unpin>(w: &mut W, msg: &impl Serialize) -> Result<()> {
    write_wire_frame(w, 0, 0, &serde_json::to_vec(msg)?).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frames_roundtrip() {
        let (mut a, mut b) = tokio::io::duplex(1024);
        let frames = vec![
            Frame::Control(Message::SyncDone),
            Frame::Data { stream: 7, channel: 1, bytes: Bytes::from_static(b"hello") },
            Frame::CloseInput { stream: 7 },
        ];
        for f in &frames {
            write_frame(&mut a, f).await.unwrap();
        }
        drop(a);
        assert!(matches!(read_frame(&mut b).await.unwrap(), Some(Frame::Control(Message::SyncDone))));
        match read_frame(&mut b).await.unwrap() {
            Some(Frame::Data { stream, channel, bytes }) => {
                assert_eq!((stream, channel, &bytes[..]), (7, 1, &b"hello"[..]));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(read_frame(&mut b).await.unwrap(), Some(Frame::CloseInput { stream: 7 })));
        assert!(read_frame(&mut b).await.unwrap().is_none());
    }

    #[test]
    fn metrics_retirements_are_backward_compatible() {
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum LegacyMessage {
            Metrics { ts: i64, values: Vec<(u32, f64)> },
        }

        let legacy = serde_json::json!({"type": "metrics", "ts": 10, "values": [[2, 1.5]]});
        let msg: Message = serde_json::from_value(legacy.clone()).unwrap();
        assert!(matches!(&msg, Message::Metrics { retired, .. } if retired.is_empty()));
        assert_eq!(serde_json::to_value(msg).unwrap(), legacy);

        let msg = Message::Metrics { ts: 20, series: vec![], values: vec![(2, 3.5)], retired: vec![1, 3] };
        let bytes = serde_json::to_vec(&msg).unwrap();
        assert!(matches!(serde_json::from_slice::<Message>(&bytes).unwrap(),
            Message::Metrics { retired, .. } if retired == [1, 3]));
        let LegacyMessage::Metrics { ts, values } = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(ts, 20);
        assert_eq!(values, [(2, 3.5)]);
    }

    #[test]
    fn older_welcome_omits_the_service_snapshot_flag() {
        let raw = r#"{"type":"welcome","node":"n1","api_host":"10.0.0.1","api_port":6443}"#;
        let Message::Welcome { service_snapshot, service_dataplane, csi_enabled, csi_empty_repair, .. } = serde_json::from_str(raw).unwrap() else {
            panic!("welcome");
        };
        assert!(!service_snapshot);
        assert!(service_dataplane.is_builtin());
        assert!(!csi_enabled && !csi_empty_repair);
    }

    #[test]
    fn node_port_peer_addresses_are_backward_compatible() {
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum LegacyMessage {
            Peers { peers: Vec<super::super::overlay::NodePeer>, service_sync: bool },
        }

        let legacy = r#"{"type":"peers","peers":[],"service_sync":true}"#;
        let msg: Message = serde_json::from_str(legacy).unwrap();
        assert!(matches!(&msg, Message::Peers { node_port_ips, service_sync: true, .. } if node_port_ips.is_empty()));
        assert_eq!(serde_json::to_value(msg).unwrap(), serde_json::from_str::<Value>(legacy).unwrap());

        let msg = Message::Peers {
            peers: vec![], relay: false, node_port_ips: vec!["192.0.2.11".parse().unwrap()], service_sync: true,
        };
        let LegacyMessage::Peers { peers, service_sync } = serde_json::from_value(serde_json::to_value(msg).unwrap()).unwrap();
        assert!(peers.is_empty() && service_sync);
    }

    #[test]
    fn service_snapshot_roundtrips_and_ignores_unknown_fields() {
        let msg = Message::ServiceSnapshot {
            services: vec![ServiceLink {
                namespace: "app".into(),
                name: "web".into(),
                service: serde_json::json!({"spec": {"clusterIP": "10.43.1.2"}}),
            }],
            more: false,
        };
        let bytes = serde_json::to_vec(&msg).unwrap();
        assert!(!bytes.windows(6).any(|window| window == b"\"more\""));
        assert!(matches!(
            serde_json::from_slice::<Message>(&bytes).unwrap(),
            Message::ServiceSnapshot { services, more: false } if services.len() == 1
        ));
        let continued = Message::ServiceSnapshot { services: vec![], more: true };
        assert!(matches!(
            serde_json::from_slice::<Message>(&serde_json::to_vec(&continued).unwrap()).unwrap(),
            Message::ServiceSnapshot { more: true, .. }
        ));
        // A sender that still puts the whole list in one snapshot omits `more`.
        let legacy = serde_json::json!({"type": "service_snapshot", "services": [{"namespace": "app", "name": "web", "service": {}}]});
        assert!(matches!(
            serde_json::from_value::<Message>(legacy).unwrap(),
            Message::ServiceSnapshot { services, more: false } if services.len() == 1
        ));
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        value["future"] = serde_json::json!(true);
        assert!(matches!(serde_json::from_value::<Message>(value).unwrap(), Message::ServiceSnapshot { .. }));
    }

    fn link(name: &str, pad: usize) -> ServiceLink {
        ServiceLink {
            namespace: "app".into(),
            name: name.into(),
            service: serde_json::json!({"metadata": {"name": name, "namespace": "app"}, "spec": {"clusterIP": "10.43.0.2", "note": "n".repeat(pad)}}),
        }
    }

    #[test]
    fn final_service_snapshot_can_use_the_entire_frame() {
        let links = vec![link("web", 100)];
        let full = Message::ServiceSnapshot { services: links.clone(), more: false };
        let exactly = serde_json::to_vec(&full).unwrap().len() + 5;
        let frames = service_snapshot_frames_limited(links, exactly).unwrap();
        assert!(matches!(&frames[..], [Message::ServiceSnapshot { more: false, services }] if services.len() == 1));
    }

    #[test]
    fn many_services_are_split_across_frames_until_the_last_batch() {
        let links: Vec<_> = (0..12).map(|index| link(&format!("svc-{index:02}"), 80)).collect();
        let frames = service_snapshot_frames_limited(links.clone(), 700).unwrap();
        assert!(frames.len() > 1, "expected several batches, got {}", frames.len());
        let mut restored = Vec::new();
        for (index, frame) in frames.iter().enumerate() {
            let Message::ServiceSnapshot { services, more } = frame else { panic!("snapshot") };
            assert_eq!(*more, index + 1 != frames.len());
            let payload = serde_json::to_vec(frame).unwrap();
            assert!(payload.len() + 5 <= 700, "frame {} is {} bytes", index, payload.len() + 5);
            restored.extend(services.clone());
        }
        assert_eq!(restored, links);
        let one = service_snapshot_frames(vec![link("web", 0), link("db", 0)]).unwrap();
        assert!(matches!(&one[..], [Message::ServiceSnapshot { more: false, services }] if services.len() == 2));
        let empty = service_snapshot_frames(Vec::new()).unwrap();
        assert!(matches!(&empty[..], [Message::ServiceSnapshot { more: false, services }] if services.is_empty()));
        let error = service_snapshot_frames_limited(vec![link("huge", 4_000)], 700).unwrap_err();
        assert!(error.to_string().contains("app/huge"), "{error}");
        assert!(!error.to_string().contains("clusterIP"));
    }
}

/// Only a single named service and bounded tail. Never forward host paths or flags.
pub(crate) fn log_query(raw: &str) -> Option<(String, u16)> {
    if raw.len() > 512 { return None; }
    let (mut unit, mut lines) = (None, None);
    for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        match key.as_ref() {
            "query" if unit.is_none() && !value.is_empty() && value.len() <= 100
                && value.starts_with(|c: char| c.is_ascii_alphanumeric())
                && value.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c)) => unit = Some(value.into_owned()),
            "tailLines" if lines.is_none() => lines = Some(value.parse().ok()?),
            _ => return None,
        }
    }
    let lines = lines.unwrap_or(100);
    (1..=1000).contains(&lines).then_some((unit?, lines))
}
