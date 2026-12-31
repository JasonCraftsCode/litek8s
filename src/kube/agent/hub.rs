//! Server side of the node agent protocol.
//!
//! For each connected node the hub pushes the pods bound to it (an initial
//! sync, then every change, straight from the store's change feed), applies
//! the status the agent reports, answers its lookups, and relays log, exec
//! and port-forward streams opened by API clients.
//!
//! Heartbeats renew the node's Lease in `kube-node-lease`. A dropped
//! connection does not change the node's status by itself: the node
//! lifecycle controller decides when a node whose Lease stopped is Unknown
//! (after a grace period, so a laptop that sleeps or a node that restarts
//! quickly keeps its pods).

mod slices;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use anyhow::{Context, Result, bail};
use hyper::body::Bytes;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, BufWriter};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, mpsc};

use super::device_plugin::{self, Resources};
use super::netpol::{self, PodRules};
use super::overlay::{
    ANNOTATION_ENDPOINT, ANNOTATION_HOST_SOURCE, ANNOTATION_HOST_SOURCE_SESSION,
    ANNOTATION_HOST_SOURCES_APPLIED, ANNOTATION_PSK, ANNOTATION_PUBLIC_KEY, HostSourceMapping, NodePeer,
};
use crate::kube::store::{CommitFence, RevisionGuard};
use super::protocol::{Frame, Message, PodIdentity, read_frame, write_frame};
use super::relay::{self, MeshNode, Route};
use super::runtime::SharedVmSpec;
use crate::integrations::CloudProvider;
use crate::kube::certificates;
use crate::kube::controllers::{local_volume, util};
use crate::kube::microvm_shared;
use crate::kube::server::{ApiError, ApiState};
use crate::kube::service::endpoint_slice_service;
use crate::kube::store::EventType;
use crate::obs::server::Obs;
use crate::obs::tsdb::Labels;

/// What a relayed stream delivers to the API handler.
#[derive(Debug)]
pub enum StreamEvent {
    Data { channel: u8, bytes: Bytes },
    Done { exit_code: Option<i64>, error: Option<String> },
}

struct NodeConn {
    id: u64,
    /// What the agent announced it can do beyond the base protocol.
    features: Vec<String>,
    tx: mpsc::Sender<Frame>,
    cancels: Weak<PendingCancels>,
    replaced: tokio::sync::oneshot::Sender<()>,
    streams: Arc<Mutex<HashMap<u32, mpsc::Sender<StreamEvent>>>>,
}

#[derive(Default)]
pub struct AgentHub {
    nodes: Mutex<HashMap<String, NodeConn>>,
    next_stream: AtomicU32,
    next_conn: AtomicU64,
}

/// An open relay to an agent. Dropping it cancels the stream on the node.
pub struct StreamHandle {
    pub id: u32,
    tx: mpsc::Sender<Frame>,
    cancels: Weak<PendingCancels>,
    pub events: mpsc::Receiver<StreamEvent>,
    streams: Arc<Mutex<HashMap<u32, mpsc::Sender<StreamEvent>>>>,
}

impl StreamHandle {
    pub async fn send(&self, channel: u8, bytes: Bytes) -> bool {
        self.tx.send(Frame::Data { stream: self.id, channel, bytes }).await.is_ok()
    }

    pub async fn close_input(&self) {
        let _ = self.tx.send(Frame::CloseInput { stream: self.id }).await;
    }

    pub async fn resize(&self, width: u16, height: u16) {
        let _ = self.tx.send(Frame::Control(Message::Resize { stream: self.id, width, height })).await;
    }

    /// A sender for input, usable from another task.
    pub fn input(&self) -> StreamInput {
        StreamInput { id: self.id, tx: self.tx.clone() }
    }

    /// A stream that answers every chunk of input upper-cased (tests of
    /// what relays streams).
    #[cfg(test)]
    pub fn echo_upper_for_tests() -> StreamHandle {
        let (tx, mut frames) = mpsc::channel::<Frame>(16);
        let (events_tx, events) = mpsc::channel(16);
        tokio::spawn(async move {
            while let Some(frame) = frames.recv().await {
                match frame {
                    Frame::Data { bytes, .. } => {
                        let _ = events_tx.send(StreamEvent::Data { channel: 1, bytes: Bytes::from(bytes.to_ascii_uppercase()) }).await;
                    }
                    Frame::CloseInput { .. } => {
                        let _ = events_tx.send(StreamEvent::Done { exit_code: None, error: None }).await;
                    }
                    Frame::Control(_) => break,
                }
            }
        });
        StreamHandle { id: 1, tx, cancels: Weak::new(), events, streams: Arc::default() }
    }
}

#[derive(Clone)]
pub struct StreamInput {
    id: u32,
    tx: mpsc::Sender<Frame>,
}

impl StreamInput {
    pub async fn send(&self, channel: u8, bytes: Bytes) -> bool {
        self.tx.send(Frame::Data { stream: self.id, channel, bytes }).await.is_ok()
    }

    pub async fn close(&self) {
        let _ = self.tx.send(Frame::CloseInput { stream: self.id }).await;
    }

    pub async fn resize(&self, width: u16, height: u16) {
        let _ = self.tx.send(Frame::Control(Message::Resize { stream: self.id, width, height })).await;
    }
}

impl Drop for StreamHandle {
    fn drop(&mut self) {
        // Only the first removal of a live stream can queue a cancellation.
        // StreamDone and connection teardown also remove these entries.
        if self.streams.lock().unwrap().remove(&self.id).is_none() {
            return;
        }
        if let Err(mpsc::error::TrySendError::Full(_)) = self.tx.try_send(Frame::Control(Message::Cancel { stream: self.id }))
            && let Some(cancels) = self.cancels.upgrade()
        {
            let mut ids = cancels.ids.lock().unwrap();
            ids.push(self.id);
            if ids.len() == 1 {
                cancels.ready.notify_one();
            }
        }
    }
}

/// Only the writer owns this queue. A handle outliving its connection can
/// neither keep pending IDs alive nor cancel a stream on a new connection.
#[derive(Default)]
struct PendingCancels {
    ids: Mutex<Vec<u32>>,
    ready: Notify,
}

async fn write_frames<W: AsyncWrite + Unpin>(writer: W, mut rx: mpsc::Receiver<Frame>, cancels: Arc<PendingCancels>) -> Result<()> {
    let mut writer = BufWriter::new(writer);
    loop {
        tokio::select! {
            biased;
            _ = cancels.ready.notified() => {
                let ids = std::mem::take(&mut *cancels.ids.lock().unwrap());
                // The stream's opening request may still be queued. Drain
                // this bounded prefix first, never waiting for new traffic
                // to stop or letting Cancel overtake its own request.
                for _ in 0..rx.len() {
                    let Some(frame) = rx.recv().await else { break };
                    write_frame(&mut writer, &frame).await?;
                }
                for stream in ids {
                    write_frame(&mut writer, &Frame::Control(Message::Cancel { stream })).await?;
                }
            }
            frame = rx.recv() => {
                let Some(frame) = frame else { return Ok(()) };
                write_frame(&mut writer, &frame).await?;
                // Flush once the queue is drained, batching bursts.
                if !rx.is_empty() {
                    continue;
                }
            }
        }
        writer.flush().await.context("flush agent frames")?;
    }
}

/// The server closes a connection the agent has been silent on this long
/// (agents send a heartbeat every 10 s).
const AGENT_SILENCE: std::time::Duration = std::time::Duration::from_secs(35);
/// How long a node's Lease lasts without renewal (as the kubelet sets it).
pub const LEASE_DURATION_SECS: i64 = 40;

impl AgentHub {
    pub fn is_connected(&self, node: &str) -> bool {
        self.nodes.lock().unwrap().contains_key(node)
    }

    /// Connected nodes whose agent announced `feature`.
    pub fn nodes_with_feature(&self, feature: &str) -> Vec<String> {
        let mut v: Vec<String> = self.nodes.lock().unwrap().iter().filter(|(_, c)| c.features.iter().any(|f| f == feature)).map(|(n, _)| n.clone()).collect();
        v.sort();
        v
    }

    pub fn connected_count(&self) -> usize {
        self.nodes.lock().unwrap().len()
    }

    pub fn stream_count(&self) -> usize {
        self.nodes.lock().unwrap().values().map(|c| c.streams.lock().unwrap().len()).sum()
    }

    /// Open a stream on `node`. `request` builds the opening message from
    /// the stream id.
    pub async fn open_stream(&self, node: &str, request: impl FnOnce(u32) -> Message) -> Result<StreamHandle> {
        self.open_optional_stream(node, None, request).await
    }

    /// Check the feature on the same connection that receives the request.
    /// An older agent may have reconnected since the last feature lookup.
    pub(crate) async fn open_optional_stream(&self, node: &str, feature: Option<&str>, request: impl FnOnce(u32) -> Message) -> Result<StreamHandle> {
        let tx = {
            let nodes = self.nodes.lock().unwrap();
            let conn = nodes.get(node).with_context(|| format!("node \"{node}\" is not connected"))?;
            if let Some(feature) = feature {
                anyhow::ensure!(conn.features.iter().any(|f| f == feature), "node does not support {feature}");
            }
            conn.tx.clone()
        };
        // A cancelled wait for capacity must never create a stream or grow
        // the cancellation queue while the writer is blocked.
        let permit = tx.reserve().await.with_context(|| format!("node \"{node}\" disconnected"))?;
        let id = self.next_stream.fetch_add(1, Ordering::Relaxed) + 1;
        let frame = Frame::Control(request(id));
        let (events_tx, events) = mpsc::channel(64);
        let (streams, cancels) = {
            // Don't insert into a disconnected stream table after waiting.
            let nodes = self.nodes.lock().unwrap();
            let conn = nodes.get(node).filter(|c| c.tx.same_channel(&tx)).with_context(|| format!("node \"{node}\" disconnected"))?;
            conn.streams.lock().unwrap().insert(id, events_tx);
            (conn.streams.clone(), conn.cancels.clone())
        };
        permit.send(frame);
        Ok(StreamHandle { id, tx, cancels, events, streams })
    }

    /// Serve one agent connection until it ends. `authenticated` is the
    /// node name and UID the connection's credentials are for (`None`: the in-process
    /// local node).
    pub async fn serve_agent<IO>(api: Arc<ApiState>, io: IO, api_host: String, api_port: u16, authenticated: Option<(String, String, Option<std::net::IpAddr>, u64)>) -> Result<()>
    where
        IO: AsyncRead + AsyncWrite + Send + 'static,
    {
        let hub = api.hub.clone();
        let term = api.etcd_multi().zip(crate::kube::etcd::multi::current_term());
        let lost_writer = || async {
            match term {
                Some((multi, term)) => multi.lost(term).await,
                None => std::future::pending().await,
            }
        };
        let (reader, writer) = tokio::io::split(io);
        let mut reader = BufReader::new(reader);
        let hello = tokio::select! {
            hello = tokio::time::timeout(AGENT_SILENCE, read_frame(&mut reader)) => hello,
            _ = lost_writer() => bail!("etcd writer changed before the agent connected"),
        };
        let node = match hello {
            Ok(Ok(Some(Frame::Control(Message::Hello { node, features })))) => (node, features),
            _ => bail!("agent did not say hello"),
        };
        let (mut node, features) = node;
        let microvm_health = features.iter().any(|feature| feature == super::MICROVM_HEALTH_FEATURE);
        let local_backing = features.iter().any(|feature| feature == super::protocol::LOCAL_BACKING_FEATURE);
        let node_name = util::name(&node);
        if node_name.is_empty() {
            bail!("agent sent a Node without a name");
        }
        if let Some((name, uid, _, _)) = &authenticated {
            if name != &node_name || current_node(&api, name, uid).is_none() {
                api.audit_agent_denial(name, "registration-identity");
                bail!("agent registration does not match its current Node");
            }
            restrict_hello(&mut node);
        }
        let network_profile = node.pointer("/metadata/annotations").and_then(|a| a.get(super::ANNOTATION_NETWORK_PROFILE)).and_then(Value::as_str).unwrap_or(super::DEFAULT_NETWORK_PROFILE);
        let expected = api.node_integrations.network_profile();
        if network_profile != expected {
            bail!("agent Pod network profile {network_profile} does not match cluster profile {expected}");
        }
        let bundled_routes = api.integrations().pod_routes_owner.is_bundled();
        let overlay_feature = features.iter().any(|f| f == super::OVERLAY_STATUS_FEATURE);
        if !bundled_routes && (overlay_feature || node["metadata"]["annotations"].get(ANNOTATION_PUBLIC_KEY).is_some()) {
            bail!("node {node_name} has WireGuard enabled but the cluster uses external Pod routes; rejoin without WireGuard");
        }
        let service_dataplane = api.node_integrations.service_dataplane;
        let announced = node.pointer("/metadata/annotations").and_then(|a| a.get(super::ANNOTATION_SERVICE_DATAPLANE)).and_then(Value::as_str).unwrap_or("builtin");
        if announced != service_dataplane.name() {
            bail!("agent Service dataplane {announced} does not match cluster dataplane {}", service_dataplane.name());
        }
        if service_dataplane.is_builtin()
            && api.integrations().loadbalancer_owner == crate::integrations::LoadBalancerOwner::External
            && !features.iter().any(|f| f == super::protocol::LOAD_BALANCER_OWNER_FEATURE)
        {
            eprintln!("apiserver: upgrade node {node_name} to enforce external LoadBalancer ownership on its listeners");
        }
        let credential_key = crate::kube::join::worker_credential_key(&node_name);
        let credential_revision = authenticated.as_ref().map(|(_, _, _, revision)| *revision);
        let credential_fence = CommitFence {
            guard: credential_revision.map(|rv| RevisionGuard { key: credential_key.clone(), rv }),
            ..Default::default()
        };
        anyhow::ensure!(credential_revision.is_none_or(|revision| api.store().resource_version_of(&credential_key) == Some(revision)),
            "Node credential changed before registration");
        if api.integrations().enable_csi && !features.iter().any(|feature| feature == super::csi::FEATURE)
            && api.get_object(crate::kube::controllers::csi::GROUP, "csinodes", "", &node_name).is_some()
        {
            super::csi::server::update_node(&api, &node_name, authenticated.as_ref().map(|(_, uid, _, _)| uid.as_str()), &[], &credential_fence)?;
        }
        // A confirmation belongs to the connection that installed the rules.
        // Ignore any applied state supplied as part of a Node registration.
        let source_session = bundled_routes.then(|| host_source_session(&node)).flatten();
        if let Some(annotations) = node["metadata"]["annotations"].as_object_mut() {
            annotations.remove(ANNOTATION_HOST_SOURCES_APPLIED);
            annotations.remove(microvm_shared::NODE_GROUPS);
        }
        // Publish the negotiated capability with the fenced registration.
        // An older agent can replace a newer one on the same Node.
        node["status"]["features"] = json!({
            "supplementalGroupsPolicy": features.iter().any(|f| f == super::protocol::SUPPLEMENTAL_GROUPS_POLICY_FEATURE),
        });
        if bundled_routes && features.iter().any(|f| f == super::WIREGUARD_PSK_FEATURE) {
            node["metadata"]["annotations"][ANNOTATION_PSK] = json!("true");
        } else if let Some(annotations) = node["metadata"]["annotations"].as_object_mut() {
            annotations.remove(ANNOTATION_PSK);
        }
        let guarded_runtime = features.iter().any(|feature| feature == netpol::REQUIRED_GUARD_FEATURE)
            && features.iter().any(|feature| feature == netpol::GUARD_FEATURE)
            && expected == super::DEFAULT_NETWORK_PROFILE
            && !api.network_dual_stack();
        node["metadata"]["annotations"][crate::kube::podsecurity::NODE_GUARD] = json!(guarded_runtime.to_string());
        let isolated_runtime = guarded_runtime && service_dataplane.is_builtin()
            && features.iter().any(|feature| feature == netpol::ISOLATION_FEATURE);
        node["metadata"]["annotations"][crate::kube::isolation::NODE_READY] = json!(isolated_runtime.to_string());
        let dra_enabled = api.integrations().enable_dra && features.iter().any(|feature| feature == super::dra::FEATURE);
        let capabilities = json!({
            "csi": api.integrations().enable_csi && features.iter().any(|f| f == super::csi::FEATURE),
            "dra": dra_enabled,
            "devicePlugins": features.iter().any(|f| f == super::device_plugin::FEATURE),
        });
        node["metadata"]["annotations"]["litek8s.dev/plugin-capabilities"] = json!(capabilities.to_string());
        if api.integrations().enable_dra {
            node["metadata"]["annotations"][crate::kube::controllers::dra::NODE_ENABLED] = json!(if dra_enabled { "true" } else { "false" });
        }
        if expected == super::kube_router::PROFILE {
            let mut initial = node.clone();
            set_runtime_unready(&mut initial["status"]);
            register_node(&api, &initial, authenticated.as_ref().map(|(_, uid, _, _)| uid.as_str()), &credential_fence)?;
        } else {
            register_node(&api, &node, authenticated.as_ref().map(|(_, uid, _, _)| uid.as_str()), &credential_fence)?;
        }
        // The initial Pod inventory authorizes force-deleting orphans. Fence
        // its reads before publishing the session or starting the feed.
        api.confirm_worker_reads().await?;
        // Readiness recovery needs the announced status. Keep only the initial
        // extended resource names separate as device reports mutate that status.
        let mut status = node.get_mut("status").map(Value::take).unwrap_or_else(|| json!({}));
        drop(node);
        let initial_capacity: HashSet<_> = status.get("capacity").and_then(Value::as_object).into_iter()
            .flat_map(|capacity| capacity.keys()).filter(|name| device_plugin::valid_resource(name)).cloned().collect();
        let trusted_ip = authenticated.as_ref().and_then(|(_, _, peer, _)| *peer).map(|ip| ip.to_canonical()).filter(|ip| !ip.is_loopback());
        let local = authenticated.is_none();
        let node_uid = authenticated.map(|(_, uid, _, _)| uid).or_else(|| {
            api.get_object("", "nodes", "", &node_name).map(|node| util::uid(&node).to_owned())
        }).context("Node disappeared during agent registration")?;
        if !microvm_health {
            record_shared_reservations(&api, &node_name, &node_uid, &Default::default(), &credential_fence);
            withdraw_microvm_eligibility(&api, &node_name, &node_uid, &credential_fence);
        }
        let mut changes = api.store().subscribe(None).map_err(|err| anyhow::anyhow!("Node change feed: {err:?}"))?.live;
        let authorized = || {
            current_node(&api, &node_name, &node_uid).is_some()
                && credential_revision.is_none_or(|revision| api.store().resource_version_of(&credential_key) == Some(revision))
        };
        anyhow::ensure!(authorized(), "Node credential changed during agent registration");
        renew_agent_lease(&api, &node_name, &node_uid, &credential_fence);

        let (tx, rx) = mpsc::channel::<Frame>(1024);
        let cancels = Arc::new(PendingCancels::default());
        let streams: Arc<Mutex<HashMap<u32, mpsc::Sender<StreamEvent>>>> = Arc::default();
        let conn_id = hub.next_conn.fetch_add(1, Ordering::Relaxed);
        let (replaced, replacement) = tokio::sync::oneshot::channel();
        if let Some(old) = hub.nodes.lock().unwrap().insert(
            node_name.clone(),
            NodeConn { id: conn_id, features: features.clone(), tx: tx.clone(), cancels: Arc::downgrade(&cancels), replaced, streams: streams.clone() },
        ) {
            let _ = old.replaced.send(());
        }
        eprintln!("apiserver: node {node_name} connected");

        let mut writer_task = tokio::spawn(write_frames(writer, rx, cancels));
        let service_snapshot = !service_dataplane.is_builtin()
            && features.iter().any(|f| f == super::protocol::SERVICE_SNAPSHOT_BATCHES_FEATURE);
        let dns_ip = api.cluster_dns.get().copied();
        let resource_reports = features.iter().any(|f| f == super::pressure::FEATURE);
        let device_plugin_reports = features.iter().any(|f| f == device_plugin::FEATURE);
        let _ = tx
            .send(Frame::Control(Message::Welcome {
                node: node_name.clone(),
                api_host,
                api_port,
                service_dataplane,
                cluster_dns: dns_ip.is_some(),
                cluster_dns_ip: dns_ip.filter(|ip| !ip.is_unspecified() && !ip.is_loopback()),
                obs: api.obs.get().filter(|_| features.iter().any(|f| f == "metrics")).map(|o| o.settings()),
                overlay_status: bundled_routes && overlay_feature,
                host_source_ack: source_session.is_some(),
                network_policy: features.iter().any(|f| f == netpol::FEATURE),
                pod_events: features.iter().any(|f| f == super::protocol::POD_EVENTS_FEATURE),
                csi_enabled: api.integrations().enable_csi && features.iter().any(|f| f == super::csi::FEATURE),
                csi_empty_repair: api.integrations().enable_csi,
                service_snapshot,
                device_plugin_reports,
                resource_reports,
                loadbalancer_owner: Some(api.integrations().loadbalancer_owner),
                dra_enabled,
                dra_driver_reports: dra_enabled,
            }))
            .await;
        let policies = features.iter().any(|f| f == netpol::FEATURE);
        let guards = features.iter().any(|f| f == netpol::GUARD_FEATURE);
        let csi = api.integrations().enable_csi && features.iter().any(|f| f == super::csi::FEATURE);
        let volume_reclaim = features.iter().any(|f| f == super::protocol::VOLUME_RECLAIM_FEATURE);
        let snapshot_frame_limit = service_snapshot.then_some(super::protocol::MAX_FRAME);
        let feed_task = tokio::spawn(feed_pods(
            api.clone(), node_name.clone(), tx.clone(), policies.then_some(guards), volume_reclaim, snapshot_frame_limit, csi, guarded_runtime, isolated_runtime,
        ));

        let mut devices = Resources::new();
        // This connection's metric series ids → the store's.
        let mut metric_ids: HashMap<u32, Option<u32>> = HashMap::new();
        // Keep the empty-inventory assertion scoped to its authenticated
        // session. Never infer it from the absence of a report.
        let empty_csi = std::sync::atomic::AtomicBool::new(false);
        let retry_empty = Notify::new();
        let messages = async {
            let mut access_reviews = tokio::task::JoinSet::new();
            let mut inventory = slices::Inventory::default();
            loop {
                let frame = match tokio::time::timeout(AGENT_SILENCE, read_frame(&mut reader)).await {
                    Ok(frame) => frame?,
                    Err(_) => bail!("no heartbeat from node {node_name} for {}s", AGENT_SILENCE.as_secs()),
                };
                let Some(frame) = frame else { break };
                if matches!(&frame, Frame::Control(Message::Get { .. } | Message::Heartbeat
                    | Message::RuntimeHeartbeat { .. } | Message::Metrics { .. } | Message::DraDrivers { .. }))
                {
                    api.confirm_worker_reads().await?;
                }
                if !hub.nodes.lock().unwrap().get(&node_name).is_some_and(|connection| connection.id == conn_id)
                    || !authorized()
                {
                    api.audit_agent_denial(&node_name, "stale-session");
                    bail!("agent Node identity has changed");
                }
                if matches!(&frame, Frame::Control(Message::Heartbeat | Message::RuntimeHeartbeat { .. })) {
                    inventory.expire(&api, &node_name, &node_uid, &credential_fence, tokio::time::Instant::now());
                }
                match frame {
                    Frame::Control(Message::DraDrivers { drivers }) if dra_enabled => {
                        inventory.observe(&api, &node_name, &node_uid, drivers, tokio::time::Instant::now())?;
                    }
                    Frame::Control(Message::NodeResources { report }) if resource_reports => {
                        for attempt in 0..5 {
                            let Some(current) = current_node(&api, &node_name, &node_uid) else { break };
                            let mut next = current["status"].clone();
                            report.apply(&mut next);
                            match write_node_status(&api, current, next, &credential_fence) {
                                Err(e) if e.is_conflict() && attempt < 4 => continue,
                                Err(e) => bail!("node resources for {node_name}: {e}"),
                                Ok(()) => { report.apply(&mut status); break }
                            }
                        }
                    }
                    Frame::Control(Message::DevicePluginResources { resources }) if device_plugin_reports => {
                        if hub.nodes.lock().unwrap().get(&node_name).is_some_and(|c| c.id == conn_id) {
                            let resources = resources.into_iter().filter(|(name, r)| {
                                device_plugin::valid_resource(name) && r.allocatable <= r.capacity
                                    && !initial_capacity.contains(name)
                            }).collect();
                            write_device_resources(&api, &node_name, &node_uid, &devices, &resources, &credential_fence)?;
                            set_device_resources(&mut status, &devices, &resources);
                            devices = resources;
                        }
                    }
                    Frame::Control(Message::Heartbeat) => {
                        renew_agent_lease(&api, &node_name, &node_uid, &credential_fence);
                        if ensure_ready(&api, &node_name, &node_uid, &status, &credential_fence) {
                            let _ = tx.send(Frame::Control(Message::Resync)).await;
                        }
                        let _ = tx.send(Frame::Control(Message::HeartbeatAck)).await;
                    }
                    Frame::Control(Message::RuntimeHeartbeat { ready, microvm_ready, shared_reservations }) => {
                        renew_agent_lease(&api, &node_name, &node_uid, &credential_fence);
                        if microvm_health && let Some(groups) = shared_reservations {
                            record_shared_reservations(&api, &node_name, &node_uid, &groups, &credential_fence);
                        }
                        if microvm_health && microvm_ready == Some(false) {
                            withdraw_microvm_eligibility(&api, &node_name, &node_uid, &credential_fence);
                        }
                        if ready && ensure_ready(&api, &node_name, &node_uid, &status, &credential_fence) {
                            let _ = tx.send(Frame::Control(Message::Resync)).await;
                        } else if !ready {
                            mark_runtime_unready(&api, &node_name, &node_uid, &credential_fence);
                        }
                        let _ = tx.send(Frame::Control(Message::HeartbeatAck)).await;
                    }
                    Frame::Control(Message::Metrics { ts, series, values, retired }) => {
                        if let Some(obs) = api.obs.get() {
                            ingest_metrics(obs, &node_name, &mut metric_ids, ts, series, values, &retired);
                        }
                    }
                    Frame::Control(Message::OverlayStatus { peers }) => {
                        if bundled_routes {
                            overlay_report(&api, &node_name, &node_uid, &peers, &credential_fence);
                        }
                    }
                    Frame::Control(Message::HostSourcesApplied { sources }) => {
                        if let Some(session) = source_session {
                            record_host_sources(&api, &node_name, session, &sources, &credential_fence);
                        }
                    }

                    Frame::Control(Message::PodEvent { namespace, name, uid, event_type, reason, message })
                        if features.iter().any(|feature| feature == super::protocol::POD_EVENTS_FEATURE) =>
                    {
                        // Only for a pod this node runs, and the same instance.
                        if let Some(pod) = api.get_object("", "pods", &namespace, &name).filter(|p| util::uid(p) == uid && util::s(p, "/spec/nodeName") == node_name) {
                            let event_type = if event_type == "Warning" { "Warning" } else { "Normal" };
                            if reason.len() <= 128 && message.len() <= 1024 {
                                if let Some(mut fence) = session_fence(&api, &node_name, Some(&node_uid), &credential_fence) {
                                    if fence.guard.is_some() && let Some(rv) = crate::kube::store::resource_version(&pod) {
                                        let key = crate::kube::store::ObjectKey::new("", "pods", &namespace, &name);
                                        fence.guards.push(RevisionGuard { key, rv });
                                    }
                                    util::record_event_counted_fenced(&api, &pod, event_type, &reason, &message, "kubelet", &fence);
                                }
                            } else {
                                api.audit_agent_denial(&node_name, "pod-event-size");
                            }
                        } else {
                            api.audit_agent_denial(&node_name, "pod-event-assignment");
                        }
                    }
                    Frame::Control(Message::Get { id, resource, namespace, name, pod: None })
                        if namespace.is_empty() && resource == "kubelet-access-review" =>
                    {
                        while access_reviews.try_join_next().is_some() {}
                        if access_reviews.len() >= 4 {
                            let _ = tx.try_send(kubelet_review_result(id, 429));
                            continue;
                        }
                        let api = api.clone();
                        let tx = tx.clone();
                        let node_name = node_name.clone();
                        let node_uid = node_uid.clone();
                        let credential = credential_fence.guard.clone();
                        access_reviews.spawn(async move {
                            let code = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                                let Ok(review) = serde_json::from_str::<Value>(&name) else { return 401 };
                                // Older agents only reviewed GET requests.
                                let method = review.get("method").map_or("GET", |v| v.as_str().unwrap_or_default());
                                api.check_kubelet_access(&node_name, util::s(&review, "/token"), util::s(&review, "/path"), method).await
                            }).await.unwrap_or(503);
                            if credential_is_current(&api, credential.as_ref()) && current_node(&api, &node_name, &node_uid).is_some() {
                                let _ = tx.send(kubelet_review_result(id, code)).await;
                            }
                        });
                    }
                    Frame::Control(Message::Get { id, resource, namespace, name, pod: None })
                        if namespace.is_empty() && resource == "kubelet-serving-identity" && name == node_name =>
                    {
                        let object = current_node(&api, &node_name, &node_uid).and_then(|current| {
                            let ips = kubelet_certificate_ips(&current, local, trusted_ip);
                            api.kubelet_ca().and_then(|ca| ca.issue_kubelet(&node_name, &ips)).ok()
                                .map(|(cert, key)| json!({"certificate": cert, "key": key}))
                        });
                        let object = object.filter(|_| authorized());
                        let _ = tx.send(Frame::Control(Message::GetResult { id, object })).await;
                    }
                    Frame::Control(Message::CsiNode { drivers }) if api.integrations().enable_csi => {
                        empty_csi.store(drivers.is_empty(), Ordering::Relaxed);
                        if let Err(error) = super::csi::server::update_node(&api, &node_name, Some(&node_uid), &drivers, &credential_fence) {
                            if drivers.is_empty() { retry_empty.notify_one(); }
                            api.audit_agent_denial(&node_name, "csi-registration");
                            eprintln!("apiserver: CSI registration on {node_name}: {error}");
                        }
                    }
                    Frame::Control(msg) => handle_message(&api, &node_name, Some(&node_uid), &tx, &streams, local_backing, msg, &credential_fence).await,
                    Frame::Data { stream, channel, bytes } => {
                        let sender = streams.lock().unwrap().get(&stream).cloned();
                        if let Some(sender) = sender {
                            let _ = sender.send(StreamEvent::Data { channel, bytes }).await;
                        } else {
                            api.audit_agent_denial(&node_name, "unknown-stream");
                        }
                    }
                    // The agent's output ended; StreamDone follows.
                    Frame::CloseInput { .. } => {}
                }
            }
            Ok::<_, anyhow::Error>(())
        };
        let node_changed = async {
            let mut retry = None;
            loop {
                let repair = tokio::select! {
                    event = changes.recv() => match event {
                        Ok(event) if event.key.name == node_name && event.key.group == crate::kube::controllers::csi::GROUP
                            && event.key.resource == "csinodes" => true,
                        Ok(event) if event.key == credential_key => false,
                        Ok(event) if event.key.group.is_empty() && event.key.resource == "nodes" && event.key.name == node_name => {
                            super::csi::server::has_owned_topology(&event.object)
                        }
                        Ok(_) => continue,
                        Err(RecvError::Lagged(_)) => true,
                        Err(RecvError::Closed) => break,
                    },
                    _ = retry_empty.notified() => {
                        retry = Some(tokio::time::Instant::now() + std::time::Duration::from_secs(5));
                        continue;
                    }
                    _ = async { tokio::time::sleep_until(retry.unwrap()).await }, if retry.is_some() => {
                        retry = None;
                        true
                    }
                };
                if !authorized() { break; }
                if repair && empty_csi.load(Ordering::Relaxed) {
                    if !hub.nodes.lock().unwrap().get(&node_name).is_some_and(|c| c.id == conn_id) { break; }
                    if let Err(error) = super::csi::server::update_node(&api, &node_name, Some(&node_uid), &[], &credential_fence) {
                        tracing::warn!(%error, %node_name, "retrying empty CSI inventory repair");
                        retry = Some(tokio::time::Instant::now() + std::time::Duration::from_secs(5));
                    }
                }
            }
        };
        let result = tokio::select! {
            biased;
            _ = replacement => Ok(()),
            _ = lost_writer() => Ok(()),
            _ = node_changed => Ok(()),
            result = &mut writer_task => result.context("agent writer task").and_then(|result| result),
            result = messages => result,
        };

        feed_task.abort();
        writer_task.abort();
        let removed = {
            let mut nodes = hub.nodes.lock().unwrap();
            if nodes.get(&node_name).is_some_and(|c| c.id == conn_id) {
                nodes.remove(&node_name);
                true
            } else {
                false
            }
        };
        if removed && let Some(session) = source_session {
            record_host_sources(&api, &node_name, session, &BTreeMap::new(), &Default::default());
        }
        streams.lock().unwrap().clear();
        if removed && let Some(obs) = api.obs.get() {
            obs.node_gone(&node_name);
        }
        eprintln!("apiserver: node {node_name} disconnected");
        result
    }
}

fn ingest_metrics(
    obs: &Obs, node: &str, metric_ids: &mut HashMap<u32, Option<u32>>,
    ts: i64, series: Vec<(u32, Labels)>, values: Vec<(u32, f64)>, retired: &[u32],
) {
    // Resolve this batch first, even if an agent also retires an ID it just used.
    obs.ingest_node(node, ts, series, values, metric_ids);
    Obs::retire_node_ids(metric_ids, retired);
}

fn kubelet_review_result(id: u64, code: u16) -> Frame {
    Frame::Control(Message::GetResult { id, object: Some(json!({"code": code})) })
}

/// Local registrations come from the in-process agent. Remote workers can
/// add only the authenticated connection's address, if advertised as a Node IP.
fn kubelet_certificate_ips(node: &Value, local: bool, peer: Option<std::net::IpAddr>) -> Vec<std::net::IpAddr> {
    node.pointer("/status/addresses").and_then(Value::as_array).into_iter().flatten()
        .filter(|address| matches!(util::s(address, "/type"), "InternalIP" | "ExternalIP"))
        .filter_map(|address| util::s(address, "/address").parse::<std::net::IpAddr>().ok().map(|ip| ip.to_canonical()))
        .filter(|address| !address.is_unspecified() && (local || Some(*address) == peer))
        .collect()
}

fn credential_is_current(api: &ApiState, credential: Option<&RevisionGuard>) -> bool {
    credential.is_none_or(|guard| api.store().resource_version_of(&guard.key) == Some(guard.rv))
}

fn session_fence(api: &ApiState, node: &str, uid: Option<&str>, credential: &CommitFence) -> Option<CommitFence> {
    if !credential_is_current(api, credential.guard.as_ref()) {
        return None;
    }
    let mut fence = credential.clone();
    if let Some(uid) = uid {
        let node_object = current_node(api, node, uid)?;
        if fence.guard.is_some() {
            let rv = crate::kube::store::resource_version(&node_object)?;
            let key = crate::kube::store::ObjectKey::new("", "nodes", "", node);
            fence.guards.push(RevisionGuard { key, rv });
        }
    }
    Some(fence)
}

fn current_node(api: &ApiState, name: &str, uid: &str) -> Option<Value> {
    api.get_object("", "nodes", "", name).filter(|node| util::uid(node) == uid && !util::is_deleting(node))
}

/// Keep the reservation visible to every scheduler until guest teardown
/// completes, including when no Pod references the group during a rollout.
fn record_shared_reservations(api: &ApiState, name: &str, uid: &str, groups: &microvm_shared::Reservations, credential: &CommitFence) {
    if !microvm_shared::valid_reservations(groups) {
        eprintln!("apiserver: invalid shared microVM reservations from node {name}");
        return;
    }
    let key = microvm_shared::NODE_GROUPS;
    let value = (!groups.is_empty()).then(|| serde_json::to_string(groups).unwrap());
    for _ in 0..3 {
        let Some(mut node) = current_node(api, name, uid) else { return };
        if node["metadata"]["annotations"][key].as_str() == value.as_deref() {
            return;
        }
        if let Some(value) = &value {
            node["metadata"]["annotations"][key] = json!(value);
        } else if let Some(annotations) = node["metadata"]["annotations"].as_object_mut() {
            annotations.remove(key);
        }
        let Some(fence) = session_fence(api, name, Some(uid), credential) else { return };
        match api.update_object_fenced("", "nodes", node, fence) {
            Ok(_) => return,
            Err(error) if error.is_conflict() => continue,
            Err(error) => return eprintln!("apiserver: cannot record shared microVM reservations on {name}: {error}"),
        }
    }
}

fn withdraw_microvm_eligibility(api: &ApiState, name: &str, uid: &str, credential: &CommitFence) {
    for _ in 0..3 {
        let Some(mut node) = current_node(api, name, uid) else { return };
        let Some(labels) = node.pointer_mut("/metadata/labels").and_then(Value::as_object_mut) else { return };
        if labels.remove(super::MICROVM_NODE_LABEL).is_none() {
            return;
        }
        let Some(fence) = session_fence(api, name, Some(uid), credential) else { return };
        match api.update_object_fenced("", "nodes", node, fence) {
            Ok(_) => return,
            Err(error) if error.is_conflict() => continue,
            Err(error) => {
                eprintln!("apiserver: cannot withdraw microVM eligibility for node {name}: {error}");
                return;
            }
        }
    }
}

fn restrict_hello(node: &mut Value) {
    use crate::kube::{join::PROVIDED_NODE_IP, netpol::NODE_ADDRESSES};
    if let Some(labels) = node.pointer_mut("/metadata/labels").and_then(Value::as_object_mut) {
        labels.retain(|key, value| value.is_string() && matches!(key.as_str(),
            "kubernetes.io/os" | "kubernetes.io/arch" | "beta.kubernetes.io/os" | "beta.kubernetes.io/arch"));
    }
    if let Some(annotations) = node.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut) {
        annotations.retain(|key, value| value.is_string() && matches!(key.as_str(),
            ANNOTATION_PUBLIC_KEY | ANNOTATION_ENDPOINT | ANNOTATION_HOST_SOURCE | ANNOTATION_HOST_SOURCE_SESSION
            | super::ANNOTATION_NETWORK_PROFILE | super::ANNOTATION_SERVICE_DATAPLANE | NODE_ADDRESSES | PROVIDED_NODE_IP | "litek8s.dev/plugin-policy"));
    }
    if let Some(spec) = node.get_mut("spec") {
        *spec = json!({});
    }
    if let Some(status) = node.get_mut("status") {
        if let Some(fields) = status.as_object_mut() {
            fields.retain(|key, _| matches!(key.as_str(),
                "addresses" | "capacity" | "allocatable" | "conditions" | "daemonEndpoints" | "nodeInfo"));
            if let Some(conditions) = fields.get_mut("conditions").and_then(Value::as_array_mut) {
                conditions.retain(|c| matches!(util::s(c, "/type"),
                    "Ready" | "MemoryPressure" | "DiskPressure" | "PIDPressure"));
            }
        } else {
            *status = json!({});
        }
    }
}

/// Create or refresh the Node an agent describes. Retry against the latest
/// object if a controller writes between the read and either update.
fn register_node(api: &ApiState, node: &Value, expected_uid: Option<&str>, fence: &CommitFence) -> Result<(), ApiError> {
    let name = util::name(node);
    let external_cloud = api.integrations().cloud_provider == CloudProvider::External;
    let mut node = node.clone();
    let provided_ip = node.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut)
        .and_then(|annotations| annotations.remove(crate::kube::join::PROVIDED_NODE_IP));
    let provided_ip = provided_ip.as_ref().and_then(Value::as_str)
        .filter(|address| crate::kube::join::valid_provided_node_ip_annotation(address));
    if external_cloud && let Some(labels) = node.pointer_mut("/metadata/labels").and_then(Value::as_object_mut) {
        labels.retain(|key, _| {
            !matches!(key.as_str(), "node.kubernetes.io/instance-type" | "beta.kubernetes.io/instance-type")
                && !key.starts_with("topology.kubernetes.io/")
                && !key.starts_with("failure-domain.beta.kubernetes.io/")
        });
    }
    let mut retries = 7;
    loop {
        match refresh_node(api, &name, &node, external_cloud, provided_ip, expected_uid, fence) {
            Err(e) if retries > 0 && (e.is_conflict() || e.is_already_exists() || e.is_not_found()) => retries -= 1,
            result => return result,
        }
    }
}

fn refresh_node(api: &ApiState, name: &str, node: &Value, external_cloud: bool, provided_ip: Option<&str>, expected_uid: Option<&str>, fence: &CommitFence) -> Result<(), ApiError> {
    let existing = api.get_object("", "nodes", "", name);
    if let Some(uid) = expected_uid
        && !existing.as_ref().is_some_and(|node| util::uid(node) == uid && !util::is_deleting(node))
    {
        return Err(ApiError::new(hyper::StatusCode::FORBIDDEN, "Forbidden", "Node identity has changed"));
    }
    let current = match existing {
        Some(existing) => {
            let mut updated = existing.clone();
            for field in ["labels", "annotations"] {
                if let Some(values) = node.pointer(&format!("/metadata/{field}")).and_then(Value::as_object) {
                    if !updated["metadata"].get(field).is_some_and(Value::is_object) {
                        updated["metadata"][field] = json!({});
                    }
                    for (k, v) in values {
                        let agent_annotation = field == "annotations" && k.starts_with("litek8s.dev/");
                        let agent_label = field == "labels"
                            && matches!(k.as_str(), "kubernetes.io/arch" | "kubernetes.io/os" | "beta.kubernetes.io/arch" | "beta.kubernetes.io/os");
                        if !external_cloud || agent_annotation || agent_label || updated["metadata"][field].get(k).is_none() {
                            updated["metadata"][field][k] = v.clone();
                        }
                    }
                }
            }
            if api.node_integrations.service_dataplane.is_builtin()
                && let Some(annotations) = updated.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut)
            {
                annotations.remove(super::ANNOTATION_SERVICE_DATAPLANE);
            }
            // The current agent announces this capability on every connection.
            if let Some(annotations) = updated["metadata"]["annotations"].as_object_mut() {
                if node["metadata"]["annotations"].get(ANNOTATION_HOST_SOURCE).is_none() {
                    annotations.remove(ANNOTATION_HOST_SOURCE);
                }
                if node["metadata"]["annotations"].get(ANNOTATION_PSK).is_none() {
                    annotations.remove(ANNOTATION_PSK);
                }
                if host_source_session(node).is_none() {
                    annotations.remove(ANNOTATION_HOST_SOURCE_SESSION);
                }
                annotations.remove(ANNOTATION_HOST_SOURCES_APPLIED);
            }
            if !api.integrations().pod_routes_owner.is_bundled()
                && let Some(annotations) = updated.pointer_mut("/metadata/annotations").and_then(Value::as_object_mut)
            {
                for key in [ANNOTATION_PUBLIC_KEY, ANNOTATION_ENDPOINT, relay::ANNOTATION_PEERS, relay::ANNOTATION_ROUTES, ANNOTATION_HOST_SOURCE, ANNOTATION_HOST_SOURCE_SESSION] {
                    annotations.remove(key);
                }
            }
            // A node's pod CIDR is the one it joined with.
            if util::s(&updated, "/spec/podCIDR").is_empty() && let Some(cidr) = node.pointer("/spec/podCIDR") {
                updated["spec"]["podCIDR"] = cidr.clone();
                updated["spec"]["podCIDRs"] = node.pointer("/spec/podCIDRs").cloned().unwrap_or_else(|| json!([cidr]));
            }
            if external_cloud && crate::kube::join::cloud_uninitialized(&updated) {
                crate::kube::join::advertise_provided_node_ip(&mut updated, provided_ip);
            }
            if updated != existing {
                api.update_object_fenced("", "nodes", updated, fence.clone())?
            } else {
                existing
            }
        }
        None => crate::kube::join::create_agent_node(api, node.clone(), provided_ip, Default::default())?,
    };
    let status = node.get("status").cloned().unwrap_or_else(|| json!({}));
    let status = node_status(api, &current, status);
    let mut updated = current;
    updated["status"] = status;
    api.update_status_guarded("", "nodes", updated, fence.clone()).map(|_| ())
}

fn node_status(api: &ApiState, current: &Value, mut announced: Value) -> Value {
    let external_cloud = api.integrations().cloud_provider == CloudProvider::External;
    if !external_cloud && api.integrations().pod_routes_owner.is_bundled() {
        return announced;
    }
    let Some(fields) = announced.as_object_mut() else { return current["status"].clone() };
    if external_cloud && current["status"]["addresses"].as_array().is_some_and(|addresses| !addresses.is_empty()) {
        fields.insert("addresses".into(), current["status"]["addresses"].clone());
    }
    if let Some(previous) = current["status"].as_object() {
        for (field, value) in previous {
            fields.entry(field).or_insert_with(|| value.clone());
        }
    }
    if let (Some(conditions), Some(previous)) = (fields.get_mut("conditions").and_then(Value::as_array_mut), current["status"]["conditions"].as_array()) {
        for condition in previous {
            if !conditions.iter().any(|new| new["type"] == condition["type"]) {
                conditions.push(condition.clone());
            }
        }
    }
    announced
}

fn write_device_resources(api: &ApiState, node: &str, uid: &str, previous: &Resources, resources: &Resources, fence: &CommitFence) -> Result<()> {
    for attempt in 0..5 {
        let Some(current) = current_node(api, node, uid) else { return Ok(()) };
        let mut status = current["status"].clone();
        set_device_resources(&mut status, previous, resources);
        match write_node_status(api, current, status, fence) {
            Err(err) if err.is_conflict() && attempt < 4 => continue,
            result => return result.map_err(|err| anyhow::anyhow!("device plugin resources for {node}: {err}")),
        }
    }
    unreachable!()
}

fn set_device_resources(status: &mut Value, previous: &Resources, resources: &Resources) {
    for field in ["capacity", "allocatable"] {
        if !resources.is_empty() && !status.get(field).is_some_and(Value::is_object) {
            status[field] = json!({});
        }
        if let Some(values) = status.get_mut(field).and_then(Value::as_object_mut) {
            for name in previous.keys().filter(|name| !resources.contains_key(*name)) {
                values.remove(name);
            }
        }
    }
    for (name, count) in resources {
        status["capacity"][name] = json!(count.capacity.to_string());
        status["allocatable"][name] = json!(count.allocatable.to_string());
    }
}

fn micro_time() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
}

/// Renew (or create) the node's Lease, as the kubelet does. The server's
/// clock stamps it, so nodes with skewed clocks are judged fairly.
fn renew_agent_lease(api: &ApiState, node: &str, uid: &str, credential: &CommitFence) {
    for _ in 0..3 {
        let Some(fence) = session_fence(api, node, Some(uid), credential) else { return };
        let owners = json!([{"apiVersion": "v1", "kind": "Node", "name": node, "uid": uid}]);
        let now = micro_time();
        let result = match api.get_object("coordination.k8s.io", "leases", "kube-node-lease", node) {
            Some(mut lease) => {
                lease["metadata"]["ownerReferences"] = owners;
                lease["spec"]["renewTime"] = json!(now);
                lease["spec"]["holderIdentity"] = json!(node);
                if let Some(cluster) = api.ha() {
                    lease["metadata"]["annotations"][super::super::server::NODE_SERVER_ANNOTATION] = json!(cluster.name);
                }
                api.update_object_fenced("coordination.k8s.io", "leases", lease, fence).map(|_| ())
            }
            None => {
                let mut lease = json!({
                    "apiVersion": "coordination.k8s.io/v1",
                    "kind": "Lease",
                    "metadata": {"name": node, "namespace": "kube-node-lease", "ownerReferences": owners},
                    "spec": {"holderIdentity": node, "leaseDurationSeconds": LEASE_DURATION_SECS, "renewTime": now, "acquireTime": now},
                });
                if let Some(cluster) = api.ha() {
                    lease["metadata"]["annotations"][super::super::server::NODE_SERVER_ANNOTATION] = json!(cluster.name);
                }
                api.create_object_fenced("coordination.k8s.io", "leases", Some("kube-node-lease"), lease, None, fence).map(|_| ())
            }
        };
        match result {
            Err(e) if e.is_conflict() || e.is_already_exists() => continue,
            Err(e) => return eprintln!("apiserver: lease of node {node}: {e}"),
            Ok(()) => return,
        }
    }
}

/// A node that heartbeats is Ready: when the lifecycle controller had
/// marked it otherwise (its Lease expired while the connection stayed up,
/// e.g. the node slept), post the status it announced again. Returns
/// whether it did, so the agent re-reports its pods.
fn ensure_ready(api: &ApiState, node: &str, uid: &str, announced: &Value, fence: &CommitFence) -> bool {
    let Some(current) = current_node(api, node, uid) else { return false };
    let recovering = !util::condition_true(&current, "Ready");
    let mut next = recovering.then(|| {
        let mut status = announced.clone();
        let now = util::rfc3339(util::now());
        for c in status.get_mut("conditions").and_then(Value::as_array_mut).into_iter().flatten() {
            c["lastHeartbeatTime"] = json!(now);
            c["lastTransitionTime"] = json!(now);
        }
        node_status(api, &current, status)
    });

    reconcile_manual_capacity(&current["status"], announced, &mut next);
    let Some(status) = next else { return false };
    write_node_status(api, current, status, fence).is_ok() && recovering
}

fn reconcile_manual_capacity(live: &Value, announced: &Value, next: &mut Option<Value>) {
    // Administrators advertise scalar resources through capacity alone.
    // Keep them out of the session snapshot so removal takes effect, and
    // never replace the agent's own (possibly lower) healthy device count.
    let recovering = next.is_some();
    let target = next.as_ref().unwrap_or(live);
    if !target.is_object() || ["capacity", "allocatable"].iter().any(|key| !target[*key].is_null() && !target[*key].is_object()) {
        return;
    }
    let manual = |name: &str| announced["capacity"].get(name).is_none()
        && announced["allocatable"].get(name).is_none() && device_plugin::valid_resource(name);
    let valid = |count: &Value| crate::kube::quantity::nonnegative_nano_value(count).is_some_and(|n| n % 1_000_000_000 == 0);
    for (name, count) in live["capacity"].as_object().into_iter().flatten() {
        if manual(name) && (recovering || live["allocatable"].get(name) != Some(count)) && valid(count) {
            let status = next.get_or_insert_with(|| live.clone());
            if recovering {
                status["capacity"][name] = count.clone();
            }
            status["allocatable"][name] = count.clone();
        }
    }
    for (name, _) in live["allocatable"].as_object().into_iter().flatten() {
        if manual(name) && !live["capacity"].get(name).is_some_and(valid)
            && let Some(values) = next.get_or_insert_with(|| live.clone())["allocatable"].as_object_mut()
        {
            values.remove(name);
        }
    }
}

fn mark_runtime_unready(api: &ApiState, node: &str, uid: &str, fence: &CommitFence) {
    let Some(current) = current_node(api, node, uid) else { return };
    let mut status = current["status"].clone();
    if set_runtime_unready(&mut status) {
        let _ = write_node_status(api, current, status, fence);
    }
}

fn write_node_status(api: &ApiState, mut node: Value, status: Value, fence: &CommitFence) -> Result<(), ApiError> {
    node["status"] = status;
    api.update_status_guarded("", "nodes", node, fence.clone()).map(|_| ())
}

fn set_runtime_unready(status: &mut Value) -> bool {
    let Some(ready) = status["conditions"].as_array_mut().and_then(|conditions| conditions.iter_mut().find(|condition| condition["type"] == "Ready")) else { return false };
    if ready["status"] == "False" && ready["reason"] == "RuntimeNotReady" {
        return false;
    }
    let now = util::rfc3339(util::now());
    *ready = json!({
        "type": "Ready", "status": "False", "reason": "RuntimeNotReady",
        "message": "The selected runtime or Pod network is unavailable",
        "lastHeartbeatTime": now, "lastTransitionTime": now,
    });
    true
}

fn peer_node_ips(node: &Value) -> Vec<Ipv4Addr> {
    let mut internal = BTreeSet::new();
    let mut external = BTreeSet::new();
    for address in node.pointer("/status/addresses").and_then(Value::as_array).into_iter().flatten() {
        let Ok(ip) = util::s(address, "/address").parse::<Ipv4Addr>() else { continue };
        match util::s(address, "/type") {
            "InternalIP" => {
                internal.insert(ip);
            }
            "ExternalIP" => {
                external.insert(ip);
            }
            _ => {}
        }
    }
    external.retain(|ip| !internal.contains(ip));
    internal.into_iter().chain(external).collect()
}

#[derive(PartialEq, Eq)]
struct PeerSnapshot {
    overlay: Vec<NodePeer>,
    relay: bool,
    node_port_ips: Vec<Ipv4Addr>,
}

impl PeerSnapshot {
    fn message(&self, service_sync: bool) -> Message {
        Message::Peers {
            peers: self.overlay.clone(),
            relay: self.relay,
            node_port_ips: self.node_port_ips.clone(),
            service_sync,
        }
    }
}

fn peer_snapshot(api: &ApiState, node: &str) -> PeerSnapshot {
    if api.integrations().pod_routes_owner.is_bundled() {
        let (overlay, relay) = overlay_peers(api, node);
        return PeerSnapshot { overlay, relay, node_port_ips: Vec::new() };
    }
    let mut node_port_ips = BTreeSet::new();
    if api.node_integrations.service_dataplane.is_builtin() {
        let (nodes, _) = api.store().list("", "nodes", None);
        for peer in nodes.iter().filter(|peer| util::name(peer) != node) {
            node_port_ips.extend(peer_node_ips(peer));
        }
    }
    PeerSnapshot { overlay: Vec::new(), relay: false, node_port_ips: node_port_ips.into_iter().collect() }
}

/// The WireGuard preshared key of the nodes with these public keys: the
/// same whichever of them asks, and from whichever server.
fn pair_psk(api: &ApiState, a: &str, b: &str) -> String {
    use base64::Engine;
    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
    base64::engine::general_purpose::STANDARD.encode(api.derived_secret(&format!("wireguard-psk/{lo}/{hi}")))
}

/// The overlay as `node` should set it up: every other node (key,
/// endpoints, CIDR, the relay to go through when there is no direct path,
/// and the pair's preshared key when both agents take one), and whether
/// `node` relays for others.
fn overlay_peers(api: &ApiState, node: &str) -> (Vec<NodePeer>, bool) {
    let (nodes, _) = api.store().list("", "nodes", None);
    let members: Vec<&Value> = nodes.iter().filter(|n| !util::s(n, "/spec/podCIDR").is_empty()).collect();
    let mesh: Vec<MeshNode> = members.iter().filter_map(|n| MeshNode::from_node(n)).collect();
    // A reconnect can precede our own key or CIDR announcement. An empty
    // route table in that window must not grant direct access to spokes.
    if !mesh.iter().any(|m| m.name == node) && nodes.iter().any(|n| !n["metadata"]["labels"][relay::LABEL_ROLE].is_null()) {
        return (Vec::new(), false);
    }
    let routes = relay::routes_for(&mesh, node);
    let relays = mesh.iter().find(|m| m.name == node).is_some_and(|m| m.relay);
    let annotation = |n: &Value, k: &str| n.pointer("/metadata/annotations").and_then(|a| a.get(k)).and_then(Value::as_str).map(str::to_string);
    let takes_psk = |n: &Value| annotation(n, ANNOTATION_PSK).as_deref() == Some("true");
    let own_key = members.iter().find(|n| util::name(n) == node).filter(|n| takes_psk(n)).and_then(|n| annotation(n, ANNOTATION_PUBLIC_KEY));
    let mut peers: Vec<_> = members
        .iter()
        .filter_map(|n| {
            let name = util::name(n);
            let (via, prefix_only) = match routes.get(&name) {
                Some(Route::Via(r)) => (Some(r.clone()), false),
                Some(Route::Hub(hub)) => (hub.clone(), true),
                _ => (None, false),
            };
            let node_ips = peer_node_ips(n);
            let host_source = annotation(n, ANNOTATION_HOST_SOURCE).and_then(|ip| ip.parse().ok())
                .filter(|ip| node_ips.contains(ip) && super::overlay::usable_node_ip(*ip));
            // Retain node and Service metadata, but never send a direct
            // endpoint or key for a spoke prefix, even to an older agent.
            let public_key = if prefix_only { String::new() } else { annotation(n, ANNOTATION_PUBLIC_KEY)? };
            let preshared_key = own_key.as_deref().filter(|_| !prefix_only && takes_psk(n)).map(|own| pair_psk(api, own, &public_key));
            Some(NodePeer {
                public_key,
                endpoint: if prefix_only { String::new() } else { annotation(n, ANNOTATION_ENDPOINT)? },
                pod_cidr: util::s(n, "/spec/podCIDR").to_string(),
                node_ips,
                host_source,
                host_source_session: host_source_session(n),
                confirmed_host_source: host_source_session(n).and_then(|session| {
                    let applied: AppliedHostSources = serde_json::from_str(&annotation(n, ANNOTATION_HOST_SOURCES_APPLIED)?).ok()?;
                    (applied.session == session).then(|| applied.sources.get(node).copied()).flatten()
                }),
                endpoints: if prefix_only { Vec::new() } else { relay::observed_endpoints(&mesh, &name) },
                prefix_only,
                via,
                server: mesh.iter().any(|m| m.name == name && m.server),
                preshared_key,
                name,
            })
        })
        .collect();
    let origin = peers.iter().find(|peer| peer.name == node).and_then(NodePeer::host_source_mapping);
    for peer in &mut peers {
        if peer.confirmed_host_source != origin {
            peer.confirmed_host_source = None;
        }
    }
    (peers, relays)
}

fn host_source_session(node: &Value) -> Option<u64> {
    node.pointer("/metadata/annotations")?.get(ANNOTATION_HOST_SOURCE_SESSION)?.as_str()?.parse().ok()
}

#[derive(serde::Serialize, serde::Deserialize)]
struct AppliedHostSources<T = BTreeMap<String, HostSourceMapping>> {
    session: u64,
    sources: T,
}

/// Publish via the Node so agents attached to different HA servers see the
/// same confirmations. A replaced or disconnected session cannot overwrite
/// the new connection's report.
fn record_host_sources(api: &ApiState, node: &str, session: u64, sources: &BTreeMap<String, HostSourceMapping>, fence: &CommitFence) {
    let value = (!sources.is_empty()).then(|| serde_json::to_string(&AppliedHostSources { session, sources }).unwrap());
    for _ in 0..5 {
        let Some(mut obj) = api.get_object("", "nodes", "", node) else { return };
        if host_source_session(&obj) != Some(session) {
            return;
        }
        let Some(annotations) = obj["metadata"]["annotations"].as_object_mut() else { return };
        if annotations.get(ANNOTATION_HOST_SOURCES_APPLIED).and_then(Value::as_str) == value.as_deref() {
            return;
        }
        match &value {
            Some(value) => annotations.insert(ANNOTATION_HOST_SOURCES_APPLIED.into(), json!(value)),
            None => annotations.remove(ANNOTATION_HOST_SOURCES_APPLIED),
        };
        match api.update_object_fenced("", "nodes", obj, fence.clone()) {
            Ok(_) => return,
            Err(e) if e.is_conflict() => continue,
            Err(e) => return eprintln!("apiserver: could not record host sources on {node}: {e}"),
        }
    }
}

/// Set an annotation of a Node unless it already has that value.
fn annotate_node(api: &ApiState, node: &str, key: &str, value: &str, fence: &CommitFence) {
    for attempt in 0..5 {
        let Some(mut obj) = api.get_object("", "nodes", "", node) else { return };
        if obj.pointer("/metadata/annotations").and_then(|a| a.get(key)).and_then(Value::as_str) == Some(value) {
            return;
        }
        if !obj["metadata"]["annotations"].is_object() {
            obj["metadata"]["annotations"] = json!({});
        }
        obj["metadata"]["annotations"][key] = json!(value);
        match api.update_object_fenced("", "nodes", obj, fence.clone()) {
            Ok(_) => return,
            Err(e) if e.is_conflict() && attempt < 4 => continue,
            Err(e) => return eprintln!("apiserver: could not annotate node {node}: {e}"),
        }
    }
}

/// An agent's report of its overlay peers: kept on its Node, and the
/// routes of every node written where they changed (agents get theirs from
/// the Node change).
fn overlay_report(api: &ApiState, node: &str, uid: &str, report: &relay::Reports, credential: &CommitFence) {
    let Some(current) = current_node(api, node, uid) else { return };
    let Some(fence) = session_fence(api, node, Some(uid), credential) else { return };
    let merged = relay::merge_reports(&relay::reports_of(&current), report);
    annotate_node(api, node, relay::ANNOTATION_PEERS, &serde_json::to_string(&merged).unwrap_or_default(), &fence);
    let (nodes, _) = api.store().list("", "nodes", None);
    let mesh: Vec<MeshNode> = nodes.iter().filter(|n| !util::s(n, "/spec/podCIDR").is_empty()).filter_map(MeshNode::from_node).collect();
    for (m, n) in mesh.iter().filter_map(|m| Some((m, nodes.iter().find(|n| util::name(n) == m.name)?))) {
        let routes = relay::routes_for(&mesh, &m.name);
        if relay::routes_of(n) != routes {
            let Some(fence) = session_fence(api, node, Some(uid), credential) else { return };
            annotate_node(api, &m.name, relay::ANNOTATION_ROUTES, &relay::routes_text(&routes), &fence);
        }
    }
}

/// The part of a pod the agent acts on; status changes are not resent.
fn pod_fingerprint(pod: &Value) -> Value {
    let mut fingerprint = json!({
        "spec": pod.get("spec"),
        "deletionTimestamp": pod.pointer("/metadata/deletionTimestamp"),
        "deletionGracePeriodSeconds": pod.pointer("/metadata/deletionGracePeriodSeconds"),
        "labels": pod.pointer("/metadata/labels"),
        "annotations": pod.pointer("/metadata/annotations"),
        "csiProtected": crate::kube::controllers::csi::pod_protected(pod),
    });
    if crate::kube::controllers::dra::pod_protected(pod) {
        fingerprint["draProtected"] = json!(true);
    }
    // Keep just the lookup key for routed Pods. A Job status event must
    // not cause every Pod in a busy namespace to be deserialized.
    if !fingerprint["annotations"][crate::kube::egress::BINDING].is_null() {
        fingerprint["gatewayNamespace"] = pod["metadata"]["namespace"].clone();
        fingerprint["gatewayPod"] = pod["metadata"]["name"].clone();
    }
    fingerprint
}

/// The inputs to peer matching and named port resolution in
/// `crate::kube::netpol::Snapshot`. Keep exact values, without a JSON tree
/// for every pod on every connected node.
#[derive(PartialEq)]
struct PolicyPod {
    labels: Box<[(Box<str>, Box<str>)]>,
    ports: Box<[NamedPort]>,
    ip: Option<Ipv4Addr>,
    terminal: bool,
    host_network: bool,
}

#[derive(PartialEq)]
struct NamedPort {
    name: Box<str>,
    protocol: Box<str>,
    port: Option<u16>,
}

impl PolicyPod {
    fn new(pod: &Value) -> Self {
        let labels = pod.pointer("/metadata/labels").and_then(Value::as_object).into_iter().flatten()
            .filter_map(|(key, value)| Some((key.as_str().into(), value.as_str()?.into()))).collect();
        let ports = pod.pointer("/spec/containers").and_then(Value::as_array).into_iter().flatten()
            .flat_map(|c| c.get("ports").and_then(Value::as_array).into_iter().flatten())
            .filter_map(|p| Some(NamedPort {
                name: p.get("name")?.as_str()?.into(),
                protocol: util::s(p, "/protocol").into(),
                port: p.get("containerPort").and_then(Value::as_u64).and_then(|n| n.try_into().ok()),
            })).collect();
        Self {
            labels,
            ports,
            ip: util::s(pod, "/status/podIP").parse().ok(),
            terminal: util::is_terminal(pod),
            host_network: pod.pointer("/spec/hostNetwork").and_then(Value::as_bool).unwrap_or(false),
        }
    }
}

/// The NetworkPolicy rules of a node's pods as last sent to its agent, and
/// what of every pod they were computed from.
#[derive(Default)]
struct PolicyFeed {
    /// pod uid → rules (isolated pods of this node only).
    sent: HashMap<String, PodRules>,
    /// Peer changes only matter while at least one NetworkPolicy exists.
    seen: Option<HashMap<String, PolicyPod>>,
    /// Guard rules can depend on node addresses even without policies.
    nodes: Option<HashMap<String, PolicyNode>>,
    /// The agent renders guards (`netpol::GUARD_FEATURE`).
    guards: bool,
    /// Something changed: recompute every pod's rules at this time.
    due: Option<tokio::time::Instant>,
}

/// How long changes to policies, namespaces and pods are batched.
const POLICY_BATCH: std::time::Duration = std::time::Duration::from_millis(100);

/// The cluster as policies see it; `None` when there are no policies and
/// no untrusted namespace (whose pods have rules without any policy).
fn policy_snapshot(api: &ApiState) -> Option<(crate::kube::netpol::Snapshot, Vec<Value>)> {
    let (policies, _) = api.store().list(crate::kube::netpol::GROUP, crate::kube::netpol::RESOURCE, None);
    let (namespaces, _) = api.store().list("", "namespaces", None);
    if policies.is_empty() && !namespaces.iter().any(|n| crate::kube::podsecurity::untrusted(Some(n)))
        && !api.store().any("", "pods", None, crate::kube::podsecurity::requires_guard)
    {
        return None;
    }
    let (pods, _) = api.store().list("", "pods", None);
    let (nodes, _) = api.store().list("", "nodes", None);
    let snapshot = crate::kube::netpol::Snapshot::new(policies, namespaces, &pods).with_nodes(&nodes);
    Some((snapshot, pods))
}

/// What of a Node matters to the rules: the addresses untrusted pods never
/// reach.
#[derive(PartialEq)]
struct PolicyNode {
    addresses: Box<[Ipv4Addr]>,
    pod_cidr: Box<str>,
}

impl PolicyNode {
    fn new(node: &Value) -> Self {
        let status = node.pointer("/status/addresses").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|a| a.get("address").and_then(Value::as_str));
        let reported = node.pointer("/metadata/annotations").and_then(|a| a.get(crate::kube::netpol::NODE_ADDRESSES))
            .and_then(Value::as_str).unwrap_or_default().split(',');
        Self {
            addresses: status.chain(reported).filter_map(|a| a.trim().parse().ok()).collect(),
            pod_cidr: util::s(node, "/spec/podCIDR").into(),
        }
    }
}

impl PolicyFeed {
    /// Rules of every pod of `node` now, and the changes from what was sent.
    fn recompute(&mut self, api: &ApiState, node: &str, full: bool) -> Option<Message> {
        self.due = None;
        let snapshot = policy_snapshot(api);
        let mut now: HashMap<String, PodRules> = HashMap::new();
        if let Some((snapshot, pods)) = &snapshot {
            self.nodes.get_or_insert_with(HashMap::new);
            if !snapshot.has_policies() {
                self.seen = None;
            } else if full || self.seen.is_none() {
                // The first policy can select a peer that has never emitted
                // an event on this connection. Seed from this same snapshot.
                self.seen = Some(pods.iter().map(|p| (util::uid(p), PolicyPod::new(p))).collect());
            }
            for pod in pods.iter().filter(|p| util::s(p, "/spec/nodeName") == node) {
                if let Some(r) = snapshot.rules_for(pod) {
                    now.insert(util::uid(pod), if self.guards { r } else { r.without_guard() });
                }
            }
        } else {
            self.seen = None;
            self.nodes = None;
        }
        let mut changes = std::collections::BTreeMap::new();
        for (uid, r) in &now {
            if full || self.sent.get(uid) != Some(r) {
                changes.insert(uid.clone(), Some(r.clone()));
            }
        }
        if !full {
            for uid in self.sent.keys().filter(|u| !now.contains_key(*u)) {
                changes.insert(uid.clone(), None);
            }
        }
        self.sent = now;
        (full || !changes.is_empty()).then_some(Message::NetPolicy { pods: changes, full })
    }

    /// Before a pod of this node is sent: its own rules, if they changed
    /// (so they are in place before it starts).
    fn before_upsert(&mut self, api: &ApiState, pod: &Value) -> Option<Message> {
        let uid = util::uid(pod);
        let rules = policy_snapshot(api).and_then(|(s, _)| s.rules_for(pod)).map(|r| if self.guards { r } else { r.without_guard() });
        if self.sent.get(&uid) == rules.as_ref() {
            return None;
        }
        match &rules {
            Some(r) => self.sent.insert(uid.clone(), r.clone()),
            None => self.sent.remove(&uid),
        };
        Some(Message::NetPolicy { pods: std::collections::BTreeMap::from([(uid, rules)]), full: false })
    }

    /// Note an event that may change some pod's rules.
    fn observe(&mut self, group: &str, resource: &str, event: EventType, object: &Value) {
        let changed = match (group, resource) {
            ("", "pods") => {
                let uid = util::s(object, "/metadata/uid");
                if let Some(seen) = &mut self.seen {
                    if event == EventType::Deleted {
                        seen.remove(uid).is_some()
                    } else {
                        let pod = PolicyPod::new(object);
                        if seen.get(uid) == Some(&pod) {
                            return;
                        }
                        seen.insert(uid.into(), pod);
                        true
                    }
                } else if event == EventType::Deleted {
                    self.sent.contains_key(uid)
                } else {
                    // Without policies, before_upsert handles local rules.
                    // Only the first guarded Pod needs to start Node tracking.
                    self.nodes.is_none() && crate::kube::podsecurity::requires_guard(object)
                }
            }
            ("", "namespaces") => true,
            ("", "nodes") => {
                let Some(nodes) = &mut self.nodes else { return };
                let name = util::s(object, "/metadata/name");
                if event == EventType::Deleted {
                    // A node may have been present before the first event.
                    nodes.remove(name);
                } else {
                    let node = PolicyNode::new(object);
                    if nodes.get(name) == Some(&node) {
                        return;
                    }
                    nodes.insert(name.into(), node);
                }
                true
            }
            (crate::kube::netpol::GROUP, crate::kube::netpol::RESOURCE) => true,
            _ => false,
        };
        if changed && self.due.is_none() {
            self.due = Some(tokio::time::Instant::now() + POLICY_BATCH);
        }
    }
}

/// Reclaim intent is committed by the controller. The server with the
/// agent's connection delivers it, including when that server is a follower.
#[derive(Default)]
struct ReclaimFeed {
    pending: VecDeque<(String, String)>,
    due: Option<tokio::time::Instant>,
}

impl ReclaimFeed {
    fn observe(&mut self, node: &str, event: EventType, volume: &Value) {
        let name = util::s(volume, "/metadata/name");
        let uid = util::s(volume, "/metadata/uid");
        let requested = event != EventType::Deleted && local_volume::reclaim_requested(volume, node);
        let before = self.pending.len();
        self.pending.retain(|(n, u)| n != name || (requested && u == uid));
        if requested && !self.pending.iter().any(|(n, _)| n == name) {
            self.pending.push_back((name.into(), uid.into()));
        }
        if self.pending.is_empty() {
            self.due = None;
        } else if self.due.is_none() || self.pending.len() < before {
            self.due = Some(tokio::time::Instant::now());
        }
    }

    fn next_attempt(&mut self) -> Message {
        let (name, uid) = self.pending.pop_front().expect("reclaim retry has a pending volume");
        self.pending.push_back((name.clone(), uid.clone()));
        self.due = Some(tokio::time::Instant::now() + std::time::Duration::from_secs(5));
        Message::VolumeReclaim { name, uid }
    }

    fn front(&self) -> Option<(&str, &str)> {
        self.pending.front().map(|(name, uid)| (name.as_str(), uid.as_str()))
    }

    fn defer_front(&mut self) {
        if let Some(item) = self.pending.pop_front() {
            self.pending.push_back(item);
        }
        self.due = Some(tokio::time::Instant::now() + std::time::Duration::from_secs(5));
    }

    fn discard_front(&mut self) {
        self.pending.pop_front();
        self.due = if self.pending.is_empty() { None } else { Some(tokio::time::Instant::now()) };
    }
}

fn remove_namespace_pod(namespaces: &mut HashMap<String, usize>, ns: &str) {
    if let Some(count) = namespaces.get_mut(ns) {
        *count -= 1;
        if *count == 0 {
            namespaces.remove(ns);
        }
    }
}

/// Push the node's pods: a full sync, then every relevant change.
/// `policies`: the agent enforces NetworkPolicies, send their rules (with
/// the guards of untrusted pods when `Some(true)`).
async fn feed_pods(
    api: Arc<ApiState>,
    node: String,
    tx: mpsc::Sender<Frame>,
    policies: Option<bool>,
    volume_reclaim: bool,
    snapshot_frame_limit: Option<usize>,
    csi: bool,
    guarded_runtime: bool,
    isolated_runtime: bool,
) {
    let blocked = |pod: &Value| {
        !util::is_deleting(pod) && (!guarded_runtime && crate::kube::podsecurity::requires_guard(pod)
            || !crate::kube::isolation::can_dispatch(&api, pod, isolated_runtime)
            || !crate::kube::egress::can_dispatch(&api, pod, &node))
    };
    let mut sent: HashMap<String, Value> = HashMap::new();
    let bundled_services = api.node_integrations.service_dataplane.is_builtin();
    // Only legacy updates need an explicit delete for each missing Service.
    let track_services = snapshot_frame_limit.is_none()
        && (bundled_services || api.integrations().storage_backend == crate::integrations::StorageBackend::Etcd);
    let mut service_names = HashSet::new();
    let mut observed_rv = api.store().current_rv();
    'resync: loop {
        let Ok(sub) = api.store().subscribe(None) else { return };
        let mut live = sub.live;
        // The initial list and subsequent refresh use one store revision.
        let (mut services, _) = api.store().values("", "services", None);
        let (frames, links_pending) = if let Some(limit) = snapshot_frame_limit {
            match super::protocol::service_snapshot_frames_limited(listed_service_links(services.by_ref()), limit) {
                Ok(frames) => (Some(frames), false),
                Err(error) => {
                    eprintln!("apiserver: {error:#}");
                    // Hold container starts while the previous links remain
                    // visible. Pod deletions and volume reclaim still run.
                    (Some(vec![Message::ServiceSnapshot { services: Vec::new(), more: true }]), true)
                }
            }
        } else {
            (None, false)
        };
        let mut previous_pods = std::mem::take(&mut sent);
        // Pods on this node per namespace, to forward only relevant changes.
        let mut namespaces: HashMap<String, usize> = HashMap::new();
        let mut peers = peer_snapshot(&api, &node);
        if tx.send(Frame::Control(peers.message(true))).await.is_err() {
            return;
        }
        let mut policy = policies.map(|guards| PolicyFeed { guards, ..Default::default() });
        if let Some(msg) = policy.as_mut().and_then(|p| p.recompute(&api, &node, true)) {
            if tx.send(Frame::Control(msg)).await.is_err() {
                return;
            }
        }
        // Seed Service links before workers start their containers.
        // The list is one store revision: do not read each object again.
        // Agents that understand snapshots get bounded batches of that
        // revision. Older agents still get one ServiceUpdate per Service,
        // in the same order, and no snapshot.
        let mut slice_services = HashMap::new();
        let mut slice_revision = 0;
        if let Some(frames) = frames {
            drop(services);
            for frame in frames {
                if tx.send(Frame::Control(frame)).await.is_err() {
                    return;
                }
            }
        } else {
            let mut previous_services = std::mem::take(&mut service_names);
            let slices = if bundled_services {
                let (slices, revision) = api.store().list("discovery.k8s.io", "endpointslices", None);
                slice_revision = revision;
                slices
            } else {
                Vec::new()
            };
            let mut service_slices: HashMap<_, Vec<_>> = HashMap::new();
            for slice in &slices {
                let name = endpoint_slice_service(slice);
                if !name.is_empty() {
                    slice_services.insert(util::ns_name(slice), name.to_owned());
                    service_slices.entry((util::s(slice, "/metadata/namespace"), name)).or_default().push(slice);
                }
            }
            for svc in services {
                let (ns, name) = util::ns_name(&svc);
                if name.is_empty() {
                    continue;
                }
                let update = Message::ServiceUpdate {
                    namespace: ns.clone(),
                    name: name.clone(),
                    service: Some(svc),
                    endpoints: if bundled_services {
                        let slices = service_slices.get(&(ns.as_str(), name.as_str()));
                        bundled_endpoints(&api, &ns, &name, slices.into_iter().flatten().copied())
                    } else { None },
                };
                if track_services {
                    let key = (ns, name);
                    previous_services.remove(&key);
                    service_names.insert(key);
                }
                if tx.send(Frame::Control(update)).await.is_err() {
                    return;
                }
            }
            for (namespace, name) in previous_services {
                if tx.send(Frame::Control(Message::ServiceUpdate { namespace, name, service: None, endpoints: None })).await.is_err() {
                    return;
                }
            }
        }
        let (pods, listed_rv) = api.store().values("", "pods", None);
        for pod in pods.filter(|p| util::s(p, "/spec/nodeName") == node) {
            let uid = util::uid(&pod);
            if blocked(&pod) {
                previous_pods.remove(&uid);
                if tx.send(Frame::Control(Message::PodDelete { uid, force: true })).await.is_err() {
                    return;
                }
                continue;
            }
            let was_sent = previous_pods.remove(&uid).is_some();
            // A reconnect has no sent map. A terminating Pod may already
            // have a worker on the agent and still needs teardown.
            if links_pending && !was_sent && !util::is_deleting(&pod) {
                continue;
            }
            sent.insert(uid, pod_fingerprint(&pod));
            *namespaces.entry(util::s(&pod, "/metadata/namespace").to_string()).or_default() += 1;
            if tx.send(Frame::Control(Message::PodUpsert { pod })).await.is_err() {
                return;
            }
        }
        // Recover zero grace if both the update and the deletion fell out of
        // the live feed. A replaced snapshot may also have dropped history.
        let forced_deletions: HashSet<_> = if previous_pods.is_empty() {
            HashSet::new()
        } else {
            api.store().subscribe_for(Some(observed_rv), |key| key.group.is_empty() && key.resource == "pods")
                .into_iter()
                .flat_map(|replay| replay.backlog)
                .filter(|event| event.rv <= listed_rv
                    && event.event == EventType::Deleted
                    && util::s(&event.object, "/spec/nodeName") == node
                    && event.object.pointer("/metadata/deletionGracePeriodSeconds").and_then(Value::as_i64) == Some(0))
                .map(|event| util::uid(&event.object))
                .collect()
        };
        observed_rv = listed_rv;
        for (uid, pod) in previous_pods {
            let force = pod["deletionGracePeriodSeconds"].as_i64() == Some(0) || forced_deletions.contains(&uid);
            if tx.send(Frame::Control(Message::PodDelete { uid, force })).await.is_err() {
                return;
            }
        }
        drop(forced_deletions);
        let sync = if links_pending {
            csi.then_some(Message::Resync)
        } else {
            Some(Message::SyncDone)
        };
        if let Some(sync) = sync && tx.send(Frame::Control(sync)).await.is_err() {
            return;
        }
        let mut reclaim = ReclaimFeed::default();
        if volume_reclaim {
            for volume in api.store().list("", "persistentvolumes", None).0 {
                reclaim.observe(&node, EventType::Added, &volume);
            }
        }
        loop {
            let policy_due = policy.as_ref().and_then(|p| p.due);
            let reclaim_due = reclaim.due;
            let received = tokio::select! {
                event = live.recv() => event,
                _ = async { tokio::time::sleep_until(policy_due.unwrap()).await }, if policy_due.is_some() => {
                    if let Some(msg) = policy.as_mut().and_then(|p| p.recompute(&api, &node, false))
                        && tx.send(Frame::Control(msg)).await.is_err()
                    {
                        return;
                    }
                    continue;
                }
                _ = async { tokio::time::sleep_until(reclaim_due.unwrap()).await }, if reclaim_due.is_some() => {
                    let Some((name, uid)) = reclaim.front().map(|(name, uid)| (name.to_string(), uid.to_string())) else {
                        continue;
                    };
                    let pv = api.get_object("", "persistentvolumes", "", &name);
                    match local_volume::reclaim_action(&api, &node, pv.as_ref(), &uid) {
                        local_volume::ReclaimAction::Send => {
                            if tx.send(Frame::Control(reclaim.next_attempt())).await.is_err() {
                                return;
                            }
                        }
                        local_volume::ReclaimAction::Wait => reclaim.defer_front(),
                        local_volume::ReclaimAction::Drop => reclaim.discard_front(),
                    }
                    continue;
                }
            };
            let event = match received {
                Ok(e) => e,
                Err(RecvError::Lagged(_) | RecvError::Closed) => break,
            };
            observed_rv = observed_rv.max(event.rv);
            if let Some(p) = policy.as_mut() {
                p.observe(&event.key.group, &event.key.resource, event.event, &event.object);
            }
            let msg = match (event.key.group.as_str(), event.key.resource.as_str()) {
                // For an opted-in shared gateway, losing the approved
                // owner must tear down the sandbox even when the Pod
                // itself did not change. Reuse the existing event feed.
                ("", "namespaces" | "serviceaccounts") | ("batch", "jobs")
                    if crate::kube::egress::shared(&api) =>
                {
                    let ns = if event.key.resource == "namespaces" { &event.key.name } else { &event.key.namespace };
                    if namespaces.contains_key(ns) && sent.iter().any(|(uid, fp)| {
                        fp["gatewayNamespace"].as_str() == Some(ns.as_str())
                            && (event.key.resource == "namespaces" || fp["spec"]["serviceAccountName"] == event.key.name)
                            && api.get_object("", "pods", ns, fp["gatewayPod"].as_str().unwrap_or_default())
                                .is_some_and(|pod| util::uid(&pod) == *uid && blocked(&pod))
                    }) {
                        continue 'resync;
                    }
                    continue;
                }
                ("", "services") if links_pending => continue 'resync,
                ("", "persistentvolumes") if volume_reclaim => {
                    reclaim.observe(&node, event.event, &event.object);
                    continue;
                }
                ("", "pods") if util::s(&event.object, "/spec/nodeName") == node => {
                    let uid = util::uid(&event.object);
                    let ns = event.key.namespace.clone();
                    let blocked = blocked(&event.object);
                    if event.event == EventType::Deleted || blocked {
                        if sent.remove(&uid).is_some() {
                            remove_namespace_pod(&mut namespaces, &ns);
                        }
                        let force = blocked || event.object.pointer("/metadata/deletionGracePeriodSeconds").and_then(Value::as_i64) == Some(0);
                        Message::PodDelete { uid, force }
                    } else {
                        let unknown = !sent.contains_key(&uid);
                        let teardown_during_hold = links_pending && util::is_deleting(&event.object);
                        if links_pending && unknown && !teardown_during_hold {
                            continue;
                        }
                        let fp = pod_fingerprint(&event.object);
                        if sent.get(&uid) == Some(&fp) {
                            continue;
                        }
                        // Kubelet admission: a new pod whose hostPort another
                        // pod on this node holds is rejected.
                        // A pod that finished before this node ran it (rejected) is not run.
                        if unknown && !teardown_during_hold && util::is_terminal(&event.object) {
                            continue;
                        }
                        if unknown && !teardown_during_hold && host_port_conflict(&api, &node, &event.object) {
                            let mut status = event.object.get("status").cloned().unwrap_or_else(|| json!({}));
                            status["phase"] = json!("Failed");
                            status["reason"] = json!("NodePorts");
                            status["message"] = json!("Pod was rejected: node didn't have free ports for the requested pod ports");
                            let _ = util::write_status(&api, "", "pods", &event.object, status);
                            continue;
                        }
                        if sent.insert(uid, fp).is_none() {
                            *namespaces.entry(ns).or_default() += 1;
                        }
                        if let Some(rules) = policy.as_mut().and_then(|p| p.before_upsert(&api, &event.object)) {
                            if tx.send(Frame::Control(rules)).await.is_err() {
                                return;
                            }
                        }
                        Message::PodUpsert { pod: event.object.clone() }
                    }
                }
                ("", resource @ ("services" | "endpoints")) if resource == "services" || bundled_services => {
                    if track_services && event.key.resource == "services" {
                        let key = (event.key.namespace.clone(), event.key.name.clone());
                        if event.event == EventType::Deleted {
                            service_names.remove(&key);
                        } else {
                            service_names.insert(key);
                        }
                    }
                    service_update(&api, &event.key.namespace, &event.key.name, bundled_services)
                }
                ("discovery.k8s.io", "endpointslices") if bundled_services => {
                    if event.rv <= slice_revision {
                        continue;
                    }
                    let key = (event.key.namespace.clone(), event.key.name.clone());
                    let name = if event.event == EventType::Deleted { "" } else { endpoint_slice_service(&event.object) };
                    let previous = if name.is_empty() {
                        slice_services.remove(&key)
                    } else {
                        slice_services.insert(key, name.to_owned())
                    };
                    // An old Service may still have this slice in the agent's
                    // dataplane, even when store history no longer has it.
                    if let Some(old_name) = previous.filter(|old_name| old_name != name)
                        && tx.send(Frame::Control(service_update(&api, &event.key.namespace, &old_name, true))).await.is_err()
                    {
                        return;
                    }
                    if name.is_empty() {
                        continue;
                    }
                    service_update(&api, &event.key.namespace, name, true)
                }
                ("", "nodes") => {
                    let now = peer_snapshot(&api, &node);
                    if now == peers {
                        continue;
                    }
                    peers = now;
                    peers.message(false)
                }
                ("", resource @ ("configmaps" | "secrets" | "persistentvolumeclaims"))
                    if resource == "persistentvolumeclaims" || event.event != EventType::Deleted =>
                {
                    let ns = &event.key.namespace;
                    let owns_namespace = namespaces.contains_key(ns);
                    // A reconnect can have running workers whose ordinary Pod
                    // upserts are held by Service replay. Use the current
                    // assignment to deliver claim events to those workers.
                    let has_held_consumer = !owns_namespace && links_pending && resource == "persistentvolumeclaims"
                        && api.store().any("", "pods", Some(ns), |pod| {
                            util::s(pod, "/spec/nodeName") == node && util::is_active(pod)
                                && crate::kube::controllers::csi::claims(pod).any(|claim| claim == event.key.name)
                        });
                    if !owns_namespace && !has_held_consumer {
                        continue;
                    }
                    Message::ObjectChanged { resource: resource.to_string(), namespace: ns.clone(), name: event.key.name.clone() }
                }
                (certificates::GROUP, "clustertrustbundles") => {
                    Message::ObjectChanged { resource: "clustertrustbundles".into(), namespace: String::new(), name: event.key.name.clone() }
                }
                // A request of this node's pods was answered.
                (certificates::GROUP, "podcertificaterequests")
                    if event.event != EventType::Deleted
                        && util::s(&event.object, "/spec/nodeName") == node
                        && certificates::pcr_outcome(&event.object) != Ok(None) =>
                {
                    Message::ObjectChanged { resource: "podcertificaterequests".into(), namespace: event.key.namespace.clone(), name: event.key.name.clone() }
                }
                _ => continue,
            };
            if tx.send(Frame::Control(msg)).await.is_err() {
                return;
            }
        }
        // Lagged behind the feed: start over with a full sync.
    }
}

/// Whether `pod` wants a (hostIP, hostPort, protocol) another active pod on
/// the node already holds.
fn host_port_conflict(api: &ApiState, node: &str, pod: &Value) -> bool {
    let wanted: Vec<_> = util::host_ports(pod).collect();
    if wanted.is_empty() {
        return false;
    }
    let uid = util::uid(pod);
    let (pods, _) = api.store().list("", "pods", None);
    pods.iter()
        .filter(|p| util::s(p, "/spec/nodeName") == node && util::uid(p) != uid && util::is_active(p))
        .filter(|p| util::s(p, "/metadata/creationTimestamp") <= util::s(pod, "/metadata/creationTimestamp"))
        .flat_map(util::host_ports)
        .any(|held| wanted.iter().any(|port| held.conflicts(port)))
}

/// The environment fields from one Service list revision, in list order.
fn listed_service_links(services: impl Iterator<Item = Value>) -> Vec<super::protocol::ServiceLink> {
    services
        .filter_map(|service| {
            let (namespace, name) = util::ns_name(&service);
            if name.is_empty() {
                return None;
            }
            let service = service_link_object(&service);
            Some(super::protocol::ServiceLink { namespace, name, service })
        })
        .collect()
}

fn service_link_object(service: &Value) -> Value {
    let ports: Vec<_> = service.pointer("/spec/ports").and_then(Value::as_array).into_iter().flatten()
        .map(|port| json!({"name": port["name"], "protocol": port["protocol"], "port": port["port"]}))
        .collect();
    json!({
        "metadata": {"name": service["metadata"]["name"], "namespace": service["metadata"]["namespace"]},
        "spec": {"clusterIP": service["spec"]["clusterIP"], "ports": ports},
    })
}

fn service_update(api: &ApiState, ns: &str, name: &str, bundled: bool) -> Message {
    let service = api.get_object("", "services", ns, name);
    let endpoints = if bundled && service.is_some() {
        let slices = api.store().service_slices(ns, name);
        bundled_endpoints(api, ns, name, slices.iter())
    } else { None };
    Message::ServiceUpdate {
        namespace: ns.to_string(),
        name: name.to_string(),
        service,
        endpoints,
    }
}

/// Keep the Endpoints-shaped agent payload usable by older nodes. Each slice
/// becomes one subset, so its ports are associated only with its own addresses.
/// Keep fallback candidates separate from ready addresses for health checks
/// and agents that do not know about terminating endpoints.
pub(super) fn bundled_endpoints<'a>(api: &ApiState, ns: &str, name: &str, slices: impl Iterator<Item = &'a Value>) -> Option<Value> {
    let mut slices = slices.filter(|slice| slice["addressType"] == "IPv4").peekable();
    if slices.peek().is_none() {
        // Legacy Endpoints do not carry serving or terminating conditions.
        return api.get_object("", "endpoints", ns, name).map(|ep| json!({"subsets": ep["subsets"]}));
    }
    // The headless marker is presence-based and commonly empty. Do not
    // resurrect excluded backends via the legacy Endpoints fallback.
    let slices = slices.filter(|slice| slice["metadata"]["labels"].get("service.kubernetes.io/headless").is_none());
    let mut fallback = Vec::new();
    let subsets: Vec<_> = slices.map(|slice| {
        let mut ready = Vec::new();
        let mut draining = Vec::new();
        for endpoint in slice["endpoints"].as_array().into_iter().flatten() {
            let conditions = &endpoint["conditions"];
            let addresses = if conditions["ready"].as_bool().unwrap_or(true) {
                &mut ready
            } else if conditions["terminating"] == true && conditions["serving"].as_bool().unwrap_or(true) {
                &mut draining
            } else {
                continue;
            };
            addresses.extend(crate::kube::dns::slice_ips(endpoint).filter(|ip| ip.is_ipv4()).map(|ip| {
                json!({"ip": ip.to_string(), "nodeName": endpoint["nodeName"]})
            }));
        }
        if !draining.is_empty() {
            fallback.push(json!({"addresses": draining, "ports": slice["ports"]}));
        }
        json!({"addresses": ready, "ports": slice["ports"]})
    }).collect();
    if subsets.is_empty() {
        return None;
    }
    let mut endpoints = json!({"subsets": subsets});
    if !fallback.is_empty() {
        endpoints["servingTerminatingSubsets"] = Value::Array(fallback);
    }
    Some(endpoints)
}

async fn handle_message(
    api: &Arc<ApiState>,
    node: &str,
    uid: Option<&str>,
    tx: &mpsc::Sender<Frame>,
    streams: &Arc<Mutex<HashMap<u32, mpsc::Sender<StreamEvent>>>>,
    local_backing: bool,
    msg: Message,
    credential_fence: &CommitFence,
) {
    let Some(callback_fence) = session_fence(api, node, uid, credential_fence) else { return };
    match msg {
        Message::PodStatus { namespace, name, uid, status } => {
            if !assigned_pod(api, node, &namespace, &name, &uid) || !status.is_object() {
                api.audit_agent_denial(node, "pod-status");
            } else {
                apply_pod_status(api, node, &namespace, &name, &uid, status, &callback_fence);
            }
        }
        Message::PodTerminated { namespace, name, uid, csi_released, dra_released } => {
            if assigned_pod(api, node, &namespace, &name, &uid) {
                api.finish_pod_deletion_fenced(node, &namespace, &name, &uid, csi_released, dra_released, &callback_fence);
            } else {
                api.audit_agent_denial(node, "pod-termination");
            }
        }
        Message::VolumeReclaimed { name, uid } => {
            if let Err(error) = crate::kube::controllers::local_volume::complete_reclaim_fenced(api, node, &name, &uid, &callback_fence) {
                eprintln!("apiserver: local volume reclaim of {name} on {node}: {error}");
            }
        }
        Message::Get { id, resource, namespace, name, pod: None } if resource == crate::kube::resize::RESOURCE => {
            let object = if let Some(cluster) = api.ha() && cluster.read_barrier().await.is_err() {
                None
            } else {
                session_fence(api, node, uid, credential_fence)
                    .and_then(|fence| crate::kube::resize::allocate(api, node, &namespace, &name, &fence))
            };
            let _ = tx.send(Frame::Control(Message::GetResult { id, object })).await;
        }
        Message::Get { id, resource, namespace, name, pod } => {
            // Placement needs current RuntimeClasses and Node labels. Reclaim
            // also needs current state before the agent can remove data.
            let needs_fresh = (resource == "nodes" && namespace.is_empty() && name == node)
                || (resource == "runtimeclasses" && namespace.is_empty())
                || matches!(resource.as_str(), "local-volume-reclaim" | "persistentvolumes");
            let stale_worker_read = matches!(resource.as_str(),
                microvm_shared::RESOURCE | super::image_trust::RESOURCE | super::csi::ATTACHMENT_EXHAUSTED
                | crate::kube::controllers::csi::stage::RESOURCE)
                && api.confirm_worker_reads().await.is_err();
            let stale_object = needs_fresh && if let Some(cluster) = api.ha() {
                cluster.read_barrier().await.is_err()
            } else {
                false
            };
            let (mut object, denied) = if stale_worker_read || stale_object {
                (None, false)
            } else {
                lookup_for_session(api, node, uid, &resource, &namespace, &name, pod.as_ref(), credential_fence)
            };
            if resource == "persistentvolumes" && object.as_ref().is_some_and(|pv| {
                // Older agents use this lookup as their final reclaim check.
                (local_volume::reclaim_requested(pv, node) && local_volume::reclaim_blocked(api, pv))
                    // Agents from before the backing choice used different defaults.
                    || (!local_backing && local_volume::is_local(pv)
                        && pv.pointer("/spec/local").is_some_and(Value::is_object)
                        && local_volume::managed_node(pv).is_none())
            }) {
                object = None;
            }
            if denied {
                api.audit_agent_denial(node, "lookup-scope");
            }
            let _ = tx.send(Frame::Control(Message::GetResult { id, object })).await;
        }
        Message::StreamDone { stream, exit_code, error } => {
            let sender = streams.lock().unwrap().remove(&stream);
            if let Some(sender) = sender {
                let _ = sender.send(StreamEvent::Done { exit_code, error }).await;
            }
        }
        _ => api.audit_agent_denial(node, "unexpected-message"),
    }
}

fn assigned_pod(api: &ApiState, node: &str, ns: &str, name: &str, uid: &str) -> bool {
    !uid.is_empty() && api.get_object("", "pods", ns, name).is_some_and(|pod| {
        util::uid(&pod) == uid && util::s(&pod, "/spec/nodeName") == node
    })
}

pub(in crate::kube) fn referenced_object(api: &ApiState, node: &str, resource: &str, ns: &str, name: &str) -> bool {
    lookup(api, node, resource, ns, name, None).0.is_some()
}

fn lookup_for_session(
    api: &ApiState, node: &str, uid: Option<&str>, resource: &str, namespace: &str, name: &str,
    pod: Option<&PodIdentity>,
    credential_fence: &CommitFence,
) -> (Option<Value>, bool) {
    if resource == super::image_trust::RESOURCE {
        return super::image_trust::lookup(api, node, uid, name, pod, credential_fence);
    }
    if resource == microvm_shared::RESOURCE {
        if !namespace.is_empty() {
            return (None, true);
        }
        return lookup_shared_group(api, node, uid, name, pod, credential_fence);
    }
    if let Some(result) = pod_input_lookup(api, node, uid, resource, namespace, name, pod, credential_fence.guard.as_ref()) {
        return result;
    }
    for _ in 0..3 {
        let revision = api.store().current_rv();
        // Inline CSI may add its finalizer on the first attempt. Retry
        // against the protected Pod before returning its credentials.
        let mutates = resource == "podcertificaterequests/create"
            || resource == super::local_resize::RESOURCE
            || resource == crate::kube::controllers::csi::stage::RESOURCE
            || resource == super::csi::expansion::RESOURCE && super::csi::expansion::is_report(name);
        let Some(fence) = session_fence(api, node, uid, credential_fence) else { return (None, true) };
        let result = lookup_fenced(api, node, resource, namespace, name, pod, &fence);
        if mutates || api.store().current_rv() == revision
        {
            return result;
        }
    }
    // Contention is transient and carries no authorization verdict.
    (None, false)
}

fn lookup_shared_group(
    api: &ApiState, node: &str, uid: Option<&str>, name: &str, identity: Option<&PodIdentity>, credential: &CommitFence,
) -> (Option<Value>, bool) {
    use crate::kube::store::ObjectKey;

    let (Some(uid), Some(identity)) = (uid, identity) else { return (None, true) };
    if identity.uid.is_empty() || identity.namespace.is_empty() || identity.name.is_empty() || name.is_empty() {
        return (None, true);
    }
    let keys = [
        ObjectKey::new("", "nodes", "", node),
        ObjectKey::new("", "pods", &identity.namespace, &identity.name),
        ObjectKey::new("node.k8s.io", "runtimeclasses", "", name),
        ObjectKey::new("", "namespaces", "", &identity.namespace),
    ];
    let Some([Some(current_node), Some(pod), class, namespace]) = api.store().guarded_snapshot(keys, credential.revisions())
    else { return (None, true) };
    if util::uid(&current_node) != uid || util::is_deleting(&current_node)
        || !util::is_active(&pod) || util::uid(&pod) != identity.uid || util::s(&pod, "/spec/nodeName") != node
        || util::s(&pod, "/spec/runtimeClassName") != name
    {
        return (None, true);
    }
    let descriptor = microvm_shared::for_pod(&pod, class.as_ref(), namespace.as_ref()).and_then(|group| {
        let group = group.ok_or("Pod has no shared microVM group grant")?;
        let config = group.config;
        Ok(SharedVmSpec {
            class_uid: group.class_uid.to_owned(),
            namespace_uid: config.namespace_uid.to_owned(),
            cpu_milli: config.cpu_milli.try_into().map_err(|_| "invalid shared microVM CPU budget")?,
            memory_bytes: config.memory_bytes.try_into().map_err(|_| "invalid shared microVM memory budget")?,
            idle_seconds: config.idle.as_secs(),
        })
    });
    let object = match descriptor {
        Ok(spec) => {
            // Check the assignment, grant and published budget at the same
            // revision. A stale or rejected heartbeat cannot authorize boot.
            let budget = microvm_shared::HostBudget::new(spec.cpu_milli, spec.memory_bytes);
            let reserved = microvm_shared::reservations(&current_node)
                .is_ok_and(|groups| groups.get(&spec.class_uid) == Some(&budget));
            let mut reply = json!(spec);
            reply["reserved"] = json!(reserved);
            reply
        }
        Err(error) => json!({"error": error}),
    };
    (Some(object), false)
}

fn pod_input_lookup(
    api: &ApiState, node: &str, uid: Option<&str>, resource: &str, namespace: &str, name: &str,
    identity: Option<&PodIdentity>,
    credential: Option<&RevisionGuard>,
) -> Option<(Option<Value>, bool)> {
    if !matches!(resource, "configmaps" | "secrets" | "persistentvolumeclaims" | "serviceaccounts") {
        return None;
    }
    if identity.is_some_and(|identity| identity.namespace != namespace) {
        return Some((None, true));
    }
    use crate::kube::store::ObjectKey;
    let input = ObjectKey::new("", resource, namespace, name);
    let node_key = ObjectKey::new("", "nodes", "", node);
    let pod_key = identity.map(|identity| ObjectKey::new("", "pods", namespace, &identity.name));
    let Some((object, current_node, mut pods)) = api.store().pod_input_snapshot(&input, &node_key, pod_key.as_ref(), credential)
    else { return Some((None, true)) };
    if uid.is_some_and(|uid| !current_node.as_ref().is_some_and(|node| util::uid(node) == uid && !util::is_deleting(node))) {
        return Some((None, true));
    }
    let allowed = pods.any(|ref pod|
        util::is_active(pod) && util::s(pod, "/spec/nodeName") == node && !util::uid(pod).is_empty()
            && identity.is_none_or(|identity| identity.uid == util::uid(pod))
            && match resource {
                "configmaps" | "secrets" => references_object(pod, resource, name)
                    && crate::kube::isolation::approved_input(pod, object.as_ref()),
                "persistentvolumeclaims" => references_claim(pod, name, object.as_ref()),
                "serviceaccounts" => service_account(pod) == name,
                _ => false,
            }
    );
    Some((if allowed { object } else { None }, !allowed))
}

/// Objects an agent may read: only what pods need.
fn lookup(
    api: &ApiState,
    node: &str,
    resource: &str,
    namespace: &str,
    name: &str,
    identity: Option<&PodIdentity>,
) -> (Option<Value>, bool) {
    lookup_fenced(api, node, resource, namespace, name, identity, &CommitFence::default())
}

fn lookup_fenced(
    api: &ApiState, node: &str, resource: &str, namespace: &str, name: &str,
    identity: Option<&PodIdentity>, fence: &CommitFence,
) -> (Option<Value>, bool) {
    if let Some(result) = pod_input_lookup(api, node, None, resource, namespace, name, identity, None) {
        return result;
    }
    let assigned = |pod: &Value| {
        util::s(pod, "/spec/nodeName") == node && util::is_active(pod) && !util::uid(pod).is_empty()
    };
    let scoped = match identity {
        Some(identity) => {
            let Some(pod) = api.get_object("", "pods", &identity.namespace, &identity.name)
                .filter(|pod| assigned(pod) && util::uid(pod) == identity.uid)
            else { return (None, true) };
            Some(pod)
        }
        None => None,
    };
    // Compatibility for requests from agents that predate PodIdentity. Only
    // derive authority from a live reference on this node.
    let on_node = |namespace: Option<&str>, matches: &dyn Fn(&Value) -> bool| {
        if let Some(pod) = &scoped {
            return namespace.is_none_or(|ns| util::s(pod, "/metadata/namespace") == ns) && matches(pod);
        }
        api.store().any("", "pods", namespace, |pod| assigned(pod) && matches(pod))
    };
    let object = (|| match resource {
        "dra-claim-context" if api.integrations().enable_dra => {
            let request: Value = serde_json::from_str(name).ok()?;
            let pod = api.get_object("", "pods", namespace, request.get("name")?.as_str()?)?;
            if !assigned(&pod) || pod["metadata"]["uid"] != request["uid"] {
                return None;
            }
            Some(match crate::kube::controllers::dra::node_claims(api, &pod) {
                Ok(claims) => json!({"claims": claims}),
                Err(error) => json!({"error": error}),
            })
        }
        super::csi::ATTACHMENT_EXHAUSTED if api.integrations().enable_csi => {
            let pod = scoped.as_ref()?;
            if util::s(pod, "/metadata/namespace") != namespace || util::s(pod, "/metadata/name") != name {
                return None;
            }
            Some(Value::Bool(super::csi::server::attachment_exhausted(api, pod)))
        }
        "csi-volume-context" if api.integrations().enable_csi => super::csi::server::volume_context(api, node, namespace, name),
        crate::kube::controllers::csi::stage::RESOURCE
            if api.integrations().enable_csi && namespace.is_empty() && identity.is_none() =>
                crate::kube::controllers::csi::stage::report(api, node, name, fence),
        super::local_resize::RESOURCE => super::local_resize::handle(api, node, namespace, scoped.as_ref()?, name, fence),
        super::csi::expansion::RESOURCE if api.integrations().enable_csi => super::csi::expansion::handle(api, node, namespace, name, fence),
        "csi-inline-volume-context" if api.integrations().enable_csi => super::csi::server::inline_volume_context_fenced(api, node, namespace, name, fence),
        // `name`: a `clusterTrustBundle` projection (JSON).
        "clustertrustbundles" if namespace.is_empty() => {
            let projection = serde_json::from_str(name).ok()?;
            on_node(None, &|pod| projections(pod, "clusterTrustBundle").any(|p| *p == projection))
                .then(|| trust_bundles(api, &projection))
        }
        "podcertificaterequests" => {
            let pcr = api.get_object(certificates::GROUP, resource, namespace, name)?;
            let pod = api.get_object("", "pods", namespace, util::s(&pcr, "/spec/podName"))?;
            let node_object = api.get_object("", "nodes", "", node)?;
            (assigned(&pod)
                && scoped.as_ref().is_none_or(|requested| util::uid(requested) == util::uid(&pod))
                && util::s(&pcr, "/spec/podUID") == util::uid(&pod)
                && util::s(&pcr, "/spec/nodeName") == node
                && util::s(&pcr, "/spec/nodeUID") == util::uid(&node_object)).then_some(pcr)
        }
        // `name`: JSON {podName, source, signerName, maxExpirationSeconds,
        // stubPKCS10Request, unverifiedUserAnnotations}.
        "podcertificaterequests/create" => Some(match create_pcr(api, node, namespace, name, scoped.as_ref(), fence) {
            Ok(pcr) => pcr,
            Err(e) => json!({"error": e}),
        }),
        "local-volume-reclaim" if namespace.is_empty() && identity.is_none() => local_volume::authorized_reclaim(api, node, name),
        "persistentvolumes" if namespace.is_empty() => {
            if identity.is_none() && let Some(pv) = local_volume::authorized_reclaim(api, node, name) {
                return Some(pv);
            }
            let volume = api.get_object("", resource, "", name)?;
            let ns = util::s(&volume, "/spec/claimRef/namespace");
            let name = util::s(&volume, "/spec/claimRef/name");
            let claim = api.get_object("", "persistentvolumeclaims", ns, name)?;
            (util::claim_bound_to_volume(&claim, &volume)
                && on_node(Some(ns), &|pod| references_claim(pod, name, Some(&claim)))).then_some(volume)
        }
        "nodes" if namespace.is_empty() && name == node => api.get_object("", resource, "", node),
        "runtimeclasses" if namespace.is_empty() => {
            on_node(None, &|pod| util::s(pod, "/spec/runtimeClassName") == name)
                .then(|| api.get_object("node.k8s.io", resource, "", name)).flatten()
        }
        "token" => {
            let request: Value = serde_json::from_str(name).ok()?;
            let pod = api.get_object("", "pods", namespace, request.get("pod")?.as_str()?)?;
            let account = service_account(&pod);
            if !assigned(&pod) || request["sa"].as_str() != Some(account)
                || scoped.as_ref().is_some_and(|requested| util::uid(requested) != util::uid(&pod))
            {
                return None;
            }
            let audience = request.get("audience").and_then(Value::as_str).unwrap_or_default();
            let expiration = token_lifetime(&request);
            if !allows_token_projection(&pod, audience, expiration) {
                return None;
            }
            api.mint_agent_token(&pod, account, audience, expiration)
                .map(|token| json!({"token": token}))
        }
        _ => None,
    })();
    let denied = object.is_none();
    (object, denied)
}

fn array_at<'a>(object: &'a Value, path: &str) -> &'a [Value] {
    object.pointer(path).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

pub(in crate::kube) fn projections<'a>(pod: &'a Value, field: &'a str) -> impl Iterator<Item = &'a Value> {
    array_at(pod, "/spec/volumes").iter()
        .flat_map(|volume| array_at(volume, "/projected/sources"))
        .filter_map(move |source| source.get(field))
}

pub(super) fn service_account(pod: &Value) -> &str {
    match util::s(pod, "/spec/serviceAccountName") {
        "" => "default",
        name => name,
    }
}

pub(crate) fn allows_token_projection(pod: &Value, audience: &str, expiration: i64) -> bool {
    projections(pod, "serviceAccountToken").any(|projection|
        util::s(projection, "/audience") == audience && token_lifetime(projection) == expiration)
}

fn token_lifetime(value: &Value) -> i64 {
    value.get("expirationSeconds").and_then(Value::as_i64)
        .unwrap_or(crate::kube::sa_token::PROJECTED_TOKEN_LIFETIME)
}

fn references_claim(pod: &Value, name: &str, claim: Option<&Value>) -> bool {
    use crate::kube::controllers::ephemeral_volume;
    !name.is_empty() && array_at(pod, "/spec/volumes").iter().any(|volume| {
        util::s(volume, "/persistentVolumeClaim/claimName") == name
            || (ephemeral_volume::name(pod, volume).as_deref() == Some(name)
                && claim.is_some_and(|claim| ephemeral_volume::owned(pod, claim)))
    })
}

fn references_object(pod: &Value, resource: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if super::volumes::uses_object(pod, resource, name)
        || (resource == "secrets" && array_at(pod, "/spec/imagePullSecrets")
            .iter().any(|secret| util::s(secret, "/name") == name))
    {
        return true;
    }
    let (from, key) = if resource == "secrets" {
        ("/secretRef/name", "/valueFrom/secretKeyRef/name")
    } else {
        ("/configMapRef/name", "/valueFrom/configMapKeyRef/name")
    };
    ["/spec/containers", "/spec/initContainers", "/spec/ephemeralContainers"].iter()
        .flat_map(|path| array_at(pod, path))
        .any(|c| array_at(c, "/envFrom").iter().any(|e| util::s(e, from) == name)
            || array_at(c, "/env").iter().any(|e| util::s(e, key) == name))
}

/// The trust bundles a `clusterTrustBundle` projection selects:
/// `{"bundles": [trustBundle, ...]}`.
fn trust_bundles(api: &ApiState, projection: &Value) -> Value {
    let bundles: Vec<Value> = if let Some(name) = projection.get("name").and_then(Value::as_str) {
        api.get_object(certificates::GROUP, "clustertrustbundles", "", name).into_iter().collect()
    } else {
        let signer = util::s(projection, "/signerName");
        // No selector selects nothing; an empty one everything.
        let Some(selector) = crate::kube::selector::LabelSelector::from_object(projection.get("labelSelector")) else {
            return json!({"bundles": []});
        };
        let (all, _) = api.store().list(certificates::GROUP, "clustertrustbundles", None);
        all.into_iter().filter(|b| util::s(b, "/spec/signerName") == signer && selector.matches(b)).collect()
    };
    json!({"bundles": bundles.iter().map(|b| util::s(b, "/spec/trustBundle")).collect::<Vec<_>>()})
}

/// Label on the PodCertificateRequests the node agent makes: which
/// projection (`<volume>-<source index>`) of the pod it is for.
pub const PCR_SOURCE_LABEL: &str = "litek8s.dev/pod-certificate-source";

/// Create the PodCertificateRequest for a pod of `node`, filling in the
/// pod, service account and node identities from the store (an agent can
/// only ask for its own pods), owned by the pod. Earlier finished requests
/// of the same projection are removed.
fn create_pcr(api: &ApiState, node: &str, ns: &str, request: &str, scoped: Option<&Value>, fence: &CommitFence) -> Result<Value, String> {
    let req: Value = serde_json::from_str(request).map_err(|e| format!("bad request: {e}"))?;
    let pod_name = util::s(&req, "/podName");
    let pod = api.get_object("", "pods", ns, pod_name).ok_or_else(|| format!("pod {ns}/{pod_name} not found"))?;
    if util::s(&pod, "/spec/nodeName") != node || !util::is_active(&pod)
        || scoped.is_some_and(|requested| util::uid(requested) != util::uid(&pod))
    {
        return Err("Pod certificate request is outside this agent's current assignment".into());
    }
    let source = util::s(&req, "/source");
    let projection = source.rsplit_once('-')
        .and_then(|(name, index)| Some((name, index.parse::<usize>().ok()?)))
        .and_then(|(name, index)| array_at(&pod, "/spec/volumes").iter()
            .find(|volume| util::s(volume, "/name") == name)
            .and_then(|volume| array_at(volume, "/projected/sources").get(index)))
        .and_then(|source| source.get("podCertificate"))
        .ok_or("Pod certificate request does not match a projection")?;
    if req["signerName"] != projection["signerName"]
        || req["maxExpirationSeconds"] != projection["maxExpirationSeconds"]
        || req["unverifiedUserAnnotations"] != projection["userAnnotations"]
    {
        return Err("Pod certificate request does not match its projection".into());
    }
    let sa_name = service_account(&pod);
    let sa = api.get_object("", "serviceaccounts", ns, sa_name).ok_or_else(|| format!("serviceaccount {ns}/{sa_name} not found"))?;
    let node_obj = api.get_object("", "nodes", "", node).ok_or_else(|| format!("node {node} not found"))?;
    let pod_uid = util::uid(&pod);
    let (existing, _) = api.store().list(certificates::GROUP, "podcertificaterequests", Some(ns));
    for old in existing.iter().filter(|p| {
        util::s(p, "/spec/podUID") == pod_uid && util::s(p, &format!("/metadata/labels/{}", PCR_SOURCE_LABEL.replace('/', "~1"))) == source
    }) {
        if certificates::pcr_outcome(old) != Ok(None) {
            let mut cleanup = fence.clone();
            if cleanup.guard.is_some() && let Some(rv) = crate::kube::store::resource_version(&pod) {
                let key = crate::kube::store::ObjectKey::new("", "pods", ns, pod_name);
                cleanup.guards.push(RevisionGuard { key, rv });
            }
            let _ = api.delete_worker_pcr(old, cleanup);
        }
    }
    let mut spec = json!({
        "signerName": req["signerName"],
        "podName": pod_name,
        "podUID": pod_uid,
        "serviceAccountName": sa_name,
        "serviceAccountUID": util::uid(&sa),
        "nodeName": node,
        "nodeUID": util::uid(&node_obj),
        "stubPKCS10Request": req["stubPKCS10Request"],
    });
    for field in ["maxExpirationSeconds", "unverifiedUserAnnotations"] {
        if let Some(v) = req.get(field).filter(|v| !v.is_null()) {
            spec[field] = v.clone();
        }
    }
    let pcr = json!({
        "apiVersion": "certificates.k8s.io/v1",
        "kind": "PodCertificateRequest",
        "metadata": {
            "generateName": format!("{pod_name}-"),
            "namespace": ns,
            "labels": {PCR_SOURCE_LABEL: source},
            "ownerReferences": [{"apiVersion": "v1", "kind": "Pod", "name": pod_name, "uid": pod_uid, "controller": false, "blockOwnerDeletion": false}],
        },
        "spec": spec,
    });
    let pod_revision = crate::kube::store::resource_version(&pod).ok_or("Pod revision unavailable")?;
    let pod_key = crate::kube::store::ObjectKey::new("", "pods", ns, pod_name);
    api.create_object_fenced(certificates::GROUP, "podcertificaterequests", Some(ns), pcr,
        Some((pod_key, pod_revision)), fence.clone()).map_err(|error| error.message)
}

/// (name, image) of containers whose running instance is new in `status`.
fn newly_started(pod: &Value, status: &Value) -> Vec<(String, String)> {
    let started = |st: &Value, name: &str| -> Option<String> {
        ["containerStatuses", "initContainerStatuses", "ephemeralContainerStatuses"]
            .iter()
            .flat_map(|f| st.get(*f).and_then(Value::as_array).cloned().unwrap_or_default())
            .find(|c| util::s(c, "/name") == name)
            .and_then(|c| c.pointer("/state/running/startedAt").and_then(Value::as_str).map(str::to_string))
    };
    let old = pod.get("status").cloned().unwrap_or_default();
    ["containerStatuses", "initContainerStatuses", "ephemeralContainerStatuses"]
        .iter()
        .flat_map(|f| status.get(*f).and_then(Value::as_array).cloned().unwrap_or_default())
        .filter_map(|c| {
            let name = util::s(&c, "/name").to_string();
            let now = started(status, &name)?;
            (started(&old, &name).as_deref() != Some(now.as_str())).then(|| (name, util::s(&c, "/image").to_string()))
        })
        .collect()
}

/// The kubelet's warnings for container back-off, pull and creation
/// failures, from the change between `pod`'s status and `status`:
/// (type, reason, message). A container already waiting for the same reason
/// is only reported again after another restart.
fn waiting_events(pod: &Value, status: &Value) -> Vec<(&'static str, &'static str, String)> {
    const FIELDS: [&str; 3] = ["containerStatuses", "initContainerStatuses", "ephemeralContainerStatuses"];
    let statuses = |st: &Value| -> Vec<Value> { FIELDS.iter().flat_map(|f| st.get(*f).and_then(Value::as_array).cloned().unwrap_or_default()).collect() };
    let old = statuses(&pod.get("status").cloned().unwrap_or_default());
    let (ns, name, uid) = (util::s(pod, "/metadata/namespace"), util::name(pod), util::uid(pod));
    let mut out = Vec::new();
    for c in statuses(status) {
        let cname = util::s(&c, "/name");
        let reason = util::s(&c, "/state/waiting/reason");
        let before = old.iter().find(|o| util::s(o, "/name") == cname);
        let same = before.is_some_and(|o| util::s(o, "/state/waiting/reason") == reason && o.get("restartCount") == c.get("restartCount"));
        if reason.is_empty() || same {
            continue;
        }
        let image = util::s(&c, "/image");
        let message = util::s(&c, "/state/waiting/message");
        match reason {
            "CrashLoopBackOff" => out.push(("Warning", "BackOff", format!("Back-off restarting failed container {cname} in pod {name}_{ns}({uid})"))),
            "CreateContainerError" | "CreateContainerConfigError" => {
                let detail = if message.is_empty() { reason } else { message };
                out.push(("Warning", "Failed", format!("Error: {detail}")));
            }
            "ErrImagePull" => {
                out.push(("Warning", "Failed", format!("Failed to pull image \"{image}\": {message}")));
                out.push(("Warning", "Failed", "Error: ErrImagePull".to_string()));
            }
            "ImagePullBackOff" => {
                out.push(("Normal", "BackOff", format!("Back-off pulling image \"{image}\"")));
                out.push(("Warning", "Failed", "Error: ImagePullBackOff".to_string()));
            }
            _ => {}
        }
    }
    out
}

/// Derive events from committed transitions, including across worker reconnects.
fn resize_event(pod: &Value, status: &Value) -> Option<(&'static str, &'static str, String)> {
    fn active(status: &Value) -> Option<&Value> {
        status["conditions"].as_array()?.iter().find(|c| {
            c["status"] == "True" && matches!(util::s(c, "/type"), "PodResizePending" | "PodResizeInProgress")
        })
    }
    let prior = active(&pod["status"]);
    let current = active(status);
    let generation = status.get("observedGeneration")?;
    if generation != &pod["metadata"]["generation"] || util::is_deleting(pod) {
        return None;
    }
    if let Some(c) = current {
        if prior.is_some_and(|old| ["type", "reason", "observedGeneration"].iter().all(|key| old[*key] == c[*key])) {
            return None;
        }
        let (kind, reason) = match util::s(c, "/reason") {
            "Deferred" => ("Warning", "ResizeDeferred"),
            "Infeasible" => ("Warning", "ResizeInfeasible"),
            "Error" => ("Warning", "ResizeError"),
            _ => ("Normal", "ResizeStarted"),
        };
        let message = c["message"].as_str().filter(|message| !message.is_empty())
            .map(str::to_owned).unwrap_or_else(|| format!("Pod resize started for generation {generation}"));
        return Some((kind, reason, message));
    }
    if prior?["type"] == "PodResizeInProgress" && status["phase"] == "Running"
        && crate::kube::resize::resources_equal(&status["resources"], &pod["spec"]["resources"])
    {
        return Some(("Normal", "ResizeCompleted", format!("Pod resize completed for generation {generation}")));
    }
    None
}

/// Replace only node-owned conditions. Controllers can update readiness
/// gates independently, even while this report is in flight.
fn apply_pod_status(api: &ApiState, node: &str, ns: &str, name: &str, uid: &str, reported: Value, fence: &CommitFence) {
    for _ in 0..8 {
        let Some(pod) = api.get_object("", "pods", ns, name) else { return };
        if util::uid(&pod) != uid || util::s(&pod, "/spec/nodeName") != node || !reported.is_object() {
            return;
        }
        let mut status = reported.clone();
        let observed = status.get("observedGeneration").and_then(Value::as_i64).filter(|&generation| generation > 0);
        let previous = pod.pointer("/status/observedGeneration").and_then(Value::as_i64).unwrap_or(0);
        if observed.is_some_and(|generation| generation < previous) {
            return;
        }
        let mut conditions: Vec<Value> = util::conditions_of(&pod)
            .into_iter()
            .filter(|c| !matches!(util::s(c, "/type"),
                "PodReadyToStartContainers" | "Initialized" | "Ready" | "ContainersReady"
                | "PodResizePending" | "PodResizeInProgress" | "AllContainersRestarting"))
            .collect();
        if let Some(generation) = observed
            && let Some(scheduled) = conditions.iter_mut().find(|condition| condition["type"] == "PodScheduled")
        {
            scheduled["observedGeneration"] = json!(generation);
        }
        for c in status.get("conditions").and_then(Value::as_array).cloned().unwrap_or_default() {
            if !conditions.iter().any(|k| k["type"] == c["type"]) {
                conditions.push(c);
            }
        }
        status["conditions"] = json!(conditions);
        if status.get("qosClass").is_none() {
            if let Some(q) = pod.pointer("/status/qosClass") {
                status["qosClass"] = q.clone();
            }
        }
        if let Some(claims) = pod.pointer("/status/resourceClaimStatuses") {
            status["resourceClaimStatuses"] = claims.clone();
        }
        crate::kube::resize::preserve_allocations(&pod, &mut status);
        let started = newly_started(&pod, &status);
        let waiting = waiting_events(&pod, &status);
        let mut updated = pod.clone();
        updated["status"] = status.clone();
        match api.update_status_guarded("", "pods", updated, fence.clone()) {
            Ok(_) => {
                // The kubelet's events for containers that just started
                // (counted: a crash loop repeats them).
                for (name, image) in started {
                    util::record_event_counted_fenced(api, &pod, "Normal", "Pulled", &format!("Container image \"{image}\" already present on machine"), "kubelet", &fence);
                    util::record_event_counted_fenced(api, &pod, "Normal", "Created", &format!("Created container: {name}"), "kubelet", &fence);
                    util::record_event_counted_fenced(api, &pod, "Normal", "Started", &format!("Started container {name}"), "kubelet", &fence);
                }
                for (type_, reason, message) in waiting.into_iter().chain(resize_event(&pod, &status)) {
                    util::record_event_counted_fenced(api, &pod, type_, reason, &message, "kubelet", &fence);
                }
                return;
            }
            Err(e) if e.is_conflict() => continue,
            Err(e) if !e.is_not_found() => {
                eprintln!("apiserver: pod status {ns}/{name}: {e}");
                return;
            }
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dra_preassigned_external_claim_blocks_the_worker_before_sandbox_creation() -> Result<()> {
        use super::super::{Agent, AgentConfig, podcert_e2e::{FakeRuntime, eventually}, run_local};
        let root = tempfile::tempdir()?;
        let mut api = ApiState::open(None, "127.0.0.1:6443".into(), false)?;
        api.enable_dra_for_test();
        let api = Arc::new(api);
        let agent = Agent::new(FakeRuntime::default(), AgentConfig {
            node_name: "worker".into(), root_dir: root.path().into(), node: json!({"metadata": {"name": "worker"}}),
            node_ip: "10.0.0.1".into(), devices: Default::default(), enable_csi: false, enable_dra: true,
            service_dataplane: Default::default(),
        });
        tokio::spawn(run_local(api.clone(), agent.clone(), 6443));
        eventually("worker registration", || api.get_object("", "nodes", "", "worker")).await;
        api.create_object("resource.k8s.io", "resourceclaims", Some("default"), json!({
            "metadata": {"name": "card"},
            "spec": {"devices": {"requests": [{"name": "gpu", "deviceClassName": "gpu.example.com"}]}}
        }))?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "consumer"},
            "spec": {"nodeName": "worker", "containers": [{
                "name": "app", "image": "busybox", "resources": {"claims": [{"name": "gpu"}]}
            }], "resourceClaims": [{"name": "gpu", "resourceClaimName": "card"}]}
        }))?;
        let context = |node: &str, uid: &str| {
            let request = json!({"name": "consumer", "uid": uid}).to_string();
            lookup(&api, node, "dra-claim-context", "default", &request, None).0
        };
        let uid = util::uid(&pod);
        assert!(context("other", &uid).is_none());
        assert!(context("worker", "stale").is_none());
        assert_eq!(context("worker", &uid), Some(json!({"error": "Pod has no active DRA allocation"})));
        eventually("DRA preparation failure", || {
            api.store().list("", "events", Some("default")).0.into_iter().find(|event| {
                event["reason"] == "FailedPrepareDynamicResources" && event["involvedObject"]["uid"] == uid
            })
        }).await;
        let current = api.get_object("", "pods", "default", "consumer").unwrap();
        assert_eq!(current["status"]["phase"], "Pending");
        assert!(agent.runtime().sandboxes.lock().unwrap().is_empty());
        assert!(agent.runtime().containers.lock().unwrap().is_empty());
        Ok(())
    }

    #[test]
    fn csi_unstage_hold_outlives_the_deleting_pod_and_server_restart() -> Result<()> {
        use crate::kube::controllers::{csi, local_volume};
        let root = tempfile::tempdir()?;
        let open = || -> Result<_> {
            let mut api = ApiState::open(Some(root.path()), "127.0.0.1:0".into(), false)?;
            api.test_enable_csi();
            Ok(api)
        };
        let api = open()?;
        api.create_object(csi::GROUP, "csidrivers", None, json!({
            "metadata":{"name":"test.csi"}, "spec":{"attachRequired":false}
        }))?;
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata":{"name":"data"}, "spec":{"storageClassName":"","accessModes":["ReadWriteOnce"],
                "resources":{"requests":{"storage":"1Gi"}}}
        }))?;
        let pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata":{"name":"disk"}, "spec":{"capacity":{"storage":"1Gi"},"accessModes":["ReadWriteOnce"],
                "csi":{"driver":"test.csi","volumeHandle":"handle"}}
        }))?;
        let pv_uid = util::uid(&pv);
        csi::bind(&api, &claim, pv)?;
        let create = |api: &ApiState| api.create_object("", "pods", Some("default"), json!({
            "metadata":{"name":"consumer"}, "spec":{"nodeName":"worker",
                "containers":[{"name":"app","image":"busybox"}],
                "volumes":[{"name":"disk","persistentVolumeClaim":{"claimName":"data"}}]}
        }));
        let pod = create(&api)?;
        csi::reconcile_volume(&api, "disk")?;
        let request = |api: &ApiState, node: &str, action: Value| {
            let report = json!({"pod_uid":util::uid(&pod), "pv_uid":pv_uid, "driver":"test.csi",
                "handle":"handle", "action":action});
            lookup(api, node, "csi-stage-cleanup", "", &report.to_string(), None).0
        };
        let hold = json!({"hold":"disk"});
        let release = json!({"release":"disk"});
        assert_ne!(request(&api, "worker", hold.clone()), Some(json!(true)));
        api.delete_named("", "pods", "default", "consumer")?;
        assert_ne!(request(&api, "other", hold.clone()), Some(json!(true)));
        let mut driver = api.get_object(csi::GROUP, "csidrivers", "", "test.csi").unwrap();
        driver["spec"]["attachRequired"] = json!(true);
        let mut driver = api.update_object(csi::GROUP, "csidrivers", driver)?;
        assert_ne!(request(&api, "worker", hold.clone()), Some(json!(true)));
        driver["spec"]["attachRequired"] = json!(false);
        api.update_object(csi::GROUP, "csidrivers", driver)?;
        assert_eq!(request(&api, "worker", json!("probe")), Some(json!("disk")));
        assert_eq!(request(&api, "worker", hold.clone()), Some(json!(true)));
        assert!(api.get_object("", "pods", "default", "consumer").is_none());
        drop(api);

        let api = open()?;
        csi::reconcile_volume(&api, "disk")?;
        let mut other = pod["spec"].clone();
        other["nodeName"] = json!("other");
        let foreign = api.create_object("", "pods", Some("default"), json!({
            "metadata":{"name":"other"}, "spec":other
        }))?;
        csi::reconcile_volume(&api, "disk")?;
        let held = api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert!(!csi::publication_authorizes(&held, &foreign, &claim, "other"));
        api.delete_named("", "pods", "default", "other")?;
        api.finish_pod_deletion("other", "default", "other", &util::uid(&foreign), true, false);
        let replacement = create(&api)?;
        assert_ne!(util::uid(&pod), util::uid(&replacement));
        csi::reconcile_volume(&api, "disk")?;
        let volume = || api.get_object("", "persistentvolumes", "", "disk").unwrap();
        assert!(csi::publication_authorizes(&volume(), &replacement, &claim, "worker"));
        assert!(!csi::publication_authorizes(&volume(), &pod, &claim, "worker"));
        api.delete_named("", "pods", "default", "consumer")?;
        api.finish_pod_deletion("worker", "default", "consumer", &util::uid(&replacement), true, false);
        api.delete_named("", "persistentvolumeclaims", "default", "data")?;
        request(&api, "other", release.clone());
        local_volume::reconcile_claim(&api, "default", "data")?;
        csi::reconcile_volume(&api, "disk")?;
        assert!(api.get_object("", "persistentvolumeclaims", "default", "data").is_some());
        assert_eq!(volume()["status"]["phase"], "Bound");
        assert_eq!(request(&api, "worker", release.clone()), Some(json!(true)));
        assert_eq!(request(&api, "worker", release), Some(json!(true)));
        assert_ne!(request(&api, "worker", hold), Some(json!(true)));
        local_volume::reconcile_claim(&api, "default", "data")?;
        assert!(api.get_object("", "persistentvolumeclaims", "default", "data").is_none());
        csi::reconcile_volume(&api, "disk")?;
        assert_eq!(volume()["status"]["phase"], "Released");
        Ok(())
    }

    #[tokio::test]
    async fn csi_attachment_exhaustion_requires_live_scoped_typed_evidence() -> Result<()> {
        use crate::kube::{controllers::csi, server::{Req, route}, store::ObjectKey};
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.test_enable_csi();
        let api = Arc::new(api);
        let node = api.create_object("", "nodes", None, json!({"metadata":{"name":"worker"}}))?;
        super::super::csi::server::update_node(&api, "worker", Some(&util::uid(&node)), &[
            super::super::csi::DriverReport {
                name:"test.csi".into(), node_id:"work".into(), max_volumes:0, topology:Default::default(),
            }
        ], &Default::default())?;
        let mut driver = api.create_object(csi::GROUP, "csidrivers", None, json!({
            "metadata":{"name":"test.csi"}, "spec":{"attachRequired":true, "nodeAllocatableUpdatePeriodSeconds":10}
        }))?;
        let claim = api.create_object("", "persistentvolumeclaims", Some("default"), json!({
            "metadata":{"name":"data"}, "spec":{"storageClassName":"","accessModes":["ReadWriteOnce"],
                "resources":{"requests":{"storage":"1Gi"}}}
        }))?;
        let pv = api.create_object("", "persistentvolumes", None, json!({
            "metadata":{"name":"disk"}, "spec":{"capacity":{"storage":"1Gi"},"accessModes":["ReadWriteOnce"],
                "csi":{"driver":"test.csi","volumeHandle":"handle"}}
        }))?;
        csi::bind(&api, &claim, pv)?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata":{"name":"consumer"}, "spec":{"nodeName":"worker",
                "containers":[{"name":"app","image":"busybox","volumeMounts":[{"name":"disk","mountPath":"/data"}]}],
                "volumes":[{"name":"disk","persistentVolumeClaim":{"claimName":"data"}}]}
        }))?;
        csi::reconcile_volume(&api, "disk")?;
        let identity = PodIdentity::of(&pod);
        let query = |who| lookup_for_session(&api, "worker", Some(&util::uid(&node)), "csi-attachment-exhausted",
            "default", "consumer", who, &CommitFence::default()).0;
        let exhausted = || query(Some(&identity)) == Some(json!(true));
        let attachment = api.store().list(csi::GROUP, "volumeattachments", None).0.pop().unwrap();
        let name = util::name(&attachment);
        let path = format!("/apis/storage.k8s.io/v1/volumeattachments/{name}/status");
        let patch = async |status: Value| -> Result<()> {
            let req = Req::for_test(hyper::Method::PATCH, "", "application/merge-patch+json",
                &serde_json::to_vec(&json!({"status":status}))?);
            assert!(route(&api, &path, &req, None).await?.status().is_success());
            Ok(())
        };
        patch(json!({"attachError":{"message":"rpc error: code = ResourceExhausted"}})).await?;
        assert!(!exhausted());
        patch(json!({"attachError":{"errorCode":8}})).await?;
        let current = || api.get_object(csi::GROUP, "volumeattachments", "", &name).unwrap();
        assert_eq!(current()["status"]["attachError"]["errorCode"], 8);
        assert!(exhausted());
        assert!(query(None).is_none());
        let mut stale = PodIdentity::of(&pod);
        stale.uid = "old".into();
        assert!(query(Some(&stale)).is_none());
        patch(json!({"attached":true})).await?;
        assert!(!exhausted());
        patch(json!({"attached":false,"attachError":null,"detachError":{"errorCode":8}})).await?;
        assert!(!exhausted());
        patch(json!({"attachError":{"errorCode":8}})).await?;
        assert!(exhausted());
        let key = ObjectKey::new(csi::GROUP, "volumeattachments", "", &name);
        let original = current();
        for (field, value) in [
            ("/status/attachError/errorCode", json!("8")), ("/status/attachError/errorCode", json!(14)),
            ("/status/attached", json!("false")), ("/spec/nodeName", json!("other")),
            ("/spec/attacher", json!("other.csi")), ("/spec/source/persistentVolumeName", json!("other")),
            ("/metadata/annotations/storage.litek8s.dev~1pv-uid", json!("other")),
            ("/metadata/annotations/storage.litek8s.dev~1claim-binding", json!("default/data/other")),
            ("/metadata/annotations/storage.litek8s.dev~1pod-uids", json!("other")),
        ] {
            let mut wrong = original.clone();
            *wrong.pointer_mut(field).unwrap_or_else(|| panic!("missing {field}")) = value;
            api.store().update(key.clone(), wrong, None).unwrap();
            assert!(!exhausted(), "{field}");
        }
        api.store().update(key.clone(), original.clone(), None).unwrap();
        assert!(exhausted());
        let mut stale = original.clone();
        stale["metadata"]["deletionTimestamp"] = json!("2026-01-01T00:00:00Z");
        api.store().update(key.clone(), stale, None).unwrap();
        assert!(!exhausted());
        api.store().update(key, original.clone(), None).unwrap();
        let duplicate = ObjectKey::new(csi::GROUP, "volumeattachments", "", "duplicate");
        let mut other = original;
        other["metadata"]["name"] = json!("duplicate");
        other["metadata"]["uid"] = json!("duplicate");
        api.store().create(duplicate.clone(), other).unwrap();
        assert!(!exhausted());
        api.store().delete(&duplicate, None).unwrap();
        assert!(exhausted());
        let pod_key = ObjectKey::new("", "pods", "default", "consumer");
        let protected = api.get_object("", "pods", "default", "consumer").unwrap();
        let mut unused = protected.clone();
        unused["spec"]["containers"][0]["volumeMounts"] = json!([]);
        api.store().update(pod_key.clone(), unused, None).unwrap();
        assert!(!exhausted());
        api.store().update(pod_key, protected, None).unwrap();
        for period in [Value::Null, json!(0), json!(9), json!(10)] {
            driver["spec"]["nodeAllocatableUpdatePeriodSeconds"] = period.clone();
            driver = api.update_object(csi::GROUP, "csidrivers", driver)?;
            assert_eq!(exhausted(), period == 10);
        }
        driver["spec"]["attachRequired"] = json!(false);
        api.update_object(csi::GROUP, "csidrivers", driver)?;
        assert!(!exhausted());
        Ok(())
    }

    #[test]
    fn ephemeral_claim_lookup_requires_the_pod_controller_uid() -> Result<()> {
        use crate::kube::store::ObjectKey;
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let pod = json!({
            "apiVersion":"v1","kind":"Pod","metadata":{"name":"job","namespace":"default","uid":"current"},
            "spec":{"nodeName":"worker","volumes":[{"name":"data","ephemeral":{"volumeClaimTemplate":{"spec":{}}}}]}
        });
        api.store().create(ObjectKey::new("", "pods", "default", "job"), pod.clone()).unwrap();
        let key = ObjectKey::new("", "persistentvolumeclaims", "default", "job-data");
        let mut claim = api.store().create(key.clone(), json!({
            "metadata":{"name":"job-data","namespace":"default","uid":"claim",
                "annotations":{"pv.kubernetes.io/bind-completed":"yes"}},
            "spec":{"volumeName":"disk"},"status":{"phase":"Bound"}
        })).unwrap();
        api.store().create(ObjectKey::new("", "persistentvolumes", "", "disk"), json!({
            "metadata":{"name":"disk"},
            "spec":{"claimRef":{"name":"job-data","namespace":"default","uid":"claim"}}
        })).unwrap();
        let check = |allowed| {
            assert_eq!(lookup(&api, "worker", "persistentvolumeclaims", "default", "job-data", None).0.is_some(), allowed);
            assert_eq!(lookup(&api, "worker", "persistentvolumes", "", "disk", None).0.is_some(), allowed);
        };
        check(false);
        for (uid, controller, allowed) in [("old", true, false), ("current", false, false), ("current", true, true)] {
            let mut owner = util::owner_ref(&pod);
            owner["uid"] = json!(uid);
            owner["controller"] = json!(controller);
            claim["metadata"]["ownerReferences"] = json!([owner]);
            claim = api.store().update(key.clone(), claim, None).unwrap();
            check(allowed);
        }
        Ok(())
    }

    #[tokio::test]
    async fn metrics_retire_evicted_ids_and_release_capacity_under_churn() -> Result<()> {
        use crate::kube::agent::{Link, obs::MetricSender};
        use crate::obs::tsdb::{Matcher, now_ms};

        async fn receive(frame: Frame, obs: &Obs, ids: &mut HashMap<u32, Option<u32>>) -> Result<()> {
            let mut wire = Vec::new();
            write_frame(&mut wire, &frame).await?;
            let Some(Frame::Control(Message::Metrics { ts, series, values, retired })) = read_frame(&mut wire.as_slice()).await? else {
                bail!("missing metrics frame");
            };
            ingest_metrics(obs, "worker", ids, ts, series, values, &retired);
            Ok(())
        }

        let obs = Obs::open(Default::default())?;
        let mut ids = HashMap::new();
        let mut sender = MetricSender::default();
        let (tx, mut rx) = mpsc::channel(1);
        let link = Arc::new(Link::new(tx));
        let sample = |i, v| (vec![("__name__".into(), "load".into()), ("pod".into(), format!("p{i}"))], v);
        let start = now_ms() - 60_000;
        sender.send(link.clone(), start, (0..512).map(|i| sample(i, 1.)).collect()).await;
        receive(rx.try_recv()?, &obs, &mut ids).await?;
        assert_eq!(ids.len(), 512);
        let capacity = ids.capacity();
        let active = ids[&0];
        assert!(active.is_some());

        sender.send(link.clone(), start + 10_000, vec![sample(0, 2.)]).await;
        receive(rx.try_recv()?, &obs, &mut ids).await?;
        assert_eq!(ids, HashMap::from([(0, active)]));
        assert!(ids.capacity() < capacity / 2);

        // The surviving ID still works without its labels. A returning pod
        // announces a fresh ID, leaving its old mapping retired.
        sender.send(link, start + 20_000, vec![sample(0, 3.), sample(1, 4.)]).await;
        receive(rx.try_recv()?, &obs, &mut ids).await?;
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[&0], active);
        assert!(!ids.contains_key(&1));

        // A malformed retirement must not discard the same batch's value.
        ingest_metrics(&obs, "worker", &mut ids, start + 30_000, vec![], vec![(0, 5.)], &[0]);
        assert!(!ids.contains_key(&0));
        let live = obs.db.select(&[Matcher::eq("pod", "p0")], start, start + 30_000, 10_000)?;
        assert_eq!(live[0].samples, [(start, 1.), (start + 10_000, 2.), (start + 20_000, 3.), (start + 30_000, 5.)]);
        Ok(())
    }

    #[tokio::test]
    async fn dropping_streams_on_a_full_connection_delivers_each_cancel_after_its_open() -> Result<()> {
        let hub = AgentHub::default();
        let (tx, rx) = mpsc::channel(2);
        let cancels = Arc::new(PendingCancels::default());
        let (replaced, _replacement) = tokio::sync::oneshot::channel();
        hub.nodes.lock().unwrap().insert("n1".into(), NodeConn {
            id: 1, features: Vec::new(), tx, cancels: Arc::downgrade(&cancels), replaced, streams: Arc::default(),
        });
        let request = |stream| Message::PortForward { stream, pod_uid: "pod".into(), port: 80 };
        let first = hub.open_stream("n1", request).await?;
        let second = hub.open_stream("n1", request).await?;
        assert_eq!(rx.capacity(), 0);
        // Abandoning an open blocked on the same queue creates no extra ID.
        tokio::select! {
            biased;
            _ = hub.open_stream("n1", request) => panic!("open did not wait for capacity"),
            _ = std::future::ready(()) => {}
        }
        assert_eq!(hub.stream_count(), 2);
        let ids = [first.id, second.id];
        drop((first, second));
        assert_eq!(hub.stream_count(), 0);

        let (mut agent, server) = tokio::io::duplex(1024);
        let writer = tokio::spawn(write_frames(server, rx, cancels));
        // Keep the connection open without any subsequent frames to wake it.
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            for id in ids {
                assert!(matches!(read_frame(&mut agent).await?, Some(Frame::Control(Message::PortForward { stream, .. })) if stream == id));
            }
            for id in ids {
                assert!(matches!(read_frame(&mut agent).await?, Some(Frame::Control(Message::Cancel { stream })) if stream == id));
            }
            drop(hub);
            writer.await??;
            assert!(read_frame(&mut agent).await?.is_none());
            Ok::<_, anyhow::Error>(())
        }).await.context("waiting for queued stream cancellations")?
    }

    #[test]
    fn only_namespaces_with_remaining_pods_stay_in_the_feed() {
        let mut namespaces = HashMap::from([("shop".into(), 2), ("other".into(), 1)]);
        remove_namespace_pod(&mut namespaces, "shop");
        assert_eq!(namespaces["shop"], 1);
        remove_namespace_pod(&mut namespaces, "shop");
        assert_eq!(namespaces, HashMap::from([("other".into(), 1)]));
    }

    #[test]
    fn readiness_gates_survive_node_reports_and_follow_status_patches() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "app"}, "spec": {
                "containers": [{"name": "app", "image": "busybox"}],
                "readinessGates": [{"conditionType": "example.org/a"}, {"conditionType": "example.org/b"}]
            }
        }))?;
        let uid = util::uid(&api.bind_scheduled_pod(pod, "worker")?);
        let current = || api.get_object("", "pods", "default", "app").unwrap();
        let report = |ready: bool| {
            let status = if ready { "True" } else { "False" };
            apply_pod_status(&api, "worker", "default", "app", &uid, json!({
                "phase": "Running", "conditions": [
                    {"type": "Ready", "status": status, "lastTransitionTime": "2020-01-01T00:00:00Z"},
                    {"type": "ContainersReady", "status": status}
                ],
            }), &CommitFence::default());
            current()
        };
        let patch = |kind: &str, status: &str| {
            let mut pod = current();
            crate::kube::patch::strategic_merge_patch(&mut pod, &json!({
                "status": {"conditions": [{"type": kind, "status": status}]}
            }));
            api.update_status("", "pods", pod)
        };

        let initial = report(true);
        assert!(util::condition_true(&initial, "ContainersReady"));
        let ready = util::condition(&initial, "Ready").unwrap();
        assert_eq!(ready["status"], "False");
        assert_eq!(ready["reason"], "ReadinessGatesNotReady");
        assert!(util::s(ready, "/message").contains("example.org/a"));
        assert!(!util::is_ready(&patch("example.org/a", "True")?));
        let refreshed = report(true);
        assert!(util::condition_true(&refreshed, "example.org/a"));
        assert_eq!(util::condition(&refreshed, "Ready").unwrap()["lastTransitionTime"], ready["lastTransitionTime"]);
        assert!(util::is_ready(&patch("example.org/b", "True")?));
        let open = report(true);
        assert!(util::is_ready(&open));
        assert!(util::condition(&open, "Ready").unwrap().get("reason").is_none());
        assert!(!util::is_ready(&patch("example.org/a", "False")?));
        assert!(!util::is_ready(&report(true)));
        assert!(!util::is_ready(&patch("example.org/a", "Unknown")?));
        assert!(!util::is_ready(&report(false)));
        assert!(!util::is_ready(&patch("example.org/a", "True")?));
        assert!(util::is_ready(&report(true)));
        Ok(())
    }

    #[test]
    fn pod_readiness_during_grace_survives_until_the_assigned_agent_confirms_exit() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let node = api.create_object("", "nodes", None, json!({"metadata":{"name":"worker"}}))?;
        util::write_status(&api, "", "nodes", &node, json!({"conditions":[{"type":"Ready","status":"True"}]}))?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata":{"name":"app"}, "spec":{"nodeName":"worker","terminationGracePeriodSeconds":60,
                "containers":[{"name":"app","image":"busybox"}]}
        }))?;
        let uid = util::uid(&pod);
        let report = |ready| apply_pod_status(&api, "worker", "default", "app", &uid, json!({
            "phase":"Running","conditions":[{"type":"Ready","status":ready}]
        }), &CommitFence::default());
        report("True");
        let marked = api.delete_named("", "pods", "default", "app")?;
        let get = || api.get_object("", "pods", "default", "app");
        assert_eq!(marked["metadata"]["deletionGracePeriodSeconds"], 60);
        report("False");
        let mut draining = get().expect("readiness update must not remove a running Pod");
        assert_eq!(draining["status"]["phase"], "Running");
        assert_eq!(util::condition(&draining, "Ready").unwrap()["status"], "False");
        assert_eq!(draining["metadata"]["deletionTimestamp"], marked["metadata"]["deletionTimestamp"]);
        draining["metadata"]["annotations"]["drain"] = json!("in progress");
        api.update_object("", "pods", draining)?;
        api.finish_pod_deletion("other", "default", "app", &uid, false, false);
        api.finish_pod_deletion("worker", "default", "app", "stale", false, false);
        assert!(get().is_some());
        api.finish_pod_deletion("worker", "default", "app", &uid, false, false);
        assert!(get().is_none());
        Ok(())
    }

    #[test]
    fn restart_all_containers_condition_clears_on_next_worker_report() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata":{"name":"app"}, "spec":{"nodeName":"worker","containers":[{"name":"app","image":"busybox"}]}
        }))?;
        let uid = util::uid(&pod);
        for status in ["True", "False"] {
            apply_pod_status(&api, "worker", "default", "app", &uid, json!({
                "phase":"Running","conditions":[{"type":"AllContainersRestarting","status":status}]
            }), &CommitFence::default());
            let current = api.get_object("", "pods", "default", "app").unwrap();
            assert_eq!(util::condition(&current, "AllContainersRestarting").unwrap()["status"], status);
        }
        Ok(())
    }

    #[test]
    fn pod_resize_events_follow_committed_transitions_only() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata":{"name":"app"},"spec":{"containers":[{"name":"app","image":"busybox"}]}
        }))?;
        let bound = api.bind_scheduled_pod(pod, "worker")?;
        let uid = util::uid(&bound);
        let report = |conditions: Value| {
            let status = json!({"phase":"Running", "observedGeneration":1, "conditions":conditions});
            apply_pod_status(&api, "worker", "default", "app", &uid, status, &CommitFence::default());
        };
        let count = |reason: &str| api.store().list("", "events", Some("default")).0.iter()
            .filter(|e| e["reason"] == reason).map(|e| e["count"].as_u64().unwrap_or(1)).sum::<u64>();
        report(json!([]));
        assert_eq!(count("ResizeCompleted"), 0);
        for _ in 0..2 {
            report(json!([{"type":"PodResizePending","status":"True","reason":"Deferred","observedGeneration":1}]));
        }
        assert_eq!(count("ResizeDeferred"), 1);
        report(json!([{"type":"PodResizeInProgress","status":"True","observedGeneration":1}]));
        report(json!([{"type":"PodResizeInProgress","status":"True","reason":"Error","observedGeneration":1,
            "message":"memory limit (10240) below current usage"}]));
        assert_eq!(count("ResizeStarted"), 1);
        assert_eq!(count("ResizeError"), 1);
        assert_eq!(count("ResizeCompleted"), 0);
        report(json!([]));
        report(json!([]));
        assert_eq!(count("ResizeCompleted"), 1);
        Ok(())
    }

    #[test]
    fn pod_observed_generation_keeps_the_newest_report() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let pod = api.create_object("", "pods", Some("default"), json!({
            "metadata": {"name": "app"}, "spec": {"containers": [{"name": "app", "image": "busybox"}]}
        }))?;
        let mut bound = api.bind_scheduled_pod(pod, "worker")?;
        let uid = util::uid(&bound);
        bound["spec"]["activeDeadlineSeconds"] = json!(5000);
        let pod = api.update_object("", "pods", bound)?;
        assert_eq!(pod["metadata"]["generation"], 2);
        util::write_status(&api, "", "pods", &pod, json!({
            "conditions": [{"type": "PodScheduled", "status": "True"}],
        }))?;

        let fence = CommitFence::default();
        apply_pod_status(&api, "worker", "default", "app", &uid, json!({
            "observedGeneration": 2, "phase": "Running",
            "conditions": [{"type": "Ready", "status": "True", "observedGeneration": 2}],
        }), &fence);
        apply_pod_status(&api, "worker", "default", "app", &uid, json!({"observedGeneration": 1, "phase": "Pending"}), &fence);
        let current = api.get_object("", "pods", "default", "app").unwrap();
        assert_eq!(current["status"]["phase"], "Running");

        apply_pod_status(&api, "worker", "default", "app", &uid, json!({
            "phase": "Running", "conditions": [{"type": "Ready", "status": "True"}],
        }), &fence);
        let current = api.get_object("", "pods", "default", "app").unwrap();
        assert_eq!(current["status"]["observedGeneration"], 2);
        for condition in ["PodScheduled", "Ready"] {
            assert_eq!(util::condition(&current, condition).unwrap()["observedGeneration"], 2);
        }
        Ok(())
    }

    #[test]
    fn mounting_agent_reads_current_labels_for_its_own_node() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let advertised = json!({"metadata": {"name": "worker", "labels": {"kubernetes.io/hostname": "worker"}}});
        let mut current = api.create_object("", "nodes", None, advertised.clone()).unwrap();
        api.create_object("", "nodes", None, json!({"metadata": {"name": "other"}})).unwrap();
        current["metadata"]["labels"]["storage.example.com/disk"] = json!("ssd");
        api.update_object("", "nodes", current).unwrap();
        let current = lookup(&api, "worker", "nodes", "", "worker", None).0.unwrap();
        assert_eq!(util::s(&current, "/metadata/name"), "worker");
        assert_eq!(current["metadata"]["labels"]["storage.example.com/disk"], "ssd");
        assert_eq!(advertised["metadata"]["labels"]["storage.example.com/disk"], Value::Null);
        assert!(lookup(&api, "worker", "nodes", "", "other", None).0.is_none());
        assert!(lookup(&api, "worker", "nodes", "default", "worker", None).0.is_none());
    }

    #[tokio::test]
    async fn shared_microvm_group_lookup_uses_the_pods_live_grant() -> Result<()> {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let worker = api.create_object("", "nodes", None, json!({"metadata": {"name": "worker", "labels": {
            (super::super::MICROVM_NODE_LABEL): "true",
        }}}))?;
        util::write_status(&api, "", "nodes", &worker, json!({"allocatable": {"cpu": "750m", "memory": "640Mi"}}))?;
        let other_worker = api.create_object("", "nodes", None, json!({"metadata": {"name": "other"}}))?;
        let node_uid = util::uid(&worker);
        let other_uid = util::uid(&other_worker);
        let namespace = api.create_object("", "namespaces", None, json!({"metadata": {"name": "trusted"}}))?;
        let definition = json!({"handler": "microvm-shared", "metadata": {"name": "shared", "annotations": {
            "litek8s.dev/microvm-shared-namespace-uid": namespace["metadata"]["uid"],
            "litek8s.dev/microvm-shared-cpu": "750m", "litek8s.dev/microvm-shared-memory": "512Mi",
            "litek8s.dev/microvm-shared-idle-seconds": "90",
        }}});
        let class = api.create_object("node.k8s.io", "runtimeclasses", None, definition.clone())?;
        let pod = api.create_object("", "pods", Some("trusted"), json!({
            "metadata": {"name": "app"}, "spec": {"runtimeClassName": "shared", "nodeName": "worker",
                "containers": [{"name": "app", "image": "busybox"}]},
        }))?;
        let identity = PodIdentity::of(&pod);
        let mut stale_pod = identity.clone();
        stale_pod.uid = "previous-incarnation".into();
        let fence = CommitFence::default();
        for (node, uid, name, identity) in [
            ("worker", node_uid.as_str(), "shared", None),
            ("worker", node_uid.as_str(), "shared", Some(&stale_pod)),
            ("worker", "previous-node", "shared", Some(&identity)),
            ("worker", node_uid.as_str(), "unrelated-class", Some(&identity)),
            ("other", other_uid.as_str(), "shared", Some(&identity)),
        ] {
            assert_eq!(lookup_for_session(&api, node, Some(uid), microvm_shared::RESOURCE, "", name, identity, &fence), (None, true));
        }
        let stale_session = CommitFence {
            guard: Some(RevisionGuard { key: ObjectKey::new("", "nodes", "", "worker"), rv: 0 }), ..Default::default()
        };
        assert_eq!(lookup_for_session(&api, "worker", Some(&node_uid), microvm_shared::RESOURCE, "", "shared", Some(&identity), &stale_session), (None, true));

        let read_group = || async {
            let (tx, mut rx) = mpsc::channel(1);
            let streams = Arc::new(Mutex::new(HashMap::new()));
            let request = Message::Get { id: 1, resource: microvm_shared::RESOURCE.into(), namespace: String::new(),
                name: "shared".into(), pod: Some(identity.clone()) };
            handle_message(&api, "worker", Some(&node_uid), &tx, &streams, true, request, &fence).await;
            match rx.try_recv().expect("the hub should reply to the assigned Worker") {
                Frame::Control(Message::GetResult { id: 1, object: Some(object) }) => object,
                _ => panic!("expected a shared microVM descriptor or grant error"),
            }
        };
        let grant = read_group().await;
        assert_eq!(grant["reserved"], false);
        let spec: SharedVmSpec = serde_json::from_value(grant)?;
        let budget = microvm_shared::HostBudget::new(spec.cpu_milli, spec.memory_bytes);
        let report = |budget| record_shared_reservations(&api, "worker", &node_uid,
            &microvm_shared::Reservations::from([(spec.class_uid.clone(), budget)]), &fence);
        report(microvm_shared::HostBudget::new(250, 1));
        assert_eq!(read_group().await["reserved"], false);
        report(budget);
        assert_eq!(read_group().await["reserved"], true);
        assert_eq!(spec, SharedVmSpec { class_uid: util::uid(&class), namespace_uid: util::uid(&namespace),
            cpu_milli: 750, memory_bytes: 512 * 1024 * 1024, idle_seconds: 90 });

        let ns_key = ObjectKey::new("", "namespaces", "", "trusted");
        let mut untrusted = namespace.clone();
        untrusted["metadata"]["labels"]["litek8s.dev/isolation"] = json!("untrusted");
        api.store().update(ns_key.clone(), untrusted, None).expect("simulate a revoked grant");
        assert!(read_group().await["error"].as_str().unwrap().contains("untrusted namespaces"));
        api.store().update(ns_key, namespace, None).expect("restore the trusted Namespace");

        let class_key = ObjectKey::new("node.k8s.io", "runtimeclasses", "", "shared");
        api.store().delete(&class_key, None).expect("remove the granted RuntimeClass");
        assert!(read_group().await["error"].as_str().unwrap().contains("unavailable"));
        let replacement = api.create_object("node.k8s.io", "runtimeclasses", None, definition)?;
        assert_ne!(util::uid(&replacement), spec.class_uid);
        assert!(read_group().await["error"].as_str().unwrap().contains("was not admitted"));
        Ok(())
    }

    #[tokio::test]
    async fn runtime_class_lookup_requires_a_current_ha_read() -> Result<()> {
        use crate::kube::{ha, sa_token::TokenSigner, tls::ServerTls};

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let worker = api.create_object("", "nodes", None, json!({"metadata": {"name": "worker"}}))?;
        let uid = util::uid(&worker);
        api.create_object("node.k8s.io", "runtimeclasses", None, json!({
            "metadata": {"name": "class"}, "handler": "crun",
        }))?;
        let pod = api.store().create(ObjectKey::new("", "pods", "default", "app"), json!({
            "metadata": {"namespace": "default", "name": "app", "uid": "pod"},
            "spec": {"nodeName": "worker", "runtimeClassName": "class"},
        })).expect("seed the assigned Pod");
        let request = |id, resource: &str| Message::Get {
            id,
            resource: resource.into(),
            namespace: String::new(),
            name: "class".into(),
            pod: Some(PodIdentity::of(&pod)),
        };
        let (tx, mut rx) = mpsc::channel(2);
        let streams = Arc::new(Mutex::new(HashMap::new()));
        let fence = CommitFence::default();
        handle_message(&api, "worker", Some(&uid), &tx, &streams, true, request(1, "runtimeclasses"), &fence).await;
        let Some(Frame::Control(Message::GetResult { object: Some(object), .. })) = rx.recv().await else {
            panic!("the assigned worker could not read its RuntimeClass");
        };
        assert_eq!(object["handler"], "crun");

        // A learner with cached objects and no leader cannot prove freshness.
        let dir = tempfile::tempdir()?;
        let tls = ServerTls::load_or_create(None, &TokenSigner::load_or_create(None)?)?;
        let options = ha::Options {
            data_dir: dir.path().into(),
            name: "learner".into(),
            advertise: "127.0.0.1:0".into(),
            advertise_raft: "127.0.0.1:0".into(),
            cluster_init: false,
            join: None,
            peer_tls: None,
        };
        api.attach_ha(ha::Cluster::start(&options, api.store_arc(), tls.ca_pem(), "test", None).await?);
        assert!(api.get_object("node.k8s.io", "runtimeclasses", "", "class").is_some());
        tokio::time::timeout(std::time::Duration::from_secs(12), async {
            tokio::join!(
                handle_message(&api, "worker", Some(&uid), &tx, &streams, true, request(1, "runtimeclasses"), &fence),
                handle_message(&api, "worker", Some(&uid), &tx, &streams, true, request(2, microvm_shared::RESOURCE), &fence),
            );
            let mut ids = BTreeSet::new();
            for _ in 0..2 {
                let Some(Frame::Control(Message::GetResult { id, object: None })) = rx.recv().await else {
                    panic!("a lookup without a fresh read must return no grant or revocation verdict");
                };
                ids.insert(id);
            }
            assert_eq!(ids, BTreeSet::from([1, 2]));
        }).await?;
        Ok(())
    }

    #[test]
    fn each_worker_can_read_only_objects_referenced_by_its_current_pod() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let place = |pod: &str, uid: &str, node: &str, secret: &str| {
            api.store().create(ObjectKey::new("", "pods", "default", pod), json!({
                "metadata": {"name": pod, "namespace": "default", "uid": uid},
                "spec": {"nodeName": node, "volumes": [{"name": "config", "secret": {"secretName": secret}}]},
            })).unwrap()
        };
        for name in ["first-secret", "second-secret", "unreferenced-secret"] {
            api.create_object("", "secrets", Some("default"), json!({"metadata": {"name": name}})).unwrap();
        }
        place("first-pod", "first-uid", "first-worker", "first-secret");
        let second = place("second-pod", "second-uid", "second-worker", "second-secret");
        let read = |node, secret, pod| lookup(&api, node, "secrets", "default", secret, pod).0.is_some();
        let first = PodIdentity { namespace: "default".into(), name: "first-pod".into(), uid: "first-uid".into() };
        let second = PodIdentity::of(&second);
        assert!(read("first-worker", "first-secret", Some(&first)));
        assert!(read("second-worker", "second-secret", Some(&second)));
        assert!(!read("first-worker", "second-secret", Some(&first)));
        assert!(!read("first-worker", "second-secret", Some(&second)));
        assert!(!read("first-worker", "unreferenced-secret", None));
        assert!(!read("second-worker", "first-secret", None));
        let key = ObjectKey::new("", "pods", "default", "first-pod");
        api.store().delete(&key, None).unwrap();
        place("first-pod", "replacement-uid", "first-worker", "first-secret");
        assert!(!read("first-worker", "first-secret", Some(&first)));
        assert!(read("first-worker", "first-secret", None));
    }

    #[tokio::test]
    async fn legacy_reclaim_lookup_waits_for_a_live_holder() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let pv_key = ObjectKey::new("", "persistentvolumes", "", "disk");
        let pod_key = ObjectKey::new("", "pods", "default", "mounting");
        api.store().create(pv_key, json!({
            "metadata": {
                "name": "disk", "uid": "disk-uid", "deletionTimestamp": "2026-12-01T00:00:00Z",
                "finalizers": [local_volume::RECLAIM_FINALIZER],
            },
            "spec": {
                "local": {"path": "/var/lib/litek8s/volumes/disk"},
                "persistentVolumeReclaimPolicy": "Delete",
                "claimRef": {"namespace": "default", "name": "claim"},
                "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                    {"key": "kubernetes.io/hostname", "operator": "In", "values": ["worker"]},
                ]}]}},
            },
        })).unwrap();
        api.store().create(pod_key.clone(), json!({
            "metadata": {"name": "mounting", "namespace": "default"},
            "spec": {
                "nodeName": "worker",
                "volumes": [{"name": "disk", "persistentVolumeClaim": {"claimName": "claim"}}],
            },
        })).unwrap();
        let (tx, mut rx) = mpsc::channel(1);
        let streams = Arc::new(Mutex::new(HashMap::new()));
        for expect_visible in [false, true] {
            handle_message(&api, "worker", None, &tx, &streams, true, Message::Get {
                id: 1, resource: "persistentvolumes".into(), namespace: String::new(), name: "disk".into(), pod: None,
            }, &CommitFence::default()).await;
            let Some(Frame::Control(Message::GetResult { object, .. })) = rx.recv().await else {
                panic!("missing volume lookup response");
            };
            assert_eq!(object.is_some(), expect_visible);
            if !expect_visible {
                api.store().delete(&pod_key, None).unwrap();
            }
        }
    }

    #[test]
    fn run_as_non_root_failures_emit_a_searchable_pod_event() -> anyhow::Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        for (name, user) in [("explicit-root", "0"), ("implicit-root", "")] {
            let mut security = json!({"runAsNonRoot": true});
            if user == "0" {
                security["runAsUser"] = json!(0);
            }
            let pod = api.create_object("", "pods", Some("default"), json!({
                "metadata": {"name": name}, "spec": {"restartPolicy": "Never",
                    "containers": [{"name": "app", "image": "busybox", "securityContext": security}]}
            }))?;
            let uid = util::uid(&api.bind_scheduled_pod(pod, "worker")?);
            let message = crate::kube::agent::runtime::non_root_violation(user).unwrap();
            let status = json!({"phase": "Pending", "containerStatuses": [{
                "name": "app", "restartCount": 0,
                "state": {"waiting": {"reason": "CreateContainerError", "message": message}}
            }]});
            for _ in 0..2 {
                apply_pod_status(&api, "worker", "default", name, &uid, status.clone(), &CommitFence::default());
            }
            // client-go Events.Search uses all four fields, including the Pod UID.
            let selector = crate::kube::selector::FieldSelector::parse(&format!(
                "involvedObject.kind=Pod,involvedObject.namespace=default,involvedObject.name={name},involvedObject.uid={uid}"
            ))?;
            let (events, _) = api.store().list("", "events", Some("default"));
            let mut matches = events.iter().filter(|event| selector.matches(event) && event["reason"] == "Failed");
            let failed = matches.next().expect("Failed event for denied container creation");
            assert_eq!(failed["type"], "Warning");
            assert_eq!(failed["source"]["component"], "kubelet");
            assert_eq!(failed["message"], format!("Error: {message}"));
            assert_eq!(failed["count"], 1);
            assert!(matches.next().is_none());
        }
        Ok(())
    }

    #[test]
    fn back_off_and_pull_failures_become_events_once_per_restart() {
        let pod = |reason: &str, restarts: u64| {
            json!({"metadata": {"namespace": "ns", "name": "p", "uid": "u1"}, "status": {"containerStatuses": [
                {"name": "app", "image": "img:1", "restartCount": restarts, "state": {"waiting": {"reason": reason, "message": "boom"}}}
            ]}})
        };
        let st = |reason: &str, restarts: u64| pod(reason, restarts)["status"].clone();
        let ev = waiting_events(&pod("ContainerCreating", 0), &st("CreateContainerConfigError", 0));
        assert_eq!(ev, vec![("Warning", "Failed", "Error: boom".to_string())]);
        let ev = waiting_events(&pod("ContainerCreating", 0), &st("CrashLoopBackOff", 1));
        assert_eq!(ev, vec![("Warning", "BackOff", "Back-off restarting failed container app in pod p_ns(u1)".to_string())]);
        // Still in back-off, same restart: nothing new. Another restart: again.
        assert!(waiting_events(&pod("CrashLoopBackOff", 1), &st("CrashLoopBackOff", 1)).is_empty());
        assert_eq!(waiting_events(&pod("CrashLoopBackOff", 1), &st("CrashLoopBackOff", 2)).len(), 1);
        let ev = waiting_events(&pod("ContainerCreating", 0), &st("ErrImagePull", 0));
        assert_eq!(ev[0], ("Warning", "Failed", "Failed to pull image \"img:1\": boom".to_string()));
        assert_eq!(ev[1].2, "Error: ErrImagePull");
        let ev = waiting_events(&pod("ErrImagePull", 0), &st("ImagePullBackOff", 0));
        assert_eq!(ev[0], ("Normal", "BackOff", "Back-off pulling image \"img:1\"".to_string()));
        assert!(waiting_events(&pod("ContainerCreating", 0), &st("ContainerCreating", 0)).is_empty());
    }

    use crate::kube::store::ObjectKey;

    fn pod(name: &str, node: &str, app: &str, ip: &str) -> Value {
        json!({
            "apiVersion": "v1", "kind": "Pod",
            "metadata": {"name": name, "namespace": "shop", "labels": {"app": app}},
            "spec": {"nodeName": node, "containers": [{"name": "c", "image": "busybox"}]},
            "status": {"phase": "Running", "podIP": ip},
        })
    }

    /// Create a pod with its status (create drops it).
    fn put_pod(api: &ApiState, p: Value) -> Value {
        let created = api.create_object("", "pods", Some("shop"), p.clone()).unwrap();
        util::write_status(api, "", "pods", &created, p["status"].clone()).unwrap();
        api.get_object("", "pods", "shop", &util::name(&p)).unwrap()
    }

    #[tokio::test]
    async fn external_service_dataplane_rejects_legacy_agents_and_sends_only_service_metadata() {
        use crate::kube::agent::ServiceDataplane;

        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.node_integrations.service_dataplane = ServiceDataplane::External;
        api.create_object("", "endpoints", Some("default"), json!({"metadata": {"name": "kubernetes"}})).unwrap();
        let api = Arc::new(api);
        let mut node = json!({"metadata": {"name": "n1"}, "status": {}});
        let (mut agent_end, server_end) = tokio::io::duplex(8192);
        let server = tokio::spawn(AgentHub::serve_agent(api.clone(), server_end, "10.0.0.1".into(), 6443, None));
        write_frame(&mut agent_end, &Frame::Control(Message::Hello { node: node.clone(), features: vec![] })).await.unwrap();
        assert!(server.await.unwrap().unwrap_err().to_string().contains("agent Service dataplane builtin"));
        assert!(api.get_object("", "nodes", "", "n1").is_none());

        node["metadata"]["annotations"][crate::kube::agent::ANNOTATION_SERVICE_DATAPLANE] = json!("external");
        let (mut agent_end, server_end) = tokio::io::duplex(8192);
        let server = tokio::spawn(AgentHub::serve_agent(api, server_end, "10.0.0.1".into(), 6443, None));
        write_frame(&mut agent_end, &Frame::Control(Message::Hello { node, features: vec![netpol::FEATURE.into()] })).await.unwrap();
        let Frame::Control(welcome) = read_frame(&mut agent_end).await.unwrap().unwrap() else { panic!("missing Welcome") };
        assert!(matches!(welcome, Message::Welcome { service_dataplane: ServiceDataplane::External, network_policy: true, .. }));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match read_frame(&mut agent_end).await.unwrap().unwrap() {
                    Frame::Control(Message::ServiceUpdate { name, service: Some(_), endpoints, .. }) if name == "kubernetes" => {
                        assert!(endpoints.is_none());
                        break;
                    }
                    Frame::Control(Message::SyncDone) => panic!("Service metadata arrived after Pod sync"),
                    _ => {}
                }
            }
        }).await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn service_snapshot_is_complete_before_pods_for_agents_that_announce_it() {
        use crate::kube::agent::ServiceDataplane;

        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.node_integrations.service_dataplane = ServiceDataplane::External;
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "app"}})).unwrap();
        api.create_object("", "services", Some("app"), json!({"metadata": {"name": "web"}, "spec": {"clusterIP": "10.43.1.2", "ports": [{"port": 80}]}})).unwrap();
        api.create_object("", "services", Some("app"), json!({"metadata": {"name": "db"}, "spec": {"clusterIP": "10.43.1.3", "ports": [{"port": 5432}]}})).unwrap();
        let api = Arc::new(api);
        let listed = listed_service_links(api.store().values("", "services", None).0);
        let node = json!({"metadata": {"name": "n1", "annotations": {crate::kube::agent::ANNOTATION_SERVICE_DATAPLANE: "external"}}, "status": {}});
        let (mut agent_end, server_end) = tokio::io::duplex(1 << 16);
        let server = tokio::spawn(AgentHub::serve_agent(api, server_end, "10.8.0.5".into(), 6443, None));
        write_frame(&mut agent_end, &Frame::Control(Message::Hello { node, features: vec![crate::kube::agent::protocol::SERVICE_SNAPSHOT_BATCHES_FEATURE.into()] })).await.unwrap();
        let Frame::Control(welcome) = read_frame(&mut agent_end).await.unwrap().unwrap() else { panic!("missing Welcome") };
        assert!(matches!(welcome, Message::Welcome { service_snapshot: true, service_dataplane: ServiceDataplane::External, .. }));
        let snapshot = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match read_frame(&mut agent_end).await.unwrap().unwrap() {
                    Frame::Control(Message::ServiceSnapshot { services, more }) => {
                        assert!(!more, "a short list is one complete batch");
                        return services;
                    }
                    Frame::Control(Message::ServiceUpdate { .. }) => panic!("snapshot agents still received an incremental Service"),
                    Frame::Control(Message::PodUpsert { .. } | Message::SyncDone) => panic!("pods were sent before the Service snapshot"),
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(snapshot, listed, "the snapshot is the listed revision, in list order");
        server.abort();
    }

    fn large_service_link() -> (ObjectKey, Value) {
        let key = ObjectKey::new("", "services", "default", "problematic");
        let service = json!({
            "metadata": {"name": "problematic", "namespace": "default", "resourceVersion": "100"},
            "spec": {"clusterIP": "10.43.1.10", "ports": (1..=50).map(|port| json!({"name": format!("p{port}"), "port": port})).collect::<Vec<_>>()},
        });
        (key, service)
    }

    #[tokio::test]
    async fn blocked_service_snapshot_keeps_forced_deletion_and_volume_reclaim_live() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let store = api.store();
        let worker_key = ObjectKey::new("", "pods", "default", "worker");
        let mut worker = store.create(worker_key.clone(), json!({
            "metadata": {"name": "worker", "namespace": "default", "uid": "worker-uid"},
            "spec": {"nodeName": "n1"},
        })).unwrap();
        let (tx, mut rx) = mpsc::channel(16);
        let feed = tokio::spawn(feed_pods(api.clone(), "n1".into(), tx, None, true, Some(512), false, true, false));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if matches!(rx.recv().await.unwrap(), Frame::Control(Message::SyncDone)) {
                    break;
                }
            }
            let (problematic, service) = large_service_link();
            store.restore(vec![(problematic.clone(), service), (worker_key.clone(), worker.clone())], 100);
            loop {
                match rx.recv().await.unwrap() {
                    Frame::Control(Message::ServiceSnapshot { more: true, services }) => {
                        assert!(services.is_empty());
                        break;
                    }
                    Frame::Control(Message::SyncDone) => panic!("the unencodable list was published"),
                    _ => {}
                }
            }
            worker["metadata"]["deletionGracePeriodSeconds"] = json!(0);
            store.update(worker_key.clone(), worker, None).unwrap();
            store.delete(&worker_key, None).unwrap();
            store.create(ObjectKey::new("", "pods", "default", "next"), json!({
                "metadata": {"name": "next", "namespace": "default", "uid": "next-uid"},
                "spec": {"nodeName": "n1"},
            })).unwrap();
            store.create(ObjectKey::new("", "persistentvolumes", "", "disk"), json!({
                "metadata": {
                    "name": "disk", "uid": "disk-uid", "deletionTimestamp": "2026-12-01T00:00:00Z",
                    "finalizers": [local_volume::RECLAIM_FINALIZER],
                },
                "spec": {
                    "local": {"path": "/var/lib/litek8s/volumes/disk"},
                    "persistentVolumeReclaimPolicy": "Delete",
                    "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                        {"key": "kubernetes.io/hostname", "operator": "In", "values": ["n1"]},
                    ]}]}},
                },
            })).unwrap();

            let mut deleted = false;
            let mut reclaim = false;
            while !deleted || !reclaim {
                match rx.recv().await.unwrap() {
                    Frame::Control(Message::PodDelete { uid, force }) => {
                        assert_eq!(uid, "worker-uid");
                        assert!(force);
                        deleted = true;
                    }
                    Frame::Control(Message::VolumeReclaim { name, uid }) => {
                        assert_eq!(name, "disk");
                        assert_eq!(uid, "disk-uid");
                        reclaim = true;
                    }
                    Frame::Control(Message::PodUpsert { pod }) => assert_ne!(util::uid(&pod), "next-uid"),
                    Frame::Control(Message::SyncDone) => panic!("the unencodable list was published"),
                    _ => {}
                }
            }

            store.delete(&problematic, None).unwrap();
            let mut ready = false;
            let mut next = false;
            loop {
                match rx.recv().await.unwrap() {
                    Frame::Control(Message::ServiceSnapshot { more: false, .. }) => ready = true,
                    Frame::Control(Message::PodUpsert { pod }) if util::uid(&pod) == "next-uid" => {
                        assert!(ready);
                        next = true;
                    }
                    Frame::Control(Message::SyncDone) => break,
                    _ => {}
                }
            }
            assert!(next);
        }).await.unwrap();
        feed.abort();
    }

    #[tokio::test]
    async fn reconnect_forwards_already_terminating_pods_during_a_service_snapshot_hold() {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.test_enable_csi();
        let api = Arc::new(api);
        let (key, service) = large_service_link();
        api.store().create(key, service).unwrap();
        let deleting = "2026-12-01T00:00:00Z";
        for (name, timestamp) in [("already-terminating", json!(deleting)), ("later-terminating", Value::Null)] {
            api.store().create(ObjectKey::new("", "pods", "default", name), json!({
                "metadata": {"name": name, "namespace": "default", "uid": name,
                    "deletionTimestamp": timestamp, "finalizers": [crate::kube::controllers::csi::POD_PROTECTION]},
                "spec": {"nodeName": "n1"},
                "status": {"phase": "Running"},
            })).unwrap();
        }
        let claim_key = ObjectKey::new("", "persistentvolumeclaims", "mounted", "data");
        let mut pvc = api.store().create(claim_key.clone(), json!({
            "metadata": {"name": "data", "namespace": "mounted"}, "status": {"phase": "Bound"},
        })).unwrap();
        api.store().create(ObjectKey::new("", "pods", "mounted", "running"), json!({
            "metadata": {"name": "running", "namespace": "mounted", "uid": "running"},
            "spec": {"nodeName": "n1", "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": "data"}}]},
            "status": {"phase": "Running"},
        })).unwrap();
        let (tx, mut rx) = mpsc::channel(16);
        let mut feed = std::pin::pin!(feed_pods(api.clone(), "n1".into(), tx, None, false, Some(512), true, true, false));
        assert!(futures_util::poll!(&mut feed).is_pending());
        assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::Peers { .. })));
        assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::ServiceSnapshot { more: true, .. })));
        assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::PodUpsert { pod })
            if util::uid(&pod) == "already-terminating" && util::is_deleting(&pod)));
        assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::Resync)));
        assert!(rx.is_empty());

        pvc["metadata"]["annotations"]["example.com/binding-change"] = json!("1");
        pvc = api.store().update(claim_key.clone(), pvc, None).unwrap();
        assert!(futures_util::poll!(&mut feed).is_pending());
        assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::ObjectChanged { resource, namespace, name })
            if resource == "persistentvolumeclaims" && namespace == "mounted" && name == "data"));
        assert!(rx.is_empty());

        pvc["status"]["allocatedResourceStatuses"]["storage"] = json!("NodeResizePending");
        api.store().update(claim_key, pvc, None).unwrap();
        assert!(futures_util::poll!(&mut feed).is_pending());
        assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::ObjectChanged { resource, namespace, name })
            if resource == "persistentvolumeclaims" && namespace == "mounted" && name == "data"));
        assert!(rx.is_empty());

        let mut later = api.get_object("", "pods", "default", "later-terminating").unwrap();
        later["metadata"]["deletionTimestamp"] = json!(deleting);
        api.store().update(ObjectKey::new("", "pods", "default", "later-terminating"), later, None).unwrap();
        assert!(futures_util::poll!(&mut feed).is_pending());
        assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::PodUpsert { pod })
            if util::uid(&pod) == "later-terminating" && util::is_deleting(&pod)));
        assert!(rx.is_empty());
    }

    #[tokio::test]
    async fn service_snapshot_resumes_pod_delivery_after_store_restore() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let pod_key = ObjectKey::new("", "pods", "default", "worker");
        api.store().create(pod_key, json!({
            "metadata": {"name": "worker", "namespace": "default", "uid": "worker-uid"},
            "spec": {"nodeName": "n1"},
        })).unwrap();
        let (tx, mut rx) = mpsc::channel(16);
        let mut feed = std::pin::pin!(feed_pods(api.clone(), "n1".into(), tx, None, false, Some(512), false, true, false));
        assert!(futures_util::poll!(&mut feed).is_pending());
        let mut initial = Vec::new();
        while let Ok(frame) = rx.try_recv() {
            initial.push(frame);
        }
        assert!(initial.iter().any(|frame| matches!(frame, Frame::Control(Message::PodUpsert { pod }) if util::uid(pod) == "worker-uid")));
        assert!(matches!(initial.last(), Some(Frame::Control(Message::SyncDone))));

        let (problematic, service) = large_service_link();
        api.store().restore(vec![(problematic, service)], 100);
        assert!(futures_util::poll!(&mut feed).is_pending());
        assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::Peers { .. })));
        assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::ServiceSnapshot { more: true, .. })));
        assert!(matches!(rx.try_recv().unwrap(), Frame::Control(Message::PodDelete { uid, force: false }) if uid == "worker-uid"));
        assert!(rx.is_empty(), "snapshot hold never finishes initial sync");
        api.store().restore(Vec::new(), 101);

        assert!(futures_util::poll!(&mut feed).is_pending());
        let mut recovered = Vec::new();
        while let Ok(frame) = rx.try_recv() {
            recovered.push(frame);
        }
        assert!(matches!(recovered.as_slice(), [
            Frame::Control(Message::Peers { .. }),
            Frame::Control(Message::ServiceSnapshot { more: false, services }),
            Frame::Control(Message::SyncDone),
        ] if services.is_empty()));
    }

    #[tokio::test]
    async fn legacy_service_updates_keep_store_order_before_pods() {
        use crate::kube::agent::ServiceDataplane;

        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.node_integrations.service_dataplane = ServiceDataplane::External;
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "app"}})).unwrap();
        api.create_object("", "services", Some("app"), json!({"metadata": {"name": "b"}, "spec": {"clusterIP": "10.43.1.2", "ports": [{"port": 80}]}})).unwrap();
        api.create_object("", "services", Some("app"), json!({"metadata": {"name": "a"}, "spec": {"clusterIP": "10.43.1.3", "ports": [{"port": 81}]}})).unwrap();
        let api = Arc::new(api);
        let (listed, _) = api.store().list("", "services", None);
        let expected: Vec<_> = listed.into_iter().map(|service| {
            let (namespace, name) = util::ns_name(&service);
            (namespace, name, service)
        }).collect();
        let node = json!({"metadata": {"name": "n1", "annotations": {crate::kube::agent::ANNOTATION_SERVICE_DATAPLANE: "external"}}, "status": {}});
        let (mut agent_end, server_end) = tokio::io::duplex(1 << 16);
        let server = tokio::spawn(AgentHub::serve_agent(api, server_end, "10.8.0.5".into(), 6443, None));
        write_frame(&mut agent_end, &Frame::Control(Message::Hello { node, features: vec![super::super::protocol::SERVICE_SNAPSHOT_FEATURE.into()] })).await.unwrap();
        let mut updates = Vec::new();
        let mut saw_pod = false;
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match read_frame(&mut agent_end).await.unwrap().unwrap() {
                    Frame::Control(Message::Welcome { service_snapshot: false, .. }) => {}
                    Frame::Control(Message::ServiceSnapshot { .. }) => panic!("an agent without the snapshot feature was sent one"),
                    Frame::Control(Message::ServiceUpdate { namespace, name, service, endpoints }) => {
                        assert!(!saw_pod, "Service {namespace}/{name} followed a pod");
                        assert!(endpoints.is_none());
                        updates.push((namespace, name, service));
                    }
                    Frame::Control(Message::PodUpsert { .. }) => saw_pod = true,
                    Frame::Control(Message::SyncDone) => return,
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
        let got: Vec<_> = updates.into_iter().map(|(namespace, name, service)| (namespace, name, service.expect("listed service"))).collect();
        assert_eq!(got, expected);
        server.abort();
    }

    #[test]
    fn headless_slices_neither_override_other_slices_nor_reactivate_legacy_endpoints() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        api.create_object("", "endpoints", Some("default"), json!({
            "metadata":{"name":"web"}, "subsets":[{"addresses":[{"ip":"10.42.1.9"}],"ports":[{"port":80}]}]
        })).unwrap();
        let hidden = json!({"addressType":"IPv4", "metadata":{"labels":{"service.kubernetes.io/headless":""}},
            "endpoints":[{"addresses":["10.42.1.8"]}]});
        let visible = json!({"addressType":"IPv4","endpoints":[{"addresses":["10.42.1.7"]}]});
        let resolve = |slices: &[Value]| bundled_endpoints(&api, "default", "web", slices.iter());
        assert_eq!(resolve(&[]).unwrap()["subsets"][0]["addresses"][0]["ip"], "10.42.1.9");
        assert!(resolve(std::slice::from_ref(&hidden)).is_none());
        let active = resolve(&[hidden, visible]).unwrap();
        assert_eq!(active["subsets"].as_array().unwrap().len(), 1);
        assert_eq!(active["subsets"][0]["addresses"][0]["ip"], "10.42.1.7");
    }

    #[tokio::test]
    async fn bundled_service_updates_follow_slice_changes_after_wal_replay() {
        let data = tempfile::tempdir().unwrap();
        let mut slice = {
            let api = ApiState::open(Some(data.path()), "127.0.0.1:0".into(), false).unwrap();
            for name in ["web", "other"] {
                api.create_object("", "services", Some("default"), json!({
                    "metadata": {"name": name}, "spec": {"ports": [{"name": "http", "port": 80}]},
                })).unwrap();
            }
            api.create_object("discovery.k8s.io", "endpointslices", Some("default"), json!({
                "metadata": {"name": "slice", "labels": {"kubernetes.io/service-name": "web"}},
                "addressType": "IPv4", "ports": [{"name": "http", "port": 8080}],
                "endpoints": [
                    {"addresses": ["10.42.1.4"], "nodeName": "worker"},
                    {"addresses": ["10.42.1.5"], "conditions": {"ready": false}},
                ],
            })).unwrap()
        };
        let api = Arc::new(ApiState::open(Some(data.path()), "127.0.0.1:0".into(), false).unwrap());
        let (tx, mut rx) = mpsc::channel(32);
        let feed = tokio::spawn(feed_pods(api.clone(), "worker".into(), tx, None, false, None, false, false, false));
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let expected = json!([{"ip": "10.42.1.4", "nodeName": "worker"}]);
            let mut synced = false;
            while let Some(frame) = rx.recv().await {
                match frame {
                    Frame::Control(Message::ServiceUpdate { name, endpoints: Some(endpoints), .. }) if name == "web" => {
                        assert_eq!(endpoints["subsets"][0]["addresses"], expected);
                        synced = true;
                    }
                    Frame::Control(Message::SyncDone) => break,
                    _ => {}
                }
            }
            assert!(synced);
            slice["metadata"]["labels"]["service.kubernetes.io/headless"] = json!("");
            slice = api.update_object("discovery.k8s.io", "endpointslices", slice).unwrap();
            assert!(matches!(rx.recv().await, Some(Frame::Control(Message::ServiceUpdate { name, endpoints: None, .. })) if name == "web"));
            slice["metadata"]["labels"].as_object_mut().unwrap().remove("service.kubernetes.io/headless");
            slice = api.update_object("discovery.k8s.io", "endpointslices", slice).unwrap();
            assert!(matches!(rx.recv().await, Some(Frame::Control(Message::ServiceUpdate { name, endpoints: Some(endpoints), .. }))
                if name == "web" && endpoints["subsets"][0]["addresses"] == expected));
            slice["metadata"]["labels"]["kubernetes.io/service-name"] = json!("other");
            api.update_object("discovery.k8s.io", "endpointslices", slice).unwrap();
            assert!(matches!(rx.recv().await, Some(Frame::Control(Message::ServiceUpdate { name, endpoints: None, .. })) if name == "web"));
            assert!(matches!(rx.recv().await, Some(Frame::Control(Message::ServiceUpdate { name, endpoints: Some(endpoints), .. }))
                if name == "other" && endpoints["subsets"][0]["addresses"] == expected));
            api.delete_named("discovery.k8s.io", "endpointslices", "default", "slice").unwrap();
            assert!(matches!(rx.recv().await, Some(Frame::Control(Message::ServiceUpdate { name, endpoints: None, .. })) if name == "other"));
        }).await.unwrap();
        feed.abort();
    }

    #[tokio::test]
    async fn rebuilding_the_store_sends_pod_deletions_to_agents() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "shop"}})).unwrap();
        let old_pod = put_pod(&api, pod("web", "n1", "web", "10.42.0.5"));
        let uid = util::uid(&old_pod);
        let (tx, mut rx) = mpsc::channel(32);
        let feed = tokio::spawn(feed_pods(api.clone(), "n1".into(), tx, None, false, None, false, true, false));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while let Some(frame) = rx.recv().await {
                if matches!(frame, Frame::Control(Message::SyncDone)) {
                    break;
                }
            }
            api.store().restore(Vec::new(), api.store().current_rv() + 1);
            while let Some(frame) = rx.recv().await {
                if let Frame::Control(Message::PodDelete { uid: deleted, .. }) = frame {
                    assert_eq!(deleted, uid);
                    return;
                }
            }
            panic!("feed stopped during resync");
        }).await.unwrap();
        feed.abort();
    }

    #[tokio::test]
    async fn an_empty_service_resync_is_bracketed_by_the_feed() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let (tx, mut rx) = mpsc::channel(32);
        let feed = tokio::spawn(feed_pods(api.clone(), "n1".into(), tx, None, false, None, false, true, false));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            // Finish the first sync, then install a store snapshot without
            // Services. The same connection sends a new full sync.
            while !matches!(rx.recv().await.unwrap(), Frame::Control(Message::SyncDone)) {}
            api.store().restore(Vec::new(), api.store().current_rv() + 1);
            assert!(matches!(rx.recv().await.unwrap(), Frame::Control(Message::Peers { service_sync: true, .. })));
            while let Some(frame) = rx.recv().await {
                match frame {
                    Frame::Control(Message::ServiceUpdate { service: Some(_), .. }) => panic!("nonempty Service snapshot"),
                    Frame::Control(Message::SyncDone) => return,
                    _ => {}
                }
            }
            panic!("feed stopped during resync");
        }).await.unwrap();
        feed.abort();
    }

    #[tokio::test]
    async fn host_source_confirmations_follow_the_current_origin_and_destination_sessions() {
        async fn connect(
            api: &Arc<ApiState>, name: &str, index: u8, session: Option<u64>,
        ) -> (tokio::io::ReadHalf<tokio::io::DuplexStream>, tokio::io::WriteHalf<tokio::io::DuplexStream>) {
            let ip = format!("192.0.2.{index}");
            let key = crate::vpn::KeyPair::generate().public().into_inner();
            let mut node = json!({
                "metadata": {"name": name, "annotations": {
                    ANNOTATION_PUBLIC_KEY: key,
                    ANNOTATION_ENDPOINT: format!("{ip}:51820"),
                    ANNOTATION_HOST_SOURCE: ip,
                }},
                "spec": {"podCIDR": format!("10.42.{index}.0/24")},
                "status": {"addresses": [{"type": "InternalIP", "address": ip}]},
            });
            if let Some(session) = session {
                node["metadata"]["annotations"][ANNOTATION_HOST_SOURCE_SESSION] = json!(session.to_string());
            }
            let (agent, server) = tokio::io::duplex(1 << 16);
            tokio::spawn(AgentHub::serve_agent(api.clone(), server, "192.0.2.10".into(), 6443, None));
            let (mut r, mut w) = tokio::io::split(agent);
            write_frame(&mut w, &Frame::Control(Message::Hello { node, features: vec![] })).await.unwrap();
            let messages = until(&mut r, |msg| matches!(msg, Message::SyncDone)).await;
            assert!(matches!(messages[0], Message::Welcome { host_source_ack, .. } if host_source_ack == session.is_some()));
            (r, w)
        }

        async fn confirm(
            r: &mut tokio::io::ReadHalf<tokio::io::DuplexStream>,
            w: &mut tokio::io::WriteHalf<tokio::io::DuplexStream>,
            mapping: HostSourceMapping,
        ) {
            let sources = BTreeMap::from([("origin".into(), mapping)]);
            write_frame(w, &Frame::Control(Message::HostSourcesApplied { sources })).await.unwrap();
            write_frame(w, &Frame::Control(Message::Heartbeat)).await.unwrap();
            while !matches!(read_frame(r).await.unwrap().unwrap(), Frame::Control(Message::HeartbeatAck)) {}
        }

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let (mut origin, _origin_write) = connect(&api, "origin", 1, Some(10)).await;
            let (_legacy_dest, _legacy_write) = connect(&api, "dest", 2, None).await;
            let destination = || overlay_peers(&api, "origin").0.into_iter().find(|peer| peer.name == "dest").unwrap();
            assert!(destination().host_source.is_some());
            assert_eq!(destination().confirmed_host_source, None);

            let (mut old_dest, mut old_write) = connect(&api, "dest", 2, Some(20)).await;
            let mapping = HostSourceMapping { overlay: [10, 42, 1, 0].into(), source: [192, 0, 2, 1].into(), session: 10 };
            confirm(&mut old_dest, &mut old_write, mapping).await;
            until(&mut origin, |msg| matches!(msg, Message::Peers { peers, .. }
                if peers.iter().any(|peer| peer.name == "dest" && peer.confirmed_host_source == Some(mapping)))).await;

            let (_new_origin, _new_origin_write) = connect(&api, "origin", 1, Some(11)).await;
            assert_eq!(destination().confirmed_host_source, None);
            let next = HostSourceMapping { session: 11, ..mapping };
            let (mut dest, mut dest_write) = connect(&api, "dest", 2, Some(21)).await;
            while read_frame(&mut old_dest).await.unwrap().is_some() {}
            drop(old_write);
            assert_eq!(destination().confirmed_host_source, None);
            confirm(&mut dest, &mut dest_write, next).await;
            assert_eq!(destination().confirmed_host_source, Some(next));

            let (_legacy_replacement, _legacy_replacement_write) = connect(&api, "dest", 2, None).await;
            assert_eq!(destination().confirmed_host_source, None);
            while read_frame(&mut dest).await.unwrap().is_some() {}
            assert_eq!(destination().confirmed_host_source, None);
        }).await.unwrap();
    }

    #[tokio::test]
    async fn a_lagged_feed_recovers_explicit_zero_grace_from_history() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "shop"}})).unwrap();
        let mut pod = put_pod(&api, pod("web", "n1", "web", "10.42.0.5"));
        let uid = util::uid(&pod);
        let (tx, mut rx) = mpsc::channel(1);
        let feed = tokio::spawn(feed_pods(api.clone(), "n1".into(), tx, None, false, Some(512), false, true, false));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if let Frame::Control(Message::PodUpsert { .. }) = rx.recv().await.unwrap() {
                    break;
                }
            }
            let key = ObjectKey::new("", "pods", "shop", "web");
            pod["metadata"]["deletionGracePeriodSeconds"] = json!(0);
            api.store().update(key.clone(), pod, None).unwrap();
            api.store().delete(&key, None).unwrap();
            // Overwrite the 256-slot live feed while the agent is still
            // consuming its initial sync, within the store's replay window.
            for n in 0..300 {
                let name = format!("lag-{n}");
                api.create_object("", "configmaps", Some("shop"), json!({"metadata": {"name": name}})).unwrap();
            }
            loop {
                if let Frame::Control(Message::PodDelete { uid: removed, force }) = rx.recv().await.unwrap() {
                    assert_eq!(removed, uid);
                    assert!(force);
                    break;
                }
            }
        }).await.unwrap();
        feed.abort();
    }

    #[tokio::test]
    async fn api_distinguishes_namespace_cascade_from_zero_grace() -> anyhow::Result<()> {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let api = Arc::new(ApiState::open(None, address.to_string(), false)?);
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "shop"}}))?;
        let forced = put_pod(&api, pod("forced", "n1", "web", "10.42.0.5"));
        let mut zero = pod("zero", "n1", "web", "10.42.0.7");
        zero["spec"]["terminationGracePeriodSeconds"] = json!(0);
        let zero = put_pod(&api, zero);
        let mut finished = pod("finished", "n1", "web", "10.42.0.8");
        finished["status"]["phase"] = json!("Succeeded");
        let finished = put_pod(&api, finished);
        let cascaded = put_pod(&api, pod("cascaded", "n1", "web", "10.42.0.6"));
        let (tx, mut rx) = mpsc::channel(32);
        let feed = tokio::spawn(feed_pods(api.clone(), "n1".into(), tx, None, false, None, false, true, false));
        let server = tokio::spawn(crate::kube::serve_listener(api, listener));
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(frame) = rx.recv().await {
                if matches!(frame, Frame::Control(Message::SyncDone)) {
                    break;
                }
            }
            for (path, body, expected, expected_force) in [
                ("/api/v1/namespaces/shop/pods/forced", r#"{"gracePeriodSeconds":0}"#, &forced, true),
                ("/api/v1/namespaces/shop/pods/zero", "", &zero, true),
                ("/api/v1/namespaces/shop/pods/finished", r#"{"gracePeriodSeconds":30}"#, &finished, true),
                ("/api/v1/namespaces/shop", "", &cascaded, false),
            ] {
                let mut client = tokio::net::TcpStream::connect(address).await?;
                let request = format!(
                    "DELETE {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\
                     Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len(),
                );
                client.write_all(request.as_bytes()).await?;
                let mut response = Vec::new();
                client.read_to_end(&mut response).await?;
                assert!(response.starts_with(b"HTTP/1.1 200 "));
                loop {
                    let frame = rx.recv().await.expect("pod feed closed");
                    if let Frame::Control(Message::PodDelete { uid, force }) = frame {
                        assert_eq!(uid, util::uid(expected));
                        assert_eq!(force, expected_force);
                        break;
                    }
                }
            }
            Ok::<_, anyhow::Error>(())
        }).await??;
        feed.abort();
        server.abort();
        Ok(())
    }

    fn set_ip(api: &ApiState, name: &str, ip: &str) {
        let cur = api.get_object("", "pods", "shop", name).unwrap();
        let mut status = cur["status"].clone();
        status["podIP"] = json!(ip);
        util::write_status(api, "", "pods", &cur, status).unwrap();
    }

    /// Control messages from the server until `stop` matches one, skipping
    /// heartbeats and services.
    async fn until<R: AsyncRead + Unpin>(r: &mut R, mut stop: impl FnMut(&Message) -> bool) -> Vec<Message> {
        let mut out = Vec::new();
        loop {
            let frame = tokio::time::timeout(std::time::Duration::from_secs(5), read_frame(r)).await.expect("timed out").unwrap().unwrap();
            let Frame::Control(msg) = frame else { continue };
            if matches!(msg, Message::ServiceUpdate { .. } | Message::HeartbeatAck) {
                continue;
            }
            let done = stop(&msg);
            out.push(msg);
            if done {
                return out;
            }
        }
    }

    fn rules_of(msg: &Message) -> Option<(&std::collections::BTreeMap<String, Option<PodRules>>, bool)> {
        match msg {
            Message::NetPolicy { pods, full } => Some((pods, *full)),
            _ => None,
        }
    }

    /// The events of namespace `shop`: (reason, message, count).
    fn shop_events(api: &ApiState) -> Vec<(String, String, u64)> {
        let (events, _) = api.store().list("", "events", Some("shop"));
        let mut out: Vec<_> = events.iter().map(|e| (util::s(e, "/reason").to_string(), util::s(e, "/message").to_string(), e["count"].as_u64().unwrap_or(0))).collect();
        out.sort();
        out
    }

    async fn eventually(api: &ApiState, ok: impl Fn(&[(String, String, u64)]) -> bool) -> Vec<(String, String, u64)> {
        for _ in 0..200 {
            let ev = shop_events(api);
            if ok(&ev) {
                return ev;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("events never matched: {:?}", shop_events(api));
    }

    #[tokio::test]
    async fn csi_empty_report_repairs_deleted_inventory_until_a_driver_registers() -> Result<()> {
        use crate::kube::{agent::csi, controllers::csi::GROUP};
        use std::time::Duration;
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.test_enable_csi();
        let api = Arc::new(api);
        let (agent_end, server_end) = tokio::io::duplex(1 << 20);
        let server = tokio::spawn(AgentHub::serve_agent(api.clone(), server_end, "10.0.0.1".into(), 6443, None));
        let (mut r, mut w) = tokio::io::split(agent_end);
        let node = json!({"metadata": {"name":"n1"}, "status": {}});
        write_frame(&mut w, &Frame::Control(Message::Hello { node, features: vec![csi::FEATURE.into()] })).await?;
        let msgs = until(&mut r, |m| matches!(m, Message::Welcome { .. })).await;
        assert!(matches!(msgs.last(), Some(Message::Welcome { csi_empty_repair: true, .. })));
        let wait_for = async |count, old: &str| {
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    if let Some(object) = api.get_object(GROUP, "csinodes", "", "n1")
                        && object["spec"]["drivers"].as_array().is_some_and(|a| a.len() == count)
                        && util::uid(&object) != old
                    {
                        return util::uid(&object).to_owned();
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await
        };
        write_frame(&mut w, &Frame::Control(Message::CsiNode { drivers: vec![] })).await?;
        let uid = wait_for(0, "").await?;
        api.delete_named(GROUP, "csinodes", "", "n1")?;
        wait_for(0, &uid).await?;
        let driver = csi::DriverReport { name: "test.csi".into(), node_id: "n1".into(), max_volumes: 8, topology: Default::default() };
        write_frame(&mut w, &Frame::Control(Message::CsiNode { drivers: vec![driver] })).await?;
        wait_for(1, "").await?;
        server.abort();
        Ok(())
    }

    #[test]
    fn heartbeats_reconcile_manual_extended_capacity_without_overriding_device_health() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let announced = json!({
            "capacity": {"cpu": "4", "example.com/device": "2"},
            "allocatable": {"cpu": "3", "example.com/device": "1"},
            "conditions": [{"type": "Ready", "status": "True"}]
        });
        let node = api.create_object("", "nodes", None, json!({
            "metadata": {"name": "worker"}, "status": announced
        })).unwrap();
        let uid = util::uid(&node);
        let current = || api.get_object("", "nodes", "", "worker").unwrap();
        let fence = CommitFence::default();
        let heartbeat = || ensure_ready(&api, "worker", &uid, &announced, &fence);
        heartbeat();
        assert!(util::condition_true(&current(), "Ready"));
        let resource = "example.com/units";
        for count in ["1000", "750"] {
            let mut worker = current();
            worker["status"]["capacity"][resource] = json!(count);
            api.update_status("", "nodes", worker).unwrap();
            assert!(!heartbeat());
            let updated = current();
            assert_eq!(updated["status"]["allocatable"][resource], count);
            assert_eq!(updated["status"]["allocatable"]["example.com/device"], "1");
            assert_eq!(updated["status"]["allocatable"]["cpu"], "3");
            assert!(!heartbeat());
            assert_eq!(current(), updated);
        }
        mark_runtime_unready(&api, "worker", &uid, &fence);
        assert!(heartbeat());
        let mut worker = current();
        assert_eq!(worker["status"]["capacity"][resource], "750");
        assert_eq!(worker["status"]["allocatable"][resource], "750");
        worker["status"]["capacity"].as_object_mut().unwrap().remove(resource);
        worker["status"]["capacity"]["example.com/fraction"] = json!("100m");
        worker["status"]["capacity"]["kubernetes.io/reserved"] = json!("2");
        api.update_status("", "nodes", worker).unwrap();
        assert!(!heartbeat());
        assert_eq!(current()["status"]["allocatable"], announced["allocatable"]);
    }

    #[tokio::test]
    async fn device_plugin_reports_preserve_bundled_capacity_and_survive_readiness_updates() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let (agent_end, server_end) = tokio::io::duplex(1 << 20);
        let _server = tokio::spawn(AgentHub::serve_agent(api.clone(), server_end, "10.0.0.1".into(), 6443, None));
        let (mut r, mut w) = tokio::io::split(agent_end);
        let node = json!({
            "metadata": {"name": "n1"},
            "status": {
                "capacity": {"cpu": "4", "example.com/bundled": "3"},
                "allocatable": {"cpu": "4", "example.com/bundled": "3"},
                "conditions": [{"type": "Ready", "status": "True"}]
            }
        });
        let hello = Message::Hello { node, features: vec![device_plugin::FEATURE.into(), super::super::MICROVM_HEALTH_FEATURE.into()] };
        write_frame(&mut w, &Frame::Control(hello)).await.unwrap();
        let msgs = until(&mut r, |m| matches!(m, Message::Welcome { .. })).await;
        assert!(matches!(msgs.last().unwrap(), Message::Welcome { device_plugin_reports: true, .. }));

        let report = Message::DevicePluginResources { resources: [
            ("example.com/device".into(), device_plugin::Resource { capacity: 2, allocatable: 1 }),
            ("example.com/bundled".into(), device_plugin::Resource { capacity: 9, allocatable: 9 }),
        ].into() };
        let ack = async |r: &mut _| {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    if matches!(read_frame(r).await.unwrap().unwrap(), Frame::Control(Message::HeartbeatAck)) {
                        return;
                    }
                }
            }).await.unwrap();
        };
        write_frame(&mut w, &Frame::Control(report)).await.unwrap();
        write_frame(&mut w, &Frame::Control(Message::RuntimeHeartbeat { ready: false, microvm_ready: None, shared_reservations: None })).await.unwrap();
        ack(&mut r).await;
        write_frame(&mut w, &Frame::Control(Message::RuntimeHeartbeat { ready: true, microvm_ready: None, shared_reservations: None })).await.unwrap();
        ack(&mut r).await;

        let current = || api.get_object("", "nodes", "", "n1").unwrap();
        assert!(util::condition_true(&current(), "Ready"));
        assert_eq!(current()["status"]["capacity"], json!({"cpu": "4", "example.com/bundled": "3", "example.com/device": "2"}));
        assert_eq!(current()["status"]["allocatable"], json!({"cpu": "4", "example.com/bundled": "3", "example.com/device": "1"}));

        let groups = microvm_shared::Reservations::from([("class-uid".into(), microvm_shared::HostBudget::new(350, 96 * 1024 * 1024))]);
        let mut invalid = groups.clone();
        invalid.get_mut("class-uid").unwrap().cpu_milli = 0;
        for (report, expected) in [
            (Some(groups.clone()), groups.clone()), (None, groups.clone()), (Some(invalid), groups),
            (Some(Default::default()), Default::default()),
        ] {
            write_frame(&mut w, &Frame::Control(Message::RuntimeHeartbeat {
                ready: true, microvm_ready: Some(true), shared_reservations: report,
            })).await.unwrap();
            ack(&mut r).await;
            assert_eq!(microvm_shared::reservations(&current()).unwrap(), expected);
        }

        let label = super::super::MICROVM_NODE_LABEL;
        let mut granted = current();
        granted["metadata"]["labels"][label] = json!("true");
        api.update_object_fenced("", "nodes", granted, CommitFence::default()).unwrap();
        write_frame(&mut w, &Frame::Control(Message::RuntimeHeartbeat { ready: true, microvm_ready: Some(false), shared_reservations: None })).await.unwrap();
        ack(&mut r).await;
        assert!(util::condition_true(&current(), "Ready"));
        assert!(current()["metadata"]["labels"].get(label).is_none());
        write_frame(&mut w, &Frame::Control(Message::RuntimeHeartbeat { ready: true, microvm_ready: Some(true), shared_reservations: None })).await.unwrap();
        ack(&mut r).await;
        assert!(current()["metadata"]["labels"].get(label).is_none());

        write_frame(&mut w, &Frame::Control(Message::DevicePluginResources { resources: Resources::new() })).await.unwrap();
        write_frame(&mut w, &Frame::Control(Message::Heartbeat)).await.unwrap();
        ack(&mut r).await;
        for field in ["capacity", "allocatable"] {
            assert_eq!(current()["status"][field], json!({"cpu": "4", "example.com/bundled": "3"}));
        }
    }

    #[tokio::test]
    async fn pod_events_from_the_node_are_counted_and_checked() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "shop"}})).unwrap();
        let mine = put_pod(&api, pod("web", "n1", "web", "10.42.0.5"));
        let other = put_pod(&api, pod("db", "n2", "db", "10.42.1.5"));
        let (agent_end, server_end) = tokio::io::duplex(1 << 20);
        let _server = tokio::spawn(AgentHub::serve_agent(api.clone(), server_end, "10.0.0.1".into(), 6443, None));
        let (mut r, mut w) = tokio::io::split(agent_end);
        let hello = Message::Hello { node: json!({"metadata": {"name": "n1"}, "status": {}}), features: vec![super::super::protocol::POD_EVENTS_FEATURE.into()] };
        write_frame(&mut w, &Frame::Control(hello)).await.unwrap();
        let msgs = until(&mut r, |m| matches!(m, Message::Welcome { .. })).await;
        assert!(matches!(msgs.last().unwrap(), Message::Welcome { pod_events: true, .. }));

        let ev = |p: &Value, uid: &str| Message::PodEvent {
            namespace: "shop".into(),
            name: util::name(p),
            uid: uid.into(),
            event_type: "Warning".into(),
            reason: "Unhealthy".into(),
            message: "Readiness probe failed: TCP connect to port 80 failed".into(),
        };
        // Another node's pod, or another instance of this one: ignored.
        write_frame(&mut w, &Frame::Control(ev(&other, &util::uid(&other)))).await.unwrap();
        write_frame(&mut w, &Frame::Control(ev(&mine, "not-its-uid"))).await.unwrap();
        for _ in 0..3 {
            write_frame(&mut w, &Frame::Control(ev(&mine, &util::uid(&mine)))).await.unwrap();
        }
        let got = eventually(&api, |e| e.iter().any(|(_, _, c)| *c == 3)).await;
        assert_eq!(got, vec![("Unhealthy".to_string(), "Readiness probe failed: TCP connect to port 80 failed".to_string(), 3)]);

        // A crash loop reported in the pod's status: one BackOff per restart.
        let mut status = mine["status"].clone();
        for restarts in [1, 1, 2] {
            status["containerStatuses"] = json!([{"name": "c", "image": "busybox", "restartCount": restarts, "state": {"waiting": {"reason": "CrashLoopBackOff"}}}]);
            let msg = Message::PodStatus { namespace: "shop".into(), name: "web".into(), uid: util::uid(&mine), status: status.clone() };
            write_frame(&mut w, &Frame::Control(msg)).await.unwrap();
        }
        let back_off = |e: &[(String, String, u64)]| e.iter().find(|(r, _, _)| r == "BackOff").map(|(_, m, c)| (m.clone(), *c));
        let got = eventually(&api, |e| back_off(e).is_some_and(|(_, c)| c == 2)).await;
        assert_eq!(back_off(&got).unwrap().0, format!("Back-off restarting failed container c in pod web_shop({})", util::uid(&mine)));
    }

    #[test]
    fn policy_feed_tracks_peers_only_between_first_and_last_policy() -> Result<()> {
        use crate::kube::netpol::{GROUP, RESOURCE};

        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "shop"}}))?;
        let db = put_pod(&api, pod("db", "n1", "db", "10.42.0.5"));
        let client = put_pod(&api, pod("api", "n2", "api", "10.42.1.7"));
        let uid = util::uid(&db);
        let mut feed = PolicyFeed::default();
        assert!(matches!(feed.recompute(&api, "n1", true), Some(Message::NetPolicy { pods, full: true }) if pods.is_empty()));
        feed.observe("", "pods", EventType::Modified, &client);
        feed.observe("", "nodes", EventType::Added, &json!({"metadata":{"name":"n2"}}));
        assert!(feed.due.is_none() && feed.seen.is_none() && feed.nodes.is_none() && feed.sent.is_empty());

        let mut policy = api.create_object(GROUP, RESOURCE, Some("shop"), json!({
            "metadata": {"name": "db"},
            "spec": {"podSelector": {"matchLabels": {"app": "db"}},
                     "ingress": [{"from": [{"podSelector": {"matchLabels": {"app": "api"}}}]}]}
        }))?;
        feed.observe(GROUP, RESOURCE, EventType::Added, &policy);
        assert!(feed.due.is_some());
        let added = feed.recompute(&api, "n1", false).unwrap();
        let (changes, full) = rules_of(&added).unwrap();
        assert!(!full && changes.len() == 1);
        assert_eq!(changes[&uid].as_ref().unwrap().ingress.as_ref().unwrap()[0].peers.as_deref().unwrap(), ["10.42.1.7/32"]);
        assert_eq!(feed.seen.as_ref().unwrap().len(), 2);
        let mut noise = client.clone();
        noise["status"]["conditions"] = json!([{"type":"Ready","status":"True"}]);
        feed.observe("", "pods", EventType::Modified, &noise);
        assert!(feed.due.is_none());

        policy["spec"]["ingress"] = json!([]);
        let policy = api.update_object(GROUP, RESOURCE, policy)?;
        feed.observe(GROUP, RESOURCE, EventType::Modified, &policy);
        assert!(feed.due.is_some());
        let modified = feed.recompute(&api, "n1", false).unwrap();
        let (changes, full) = rules_of(&modified).unwrap();
        assert!(!full && changes.len() == 1);
        assert_eq!(changes[&uid].as_ref().unwrap().ingress, Some(vec![]));

        api.store().delete(&ObjectKey::new(GROUP, RESOURCE, "shop", "db"), None).unwrap();
        feed.observe(GROUP, RESOURCE, EventType::Deleted, &policy);
        assert!(feed.due.is_some());
        let deleted = feed.recompute(&api, "n1", false).unwrap();
        let (changes, full) = rules_of(&deleted).unwrap();
        assert!(!full);
        assert_eq!(changes, &BTreeMap::from([(uid, None)]));
        feed.observe("", "pods", EventType::Added, &db);
        assert!(feed.due.is_none() && feed.seen.is_none() && feed.nodes.is_none() && feed.sent.is_empty());
        Ok(())
    }

    #[test]
    fn guarded_pods_still_follow_node_addresses_without_peer_tracking() -> Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let mut feed = PolicyFeed { guards: true, ..Default::default() };
        feed.recompute(&api, "n1", true);
        let mut guarded = pod("worker", "n1", "worker", "10.42.0.5");
        guarded["metadata"]["uid"] = json!("worker-uid");
        guarded["metadata"]["annotations"] = json!({"litek8s.dev/isolation": "untrusted"});
        let key = ObjectKey::new("", "pods", "shop", "worker");
        let guarded = api.store().create(key.clone(), guarded).unwrap();
        feed.observe("", "pods", EventType::Added, &guarded);
        assert!(feed.due.is_some());
        feed.recompute(&api, "n1", false).unwrap();
        assert!(feed.seen.is_none() && feed.sent["worker-uid"].guard.is_some());

        let mut status_update = guarded.clone();
        status_update["status"]["conditions"] = json!([{"type": "Ready", "status": "True"}]);
        feed.observe("", "pods", EventType::Modified, &status_update);
        assert!(feed.due.is_none());

        let node = api.store().create(ObjectKey::new("", "nodes", "", "n2"), json!({
            "metadata": {"name":"n2"}, "status": {"addresses":[{"address":"192.0.2.1"}]}
        })).unwrap();
        feed.observe("", "nodes", EventType::Added, &node);
        assert!(feed.due.is_some());
        feed.recompute(&api, "n1", false).unwrap();
        assert!(feed.sent["worker-uid"].guard.as_ref().unwrap().never.iter().any(|cidr| cidr == "192.0.2.1/32"));
        api.store().delete(&key, None).unwrap();
        feed.observe("", "pods", EventType::Deleted, &guarded);
        assert!(feed.due.is_some());
        feed.recompute(&api, "n1", false).unwrap();
        assert!(feed.nodes.is_none() && feed.seen.is_none() && feed.sent.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn policy_rules_are_pushed_before_pods_and_follow_peers() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        api.create_object("", "namespaces", None, json!({"metadata": {"name": "shop"}})).unwrap();
        api.create_object(
            "networking.k8s.io",
            "networkpolicies",
            Some("shop"),
            json!({"metadata": {"name": "db"}, "spec": {"podSelector": {"matchLabels": {"app": "db"}}, "ingress": [{"from": [{"podSelector": {"matchLabels": {"app": "api"}}}], "ports": [{"port": 5432}]}]}}),
        )
        .unwrap();
        let db = put_pod(&api, pod("db", "n1", "db", "10.42.0.5"));
        let client = put_pod(&api, pod("api", "n2", "api", "10.42.1.7"));

        let (agent_end, server_end) = tokio::io::duplex(1 << 20);
        let server = tokio::spawn(AgentHub::serve_agent(api.clone(), server_end, "10.0.0.1".into(), 6443, None));
        let (mut r, mut w) = tokio::io::split(agent_end);
        let hello = Message::Hello { node: json!({"metadata": {"name": "n1"}, "status": {}}), features: vec![netpol::FEATURE.into()] };
        write_frame(&mut w, &Frame::Control(hello)).await.unwrap();

        // Welcome says so, and the full set comes before the node's pods.
        let msgs = until(&mut r, |m| matches!(m, Message::SyncDone)).await;
        assert!(matches!(msgs[0], Message::Welcome { network_policy: true, .. }));
        let full = msgs.iter().position(|m| rules_of(m).is_some_and(|(_, f)| f)).expect("full set");
        let upsert = msgs.iter().position(|m| matches!(m, Message::PodUpsert { .. })).unwrap();
        assert!(full < upsert);
        let (pods, _) = rules_of(&msgs[full]).unwrap();
        let r_db = pods[&util::uid(&db)].clone().unwrap();
        assert_eq!(r_db.ingress.as_ref().unwrap()[0].peers.as_deref().unwrap(), ["10.42.1.7/32"]);
        assert!(!pods.contains_key(&util::uid(&client)));

        // A new selected pod: its rules, then the pod.
        let db2 = api.create_object("", "pods", Some("shop"), pod("db2", "n1", "db", "")).unwrap();
        let msgs = until(&mut r, |m| matches!(m, Message::PodUpsert { .. })).await;
        let (pods, full) = rules_of(&msgs[msgs.len() - 2]).expect("rules first");
        assert!(!full && pods[&util::uid(&db2)].is_some());

        // A peer's address changes: both pods' rules follow.
        set_ip(&api, "api", "10.42.1.9");
        let msgs = until(&mut r, |m| rules_of(m).is_some()).await;
        let (pods, _) = rules_of(msgs.last().unwrap()).unwrap();
        assert_eq!(pods.len(), 2);
        for r in pods.values() {
            assert_eq!(r.as_ref().unwrap().ingress.as_ref().unwrap()[0].peers.as_deref().unwrap(), ["10.42.1.9/32"]);
        }

        // The policy goes: nothing is isolated any more.
        api.store().delete(&ObjectKey::new("networking.k8s.io", "networkpolicies", "shop", "db"), None).unwrap();
        let msgs = until(&mut r, |m| rules_of(m).is_some()).await;
        let (pods, _) = rules_of(msgs.last().unwrap()).unwrap();
        assert_eq!(pods.len(), 2);
        assert!(pods.values().all(Option::is_none));
        server.abort();
    }

    #[tokio::test]
    async fn agents_without_the_feature_get_no_rules() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        let (agent_end, server_end) = tokio::io::duplex(1 << 20);
        let server = tokio::spawn(AgentHub::serve_agent(api.clone(), server_end, "10.0.0.1".into(), 6443, None));
        let (mut r, mut w) = tokio::io::split(agent_end);
        write_frame(&mut w, &Frame::Control(Message::Hello { node: json!({"metadata": {"name": "n1"}, "status": {}}), features: vec![] })).await.unwrap();
        let msgs = until(&mut r, |m| matches!(m, Message::SyncDone)).await;
        assert!(matches!(msgs[0], Message::Welcome { network_policy: false, .. }));
        assert!(!msgs.iter().any(|m| rules_of(m).is_some()));
        server.abort();
    }

    #[test]
    fn peer_node_ips_orders_internal_before_external() {
        let node = json!({
            "status": {
                "addresses": [
                    {"type": "ExternalIP", "address": "20.0.0.1"},
                    {"type": "Hostname", "address": "lk1"},
                    {"type": "InternalIP", "address": "192.168.77.81"},
                    {"type": "ExternalIP", "address": "192.168.77.81"}
                ]
            }
        });
        assert_eq!(
            peer_node_ips(&node),
            [Ipv4Addr::new(192, 168, 77, 81), Ipv4Addr::new(20, 0, 0, 1)]
        );
    }

    fn mesh_node(name: &str, cidr: &str, psk: bool) -> Value {
        let key = crate::vpn::KeyPair::generate().public().into_inner();
        let mut annotations = json!({ANNOTATION_PUBLIC_KEY: key, ANNOTATION_ENDPOINT: format!("192.168.77.{}:51820", &cidr[6..7])});
        if psk {
            annotations[ANNOTATION_PSK] = json!("true");
        }
        json!({"metadata": {"name": name, "annotations": annotations}, "spec": {"podCIDR": cidr}, "status": {}})
    }

    #[tokio::test]
    async fn spoke_waits_for_its_own_announcement_before_receiving_peers() {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false).unwrap();
        let mut spoke = mesh_node("edge", "10.42.1.0/24", true);
        spoke["metadata"]["labels"] = json!({relay::LABEL_ROLE: "spoke"});
        api.create_object("", "nodes", None, spoke).unwrap();
        assert!(overlay_peers(&api, "joining").0.is_empty());
        api.create_object("", "nodes", None, mesh_node("joining", "10.42.2.0/24", true)).unwrap();
        let peer = overlay_peers(&api, "joining").0.into_iter().find(|p| p.name == "edge").unwrap();
        assert!(peer.prefix_only && peer.via.is_none() && peer.preshared_key.is_none());
        assert!(peer.public_key.is_empty() && peer.endpoint.is_empty());
    }

    fn psk_of(api: &ApiState, node: &str, peer: &str) -> Option<String> {
        overlay_peers(api, node).0.into_iter().find(|p| p.name == peer).unwrap().preshared_key
    }

    #[tokio::test]
    async fn pairs_of_agents_that_take_them_share_a_preshared_key() {
        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false).unwrap());
        for n in [mesh_node("n2", "10.42.2.0/24", true), mesh_node("n3", "10.42.3.0/24", true), mesh_node("old", "10.42.4.0/24", false)] {
            api.create_object("", "nodes", None, n).unwrap();
        }
        let n1 = mesh_node("n1", "10.42.1.0/24", false);
        let connect = |features: Vec<String>| {
            let (api, node) = (api.clone(), n1.clone());
            async move {
                let (agent_end, server_end) = tokio::io::duplex(1 << 20);
                let server = tokio::spawn(AgentHub::serve_agent(api, server_end, "10.0.0.1".into(), 6443, None));
                let (mut r, mut w) = tokio::io::split(agent_end);
                write_frame(&mut w, &Frame::Control(Message::Hello { node, features })).await.unwrap();
                let msgs = until(&mut r, |m| matches!(m, Message::Peers { .. })).await;
                server.abort();
                match msgs.last() {
                    Some(Message::Peers { peers, .. }) => peers.clone(),
                    _ => unreachable!(),
                }
            }
        };

        let peers = connect(vec![super::super::WIREGUARD_PSK_FEATURE.into()]).await;
        let psk = |name: &str| peers.iter().find(|p| p.name == name).unwrap().preshared_key.clone();
        let (k2, k3) = (psk("n2").expect("both take one"), psk("n3").expect("both take one"));
        assert_eq!(psk("old"), None, "an agent without the feature would fail every handshake");
        assert_ne!(k2, k3, "one key per pair");
        assert_eq!(base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &k2).unwrap().len(), 32);
        // The same key from the other side of each pair.
        assert_eq!(psk_of(&api, "n2", "n1"), Some(k2.clone()));
        assert_eq!(psk_of(&api, "n3", "n1"), Some(k3));
        assert_eq!(psk_of(&api, "n2", "n3"), psk_of(&api, "n3", "n2"));
        assert_eq!(psk_of(&api, "n2", "old"), None);
        // Same key again after a reconnection.
        assert_eq!(connect(vec![super::super::WIREGUARD_PSK_FEATURE.into()]).await.iter().find(|p| p.name == "n2").unwrap().preshared_key, Some(k2));

        // The node's agent is replaced by one without the feature: its pairs
        // go back to no key, on both sides.
        let peers = connect(vec![]).await;
        assert!(peers.iter().all(|p| p.preshared_key.is_none()));
        let n1 = api.get_object("", "nodes", "", "n1").unwrap();
        assert!(n1.pointer("/metadata/annotations").and_then(|a| a.get(ANNOTATION_PSK)).is_none());
        assert_eq!(psk_of(&api, "n2", "n1"), None);
    }
}
