use super::*;
use http_body_util::{BodyExt, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::server::conn::http2;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::{TokioExecutor, TokioIo};
use serde_json::json;
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use tokio::net::UnixListener;
use tokio::task::JoinSet;

const RESOURCE: &str = "example.com/device";
const REGISTER: &str = "/v1beta1.Registration/Register";
type Body = UnsyncBoxBody<Bytes, Infallible>;

fn frame(message: impl Message) -> Frame<Bytes> {
    let data = message.encode_to_vec();
    let mut wire = Vec::with_capacity(5 + data.len());
    wire.push(0);
    wire.extend((data.len() as u32).to_be_bytes());
    wire.extend(data);
    Frame::data(wire.into())
}

fn success(message: impl Message) -> Body {
    let trailers = [("grpc-status".parse().unwrap(), "0".parse().unwrap())]
        .into_iter()
        .collect();
    StreamBody::new(futures_util::stream::iter([
        Ok(frame(message)),
        Ok(Frame::trailers(trailers)),
    ]))
    .boxed_unsync()
}

#[derive(Default)]
struct Calls {
    allocations: AtomicUsize,
    starts: AtomicUsize,
    preferences: AtomicUsize,
    empty_preference: AtomicBool,
    fail_allocate: AtomicBool,
    fail_pre_start: AtomicBool,
    allocate_delay_ms: AtomicU64,
    options_delay_ms: AtomicU64,
}

struct TestPlugin {
    health: watch::Sender<api::ListAndWatchResponse>,
    calls: Arc<Calls>,
    task: JoinHandle<()>,
}

impl Drop for TestPlugin {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl TestPlugin {
    fn start(dir: &Path, endpoint: &str) -> Self {
        Self::start_with_inventory_delay(dir, endpoint, Duration::ZERO)
    }

    fn start_with_inventory_delay(dir: &Path, endpoint: &str, delay: Duration) -> Self {
        let (health, reports) = watch::channel(devices(true, true));
        let calls = Arc::new(Calls::default());
        let listener = UnixListener::bind(dir.join(endpoint)).unwrap();
        let task_calls = calls.clone();
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    socket = listener.accept() => {
                        let (socket, _) = socket.unwrap();
                        let reports = reports.clone();
                        let calls = task_calls.clone();
                        connections.spawn(async move {
                            let service = service_fn(move |request| handle(request, reports.clone(), calls.clone(), delay));
                            let _ = http2::Builder::new(TokioExecutor::new()).serve_connection(TokioIo::new(socket), service).await;
                        });
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                }
            }
        });
        Self {
            health,
            calls,
            task,
        }
    }
}

async fn handle(
    request: Request<Incoming>,
    mut reports: watch::Receiver<api::ListAndWatchResponse>,
    calls: Arc<Calls>,
    delay: Duration,
) -> Result<Response<Body>, Infallible> {
    let (parts, body) = request.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes().slice(5..);
    let body = match parts.uri.path().rsplit('/').next().unwrap() {
        "GetDevicePluginOptions" => {
            assert!(
                parts.headers.get("grpc-timeout").is_none(),
                "GetDevicePluginOptions uses a background context"
            );
            let delay = calls.options_delay_ms.load(Ordering::Relaxed);
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            success(api::DevicePluginOptions {
                pre_start_required: true,
                get_preferred_allocation_available: true,
            })
        }
        "ListAndWatch" => {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let initial = reports.borrow_and_update().clone();
            let initial = futures_util::stream::once(async move { Ok(frame(initial)) });
            let updates = futures_util::stream::unfold(reports, |mut reports| async {
                reports.changed().await.ok()?;
                let update = reports.borrow_and_update().clone();
                Some((Ok(frame(update)), reports))
            });
            use futures_util::StreamExt;
            StreamBody::new(initial.chain(updates)).boxed_unsync()
        }
        "GetPreferredAllocation" => {
            assert!(
                parts.headers.get("grpc-timeout").is_none(),
                "GetPreferredAllocation has no stock deadline"
            );
            calls.preferences.fetch_add(1, Ordering::Relaxed);
            if calls.empty_preference.load(Ordering::Relaxed) {
                success(api::PreferredAllocationResponse::default())
            } else {
                let request = api::PreferredAllocationRequest::decode(bytes).unwrap();
                let last = request.container_requests[0]
                    .available_device_i_ds
                    .last()
                    .unwrap()
                    .clone();
                success(api::PreferredAllocationResponse {
                    container_responses: vec![api::ContainerPreferredAllocationResponse {
                        device_i_ds: vec![last],
                    }],
                })
            }
        }
        "Allocate" => {
            assert!(
                parts.headers.get("grpc-timeout").is_none(),
                "Allocate has no stock deadline"
            );
            calls.allocations.fetch_add(1, Ordering::Relaxed);
            let delay = calls.allocate_delay_ms.load(Ordering::Relaxed);
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            if calls.fail_allocate.load(Ordering::Relaxed) {
                let trailers = [
                    ("grpc-status".parse().unwrap(), "13".parse().unwrap()),
                    (
                        "grpc-message".parse().unwrap(),
                        "allocate%20rejected".parse().unwrap(),
                    ),
                ]
                .into_iter()
                .collect();
                StreamBody::new(futures_util::stream::iter([Ok(Frame::trailers(trailers))]))
                    .boxed_unsync()
            } else {
                let request = api::AllocateRequest::decode(bytes).unwrap();
                let id = request.container_requests[0].devices_ids[0].clone();
                success(api::AllocateResponse {
                    container_responses: vec![api::ContainerAllocateResponse {
                        envs: [("DEVICE_ID".into(), id)].into(),
                        mounts: vec![api::Mount {
                            host_path: "/host".into(),
                            container_path: "/mount".into(),
                            read_only: true,
                        }],
                        devices: vec![api::DeviceSpec {
                            host_path: "/dev/null".into(),
                            container_path: "/dev/plugin".into(),
                            permissions: "r".into(),
                        }],
                        annotations: [("example.com/allocated".into(), "yes".into())].into(),
                        cdi_devices: vec![api::CdiDevice {
                            name: "example.com/class=item".into(),
                        }],
                    }],
                })
            }
        }
        "PreStartContainer" => {
            assert!(
                parts.headers.get("grpc-timeout").is_some(),
                "PreStartContainer keeps its own deadline"
            );
            calls.starts.fetch_add(1, Ordering::Relaxed);
            let request = api::PreStartContainerRequest::decode(bytes).unwrap();
            assert_eq!(request.devices_ids.len(), 1);
            if calls.fail_pre_start.load(Ordering::Relaxed) {
                let trailers = [("grpc-status".parse().unwrap(), "13".parse().unwrap())]
                    .into_iter().collect();
                StreamBody::new(futures_util::stream::iter([Ok(Frame::trailers(trailers))])).boxed_unsync()
            } else {
                success(api::PreStartContainerResponse {})
            }
        }
        other => panic!("unexpected method {other}"),
    };
    Ok(Response::builder()
        .header("content-type", "application/grpc")
        .body(body)
        .unwrap())
}

fn devices(a: bool, b: bool) -> api::ListAndWatchResponse {
    api::ListAndWatchResponse {
        devices: [("a", a), ("b", b)]
            .into_iter()
            .map(|(id, healthy)| api::Device {
                id: id.into(),
                health: if healthy { "Healthy" } else { "Unhealthy" }.into(),
                topology: None,
            })
            .collect(),
    }
}

struct Fixture {
    root: tempfile::TempDir,
    dir: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("dp");
        Self { root, dir }
    }

    async fn start(&self) -> Registration {
        Registration::start(self.dir.clone(), self.root.path(), Arc::default())
            .await
            .unwrap()
    }

    async fn register(&self, version: &str, resource: &str, endpoint: &str) -> Result<api::Empty> {
        rpc(
            &GrpcClient::unix(self.dir.join("kubelet.sock")),
            REGISTER,
            api::RegisterRequest {
                version: version.into(),
                endpoint: endpoint.into(),
                resource_name: resource.into(),
                options: None,
            },
            RPC_TIMEOUT,
        )
        .await
    }
}

async fn wait_resources(reg: &Registration, capacity: usize, allocatable: usize) {
    let mut reports = reg.manager.subscribe();
    let expected = Resource {
        capacity,
        allocatable,
    };
    tokio::time::timeout(
        Duration::from_secs(3),
        reports.wait_for(|report| report.get(RESOURCE) == Some(&expected)),
    )
    .await
    .expect("inventory update")
    .unwrap();
}

// A pinned Pod is checked against the inventory published by the node,
// which arrives separately from the plugin's local registration.
async fn wait_for_node_devices(api: &crate::kube::ApiState) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !api.get_object("", "nodes", "", "n1").is_some_and(|node| {
            crate::kube::quantity::milli_of(&node["status"]["allocatable"][RESOURCE]) == Some(2000)
        }) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("node did not publish both devices")
}

async fn prepare(
    reg: &Registration,
    uid: &str,
    container: &str,
    reusable: &[&str],
) -> Result<ContainerSpec> {
    let mut spec = ContainerSpec {
        env: vec!["DEVICE_ID=old".into()],
        ..ContainerSpec::default()
    };
    reg.manager
        .prepare(
            uid,
            container,
            &json!({"resources": {"limits": {RESOURCE: 1}}}),
            reusable,
            &mut spec,
        )
        .await?;
    Ok(spec)
}

#[tokio::test]
async fn device_plugin_registers_qualified_resources_and_preserves_socket_ownership() {
    let f = Fixture::new();
    let reg = f.start().await;
    let _plugin = TestPlugin::start(&f.dir, "sample.sock");
    for (version, resource, endpoint) in [
        ("v1alpha", RESOURCE, "sample.sock"),
        ("v1beta1", "kubernetes.io/native", "sample.sock"),
        ("v1beta1", "example.com/bad name", "sample.sock"),
        ("v1beta1", RESOURCE, "../sample.sock"),
        ("v1beta1", RESOURCE, "kubelet.sock"),
    ] {
        assert!(f.register(version, resource, endpoint).await.is_err());
    }
    assert!(
        Registration::start(f.dir.clone(), f.root.path(), Arc::default())
            .await
            .is_err()
    );
    f.register("v1beta1", RESOURCE, "sample.sock")
        .await
        .unwrap();
    wait_resources(&reg, 2, 2).await;
    drop(reg);
    assert!(!f.dir.join("kubelet.sock").exists());

    // A process crash can leave the registration socket on disk.
    let socket = f.dir.join("kubelet.sock");
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(Registration::start(f.dir.clone(), f.root.path(), Arc::default()).await.is_err());
    assert!(socket.exists());
    registration::remember(f.root.path(), &socket, &std::fs::symlink_metadata(&socket).unwrap()).unwrap();
    let foreign = f.dir.join("foreign.sock");
    let _foreign = std::os::unix::net::UnixListener::bind(&foreign).unwrap();
    let _reg = f.start().await;
    assert!(foreign.exists());
}

#[tokio::test]
async fn device_plugin_accepts_go_unix_socket_authority() -> Result<()> {
    use futures_util::StreamExt;
    use h2::frame::{BytesStr, Data, Frame as H2, Headers, Pseudo, Settings, StreamId};
    use std::future::poll_fn;
    use tokio::io::AsyncWriteExt;

    let mut fixture = Fixture::new();
    fixture.dir = fixture.root.path().join("custom # %");
    let registration = fixture.start().await;
    let _plugin = TestPlugin::start(&fixture.dir, "sample.sock");
    let socket = fixture.dir.join("kubelet.sock");
    let authority = socket
        .to_string_lossy()
        .replace('%', "%25")
        .replace(' ', "%20")
        .replace('#', "%23")
        .replace('/', "%2F");
    let mut stream = tokio::net::UnixStream::connect(&socket).await?;
    stream
        .write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n")
        .await?;
    let mut codec = h2::Codec::<_, Bytes>::new(stream);
    poll_fn(|cx| codec.poll_ready(cx)).await?;
    codec.buffer(H2::Settings(Settings::default()))?;
    poll_fn(|cx| codec.flush(cx)).await?;

    for (id, authority, allowed) in [
        (1, authority.as_str(), true),
        (
            3,
            "%2Fvar%2Flib%2Fkubelet%2Fdevice-plugins%2Fkubelet.sock",
            true,
        ),
        (5, "%2fcontainer%2fdifferent%2f%2fkubelet.sock", true),
        (7, "%2Ftmp%2Fother%2Fplugin.sock", false),
        (9, "%2Ftmp%00%2Fkubelet.sock", false),
        (11, "%2Ftmp%2x%2Fkubelet.sock", false),
        (13, authority.as_str(), true),
    ] {
        let id = StreamId::from(id);
        let mut pseudo = Pseudo::request(
            hyper::Method::POST,
            format!("http://localhost{REGISTER}").parse()?,
            None,
        );
        pseudo.set_authority(BytesStr::try_from(Bytes::copy_from_slice(
            authority.as_bytes(),
        ))?);
        let mut headers = hyper::HeaderMap::new();
        headers.insert("content-type", "application/grpc".parse()?);
        headers.insert("te", "trailers".parse()?);
        let body = frame(api::RegisterRequest {
            version: "v1beta1".into(),
            endpoint: "sample.sock".into(),
            resource_name: RESOURCE.into(),
            options: None,
        })
        .into_data()
        .expect("registration data frame");
        let mut data = Data::new(id, body);
        data.set_end_stream(true);
        for outbound in [
            H2::Headers(Headers::new(id, pseudo, headers)),
            H2::Data(data),
        ] {
            poll_fn(|cx| codec.poll_ready(cx)).await?;
            codec.buffer(outbound)?;
        }
        poll_fn(|cx| codec.flush(cx)).await?;
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let inbound = codec
                    .next()
                    .await
                    .context("closed registration connection")?
                    .map_err(|error| anyhow::anyhow!("decode registration response: {error:?}"))?;
                match inbound {
                    H2::Headers(headers)
                        if headers.stream_id() == id && headers.is_end_stream() =>
                    {
                        assert!(allowed, "unexpected authority passed validation");
                        assert_eq!(headers.fields().get("grpc-status").unwrap(), "0");
                        return Ok::<_, anyhow::Error>(());
                    }
                    H2::Settings(settings) if !settings.is_ack() => {
                        poll_fn(|cx| codec.poll_ready(cx)).await?;
                        codec.buffer(H2::Settings(Settings::ack()))?;
                        poll_fn(|cx| codec.flush(cx)).await?;
                    }
                    H2::Reset(reset) if reset.stream_id() == id => {
                        assert!(!allowed, "registration stream reset: {:?}", reset.reason());
                        assert_eq!(reset.reason(), h2::Reason::PROTOCOL_ERROR);
                        return Ok(());
                    }
                    _ => (),
                }
            }
        })
        .await??;
    }
    wait_resources(&registration, 2, 2).await;
    Ok(())
}

#[tokio::test]
async fn device_plugin_re_registers_after_its_endpoint_is_removed() -> Result<()> {
    let fixture = Fixture::new();
    let registration = fixture.start().await;
    let _original = TestPlugin::start(&fixture.dir, "sample.sock");
    fixture.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&registration, 2, 2).await;
    let preserved = fixture.dir.join("metadata.json");
    std::fs::write(&preserved, "{}")?;
    let alias = fixture.dir.join("alias");
    std::os::unix::fs::symlink(fixture.dir.join("sample.sock"), &alias)?;

    let dir = fixture.dir.clone();
    let watcher = tokio::spawn(async move {
        let socket = dir.join("sample.sock");
        while socket.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let replacement = TestPlugin::start(&dir, "sample.sock");
        let _: api::Empty = rpc(
            &GrpcClient::unix(dir.join("kubelet.sock")),
            REGISTER,
            api::RegisterRequest {
                version: "v1beta1".into(),
                endpoint: "sample.sock".into(),
                resource_name: RESOURCE.into(),
                options: None,
            },
            RPC_TIMEOUT,
        )
        .await?;
        Ok::<_, anyhow::Error>(replacement)
    });
    drop(registration);
    let restarted = fixture.start().await;
    let _replacement = tokio::time::timeout(Duration::from_secs(3), watcher).await???;
    wait_resources(&restarted, 2, 2).await;
    assert_eq!(std::fs::read_to_string(preserved)?, "{}");
    assert!(std::fs::symlink_metadata(alias)?.file_type().is_symlink());
    Ok(())
}

#[tokio::test]
async fn device_plugin_can_report_its_first_inventory_after_the_unary_deadline() -> Result<()> {
    let fixture = Fixture::new();
    let registration = fixture.start().await;
    let _plugin = TestPlugin::start_with_inventory_delay(
        &fixture.dir,
        "slow.sock",
        RPC_TIMEOUT + Duration::from_millis(250),
    );
    fixture.register("v1beta1", RESOURCE, "slow.sock").await?;
    tokio::time::sleep(RPC_TIMEOUT).await;
    wait_resources(&registration, 2, 2).await;
    Ok(())
}

#[tokio::test]
async fn device_plugin_tracks_only_its_registered_or_checkpointed_resources() -> Result<()> {
    let f = Fixture::new();
    let reg = f.start().await;
    let _plugin = TestPlugin::start(&f.dir, "sample.sock");
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&reg, 2, 2).await;
    let mut spec = ContainerSpec::default();
    let limits = json!({"resources": {"limits": {"example.com/license": 2, RESOURCE: 1}}});
    reg.manager
        .prepare("one", "app", &limits, &[], &mut spec)
        .await?;
    assert_eq!(spec.env, ["DEVICE_ID=b"]);
    drop(reg);

    let restarted = f.start().await;
    assert!(
        restarted
            .manager
            .prepare("one", "app", &limits, &[], &mut spec)
            .await
            .is_err()
    );
    assert!(restarted.manager.has_allocations("one"));
    let license_only = json!({"resources": {"limits": {"example.com/license": 2}}});
    restarted
        .manager
        .prepare(
            "two",
            "app",
            &license_only,
            &[],
            &mut ContainerSpec::default(),
        )
        .await?;
    assert!(!restarted.manager.has_allocations("two"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_plugin_environment_reaches_subpath_and_yields_to_explicit_pod_values() -> Result<()>
{
    use crate::kube::{
        ApiState,
        agent::{Agent, AgentConfig, podcert_e2e::FakeRuntime},
    };

    let f = Fixture::new();
    let reg = f.start().await;
    let _plugin = TestPlugin::start(&f.dir, "sample.sock");
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&reg, 2, 2).await;
    let api = Arc::new(ApiState::open(None, "127.0.0.1:6443".into(), false)?);
    let agent = Agent::with_overlay(
        FakeRuntime::default(),
        AgentConfig {
            node_name: "n1".into(),
            root_dir: f.root.path().into(),
            node: json!({"metadata": {"name": "n1"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        },
        None,
        Some(reg),
    );
    let rt = agent.runtime().clone();
    let task = tokio::spawn(crate::kube::agent::run_local(api.clone(), agent, 6443));
    wait_for_node_devices(&api).await?;
    let container = |name: &str, env: serde_json::Value| {
        json!({
            "name": name, "image": "cached:test", "env": env, "command": ["echo", "$(DEVICE_ID)"],
            "resources": {"limits": {RESOURCE: 1}},
            "volumeMounts": [{"name": "data", "mountPath": "/mount", "readOnly": true, "subPathExpr": "$(DEVICE_ID)"}],
        })
    };
    api.create_object("", "pods", Some("default"), json!({
        "metadata": {"name": "plugin-env"},
        "spec": {"nodeName": "n1", "automountServiceAccountToken": false,
            "volumes": [{"name": "data", "emptyDir": {}}],
            "containers": [container("device", json!([])), container("custom", json!([{"name": "DEVICE_ID", "value": "override"}]))]},
    })).map_err(|e| anyhow::anyhow!("create test Pod: {e:?}"))?;
    let configs = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let containers = rt.containers.lock().unwrap().clone();
            if containers.len() == 2 {
                break containers;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    task.abort();
    for spec in configs.values() {
        let expected = if spec.labels[crate::kube::agent::runtime::LABEL_CONTAINER] == "custom" {
            "override"
        } else {
            "b"
        };
        let vars: Vec<_> = spec
            .env
            .iter()
            .filter_map(|e| e.strip_prefix("DEVICE_ID="))
            .collect();
        assert_eq!(vars, [expected]);
        assert_eq!(spec.entrypoint.as_ref().unwrap(), &["echo", expected]);
        let overlapping: Vec<_> = spec.mounts.iter().filter(|mount| mount.target == "/mount").collect();
        assert_eq!(overlapping.len(), 2);
        assert!(matches!(&overlapping[0].source, MountSource::ExistingBind(path) if path == "/host"));
        assert!(matches!(&overlapping[1].source, MountSource::Volume { subpath: Some(path), .. } if path == expected));
        assert!(overlapping[1].read_only);
    }
    Ok(())
}

#[tokio::test]
async fn device_plugin_falls_back_on_empty_allocation_preference() -> Result<()> {
    let fixture = Fixture::new();
    let registration = fixture.start().await;
    let plugin = TestPlugin::start(&fixture.dir, "sample.sock");
    plugin.calls.empty_preference.store(true, Ordering::Relaxed);
    fixture.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&registration, 2, 2).await;
    let spec = prepare(&registration, "pod", "app", &[]).await?;
    assert_eq!(spec.env, ["DEVICE_ID=a"]);
    assert_eq!(plugin.calls.preferences.load(Ordering::Relaxed), 1);
    assert_eq!(plugin.calls.allocations.load(Ordering::Relaxed), 1);
    Ok(())
}

#[tokio::test]
async fn device_plugin_retries_teardown_before_acknowledging_pod_deletion() -> Result<()> {
    use crate::kube::agent::{
        Agent, AgentConfig, Link,
        podcert_e2e::FakeRuntime,
        protocol::{Frame as AgentFrame, Message as AgentMessage},
        runtime::{LABEL_POD_UID, PodRuntime},
    };

    let fixture = Fixture::new();
    let registration = fixture.start().await;
    let plugin = TestPlugin::start(&fixture.dir, "sample.sock");
    plugin.health.send_replace(devices(true, false));
    fixture.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&registration, 2, 1).await;
    let mut spec = prepare(&registration, "first-pod", "app", &[]).await?;
    spec.labels.insert(LABEL_POD_UID.into(), "first-pod".into());
    let agent = Agent::with_overlay(
        FakeRuntime::default(),
        AgentConfig {
            node_name: "n1".into(),
            root_dir: fixture.root.path().into(),
            node: json!({"metadata": {"name": "n1"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        },
        None,
        Some(registration),
    );
    let runtime = agent.runtime();
    let container = runtime.run_container("sandbox", &spec).await?;
    runtime.removal_blocked.store(true, Ordering::Relaxed);
    let (tx, mut frames) = tokio::sync::mpsc::channel(8);
    agent.link.send_replace(Some(Arc::new(Link::new(tx))));
    agent.upsert(json!({
        "metadata": {
            "uid": "first-pod", "namespace": "default", "name": "first",
            "deletionTimestamp": "2026-01-01T00:00:00Z",
        },
        "spec": {
            "nodeName": "n1",
            "containers": [{"name": "app", "image": "x", "resources": {"limits": {(RESOURCE): 1}}}],
        },
    }));
    tokio::time::timeout(Duration::from_secs(3), async {
        while runtime.stop_attempts.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("first device teardown attempt")?;

    assert!(
        tokio::time::timeout(Duration::from_millis(250), frames.recv())
            .await
            .is_err()
    );
    let registration = agent.device_plugins.as_ref().unwrap();
    assert!(registration.manager.has_allocations("first-pod"));
    assert!(
        prepare(registration, "second-pod", "app", &[])
            .await
            .is_err()
    );
    runtime.removal_blocked.store(false, Ordering::Relaxed);
    runtime.remove(&container).await?;

    let frame = tokio::time::timeout(Duration::from_secs(8), frames.recv()).await?;
    assert!(
        matches!(frame, Some(AgentFrame::Control(AgentMessage::PodTerminated { uid, .. })) if uid == "first-pod")
    );
    assert!(!registration.manager.has_allocations("first-pod"));
    verify_disabled(fixture.root.path())?;
    assert_eq!(
        prepare(registration, "second-pod", "app", &[]).await?.env,
        ["DEVICE_ID=a"]
    );
    Ok(())
}

#[tokio::test]
async fn device_plugin_orphan_cleanup_keeps_devices_after_failed_runtime_teardown() -> Result<()> {
    use crate::kube::agent::{
        Agent, AgentConfig,
        podcert_e2e::FakeRuntime,
        runtime::{LABEL_POD_UID, PodRuntime},
    };

    let f = Fixture::new();
    let reg = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin.health.send_replace(devices(true, false));
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&reg, 2, 1).await;
    let mut holding = prepare(&reg, "first-pod", "app", &[]).await?;
    holding
        .labels
        .insert(LABEL_POD_UID.into(), "first-pod".into());
    let agent = Agent::with_overlay(
        FakeRuntime::default(),
        AgentConfig {
            node_name: "n1".into(),
            root_dir: f.root.path().into(),
            node: json!({"metadata": {"name": "n1"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        },
        None,
        Some(reg),
    );
    let rt = agent.runtime();
    rt.run_container("sandbox", &holding).await?;
    rt.removal_blocked.store(true, Ordering::Relaxed);
    agent.cleanup_orphans().await;
    let reg = agent.device_plugins.as_ref().unwrap();
    assert!(reg.manager.has_allocations("first-pod"));
    assert!(prepare(reg, "second-pod", "app", &[]).await.is_err());

    rt.removal_blocked.store(false, Ordering::Relaxed);
    agent.cleanup_orphans().await;
    assert!(!reg.manager.has_allocations("first-pod"));
    assert_eq!(
        prepare(reg, "second-pod", "app", &[]).await?.env,
        ["DEVICE_ID=a"]
    );
    Ok(())
}

#[tokio::test]
async fn device_plugin_health_excludes_unhealthy_devices_and_teardown_releases_ids() {
    let f = Fixture::new();
    let reg = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    f.register("v1beta1", RESOURCE, "sample.sock")
        .await
        .unwrap();
    wait_resources(&reg, 2, 2).await;
    plugin.health.send_replace(devices(true, false));
    wait_resources(&reg, 2, 1).await;
    let first = prepare(&reg, "one", "init", &[]).await.unwrap();
    assert_eq!(first.env, ["DEVICE_ID=a"]);
    assert_eq!(first.cdi_devices, ["example.com/class=item"]);
    assert!(
        first.mounts[0].read_only
            && matches!(&first.mounts[0].source, MountSource::ExistingBind(path) if path == "/host")
    );
    assert_eq!(first.devices[0].permissions, "r");
    assert_eq!(first.annotations["example.com/allocated"], "yes");
    let mut oci = json!({});
    cdi::apply_device_mapping(&mut oci, &first.devices[0]).unwrap();
    assert_eq!(oci["linux"]["devices"][0]["path"], "/dev/plugin");
    assert_eq!(oci["linux"]["resources"]["devices"][0]["access"], "r");

    assert!(prepare(&reg, "two", "app", &[]).await.is_err());
    assert_eq!(
        prepare(&reg, "one", "app", &["init"]).await.unwrap().env,
        ["DEVICE_ID=a"]
    );
    assert!(prepare(&reg, "one", "sidecar", &["init"]).await.is_err());

    plugin.health.send_replace(devices(false, false));
    wait_resources(&reg, 2, 0).await;
    assert!(prepare(&reg, "one", "app", &["init"]).await.is_err());
    plugin.health.send_replace(devices(true, true));
    wait_resources(&reg, 2, 2).await;

    reg.manager.prune(|uid| uid == "one");
    assert!(reg.manager.has_allocations("one"));
    reg.manager.prune(|_| false);
    verify_disabled(f.root.path()).unwrap();
    let (left, right) = tokio::join!(
        prepare(&reg, "two", "app", &[]),
        prepare(&reg, "three", "app", &[])
    );
    assert_ne!(left.unwrap().env, right.unwrap().env);

    drop(plugin);
    wait_resources(&reg, 2, 0).await;
    assert!(prepare(&reg, "new", "app", &[]).await.is_err());
}

#[tokio::test]
async fn device_plugin_checkpoint_survives_agent_and_plugin_restart() {
    let f = Fixture::new();
    let reg = f.start().await;
    let original = TestPlugin::start(&f.dir, "original.sock");
    f.register("v1beta1", RESOURCE, "original.sock")
        .await
        .unwrap();
    wait_resources(&reg, 2, 2).await;
    assert_eq!(
        prepare(&reg, "one", "app", &[]).await.unwrap().env,
        ["DEVICE_ID=b"]
    );
    assert_eq!(original.calls.preferences.load(Ordering::Relaxed), 1);
    assert_eq!(original.calls.allocations.load(Ordering::Relaxed), 1);
    assert_eq!(original.calls.starts.load(Ordering::Relaxed), 1);
    assert!(verify_disabled(f.root.path()).is_err());

    // New registrations get fresh inventory; allocations come from disk.
    drop(reg);
    let reg = f.start().await;
    assert!(reg.manager.subscribe().borrow().is_empty());
    assert!(prepare(&reg, "one", "app", &[]).await.is_err());
    assert!(!f.dir.join("original.sock").exists());
    let restarted_plugin = TestPlugin::start(&f.dir, "original.sock");
    f.register("v1beta1", RESOURCE, "original.sock")
        .await
        .unwrap();
    wait_resources(&reg, 2, 2).await;
    assert_eq!(
        prepare(&reg, "one", "app", &[]).await.unwrap().env,
        ["DEVICE_ID=b"]
    );
    assert_eq!(original.calls.allocations.load(Ordering::Relaxed), 1);
    assert_eq!(
        restarted_plugin.calls.allocations.load(Ordering::Relaxed),
        0
    );

    let replacement = TestPlugin::start(&f.dir, "replacement.sock");
    f.register("v1beta1", RESOURCE, "replacement.sock")
        .await
        .unwrap();
    drop(original);
    wait_resources(&reg, 2, 2).await;
    assert_eq!(
        prepare(&reg, "one", "app", &[]).await.unwrap().env,
        ["DEVICE_ID=b"]
    );
    assert_eq!(replacement.calls.allocations.load(Ordering::Relaxed), 0);
    assert_eq!(replacement.calls.starts.load(Ordering::Relaxed), 1);
    assert_eq!(
        prepare(&reg, "two", "app", &[]).await.unwrap().env,
        ["DEVICE_ID=a"]
    );
}

#[tokio::test]
async fn device_plugin_owns_registered_resources_before_allocation() -> Result<()> {
    let f = Fixture::new();
    let reg = f.start().await;
    let _plugin = TestPlugin::start(&f.dir, "sample.sock");
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&reg, 2, 2).await;
    drop(reg);

    let restarted = f.start().await;
    let mut spec = ContainerSpec::default();
    let limits = json!({"resources": {"limits": {RESOURCE: 1, "example.com/license": 2}}});
    assert!(
        restarted
            .manager
            .prepare("pod", "app", &limits, &[], &mut spec)
            .await
            .is_err()
    );
    assert!(!restarted.manager.has_allocations("pod"));
    let license = json!({"resources": {"limits": {"example.com/license": 2}}});
    restarted
        .manager
        .prepare("other", "app", &license, &[], &mut spec)
        .await?;
    assert!(!restarted.manager.has_allocations("other"));

    let checkpoint: serde_json::Value = serde_json::from_slice(&std::fs::read(
        f.root.path().join("device-plugin-allocations.json"),
    )?)?;
    let resources = checkpoint["resources"]
        .as_array()
        .context("registered resources were not checkpointed")?;
    assert_eq!(resources, &vec![json!(RESOURCE)]);
    Ok(())
}

#[tokio::test]
async fn device_plugin_reads_a_legacy_allocation_checkpoint() -> Result<()> {
    let f = Fixture::new();
    let reg = f.start().await;
    let _plugin = TestPlugin::start(&f.dir, "sample.sock");
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&reg, 2, 2).await;
    prepare(&reg, "one", "app", &[]).await?;
    drop(reg);

    let path = f.root.path().join("device-plugin-allocations.json");
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    let legacy = value
        .get("allocations")
        .cloned()
        .context("checkpoint lost its allocations")?;
    std::fs::write(&path, serde_json::to_vec(&legacy)?)?;

    let restarted = f.start().await;
    assert!(restarted.manager.has_allocations("one"));
    assert!(prepare(&restarted, "one", "app", &[]).await.is_err());
    Ok(())
}

#[tokio::test]
async fn device_plugin_allocate_waits_past_the_registration_deadline() -> Result<()> {
    let f = Fixture::new();
    let reg = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin
        .calls
        .allocate_delay_ms
        .store(10_250, Ordering::Relaxed);
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&reg, 2, 2).await;
    let started = std::time::Instant::now();
    assert_eq!(reg.manager.allocatable_devices()[RESOURCE], ["a", "b"]);
    let spec = prepare(&reg, "pod", "app", &[]).await?;
    assert_eq!(reg.manager.assigned_devices("pod", "app")[RESOURCE], ["b"]);
    assert!(reg.manager.assigned_devices("other", "app").is_empty());
    assert!(reg.manager.assigned_devices("pod", "other").is_empty());
    assert!(started.elapsed() >= Duration::from_secs(10));
    assert_eq!(spec.env, ["DEVICE_ID=b"]);
    assert_eq!(plugin.calls.starts.load(Ordering::Relaxed), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_plugin_admission_blocks_init_until_allocation_succeeds() -> Result<()> {
    use crate::kube::{
        ApiState,
        agent::{Agent, AgentConfig, podcert_e2e::FakeRuntime},
    };

    let f = Fixture::new();
    let reg = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin.calls.fail_allocate.store(true, Ordering::Relaxed);
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&reg, 2, 2).await;
    let api = Arc::new(ApiState::open(None, "127.0.0.1:6443".into(), false)?);
    let agent = Agent::with_overlay(
        FakeRuntime::default(),
        AgentConfig {
            node_name: "n1".into(),
            root_dir: f.root.path().into(),
            node: json!({"metadata": {"name": "n1"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        },
        None,
        Some(reg),
    );
    let rt = agent.runtime().clone();
    let task = tokio::spawn(crate::kube::agent::run_local(api.clone(), agent, 6443));
    wait_for_node_devices(&api).await?;
    api.create_object("", "pods", Some("default"), json!({
        "metadata": {"name": "early"},
        "spec": {
            "nodeName": "n1", "restartPolicy": "Never", "automountServiceAccountToken": false,
            "initContainers": [{"name": "setup", "image": "cached:test"}],
            "containers": [{"name": "app", "image": "cached:test", "resources": {"limits": {RESOURCE: 1}}}]
        }
    })).map_err(|e| anyhow::anyhow!("create test Pod: {e:?}"))?;
    tokio::time::timeout(Duration::from_secs(5), async {
        while plugin.calls.allocations.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("device admission")?;
    assert!(rt.containers.lock().unwrap().is_empty());
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        rt.containers.lock().unwrap().is_empty(),
        "init container started before device allocation succeeded"
    );
    task.abort();
    Ok(())
}

#[tokio::test]
async fn device_plugin_admission_reuses_plain_init_devices() -> Result<()> {
    let f = Fixture::new();
    let reg = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin.health.send_replace(devices(true, false));
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&reg, 2, 1).await;
    let init = json!({"name": "setup", "resources": {"limits": {RESOURCE: 1}}});
    let app = json!({"name": "app", "resources": {"limits": {RESOURCE: 1}}});
    reg.manager
        .admit("pod", &[("setup", &init, false)], &[("app", &app)])
        .await?;
    assert_eq!(plugin.calls.allocations.load(Ordering::Relaxed), 2);
    assert_eq!(plugin.calls.starts.load(Ordering::Relaxed), 0);
    let mut setup = ContainerSpec::default();
    let mut app_spec = ContainerSpec::default();
    reg.manager
        .prepare("pod", "setup", &init, &[], &mut setup)
        .await?;
    reg.manager
        .prepare("pod", "app", &app, &["setup"], &mut app_spec)
        .await?;
    assert_eq!(setup.env, ["DEVICE_ID=a"]);
    assert_eq!(app_spec.env, ["DEVICE_ID=a"]);
    assert_eq!(plugin.calls.allocations.load(Ordering::Relaxed), 2);
    assert_eq!(plugin.calls.starts.load(Ordering::Relaxed), 2);
    let side = json!({"name": "side", "resources": {"limits": {RESOURCE: 1}}});
    assert!(
        reg.manager
            .admit("pod", &[("side", &side, true)], &[])
            .await
            .is_err()
    );
    assert!(prepare(&reg, "other", "app", &[]).await.is_err());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_plugin_keeps_devices_while_runtime_state_is_unknown() -> Result<()> {
    use crate::kube::agent::{
        Agent, AgentConfig, Link,
        podcert_e2e::FakeRuntime,
        protocol::{Frame as AgentFrame, Message as AgentMessage},
        runtime::{LABEL_POD_UID, PodRuntime},
    };

    let f = Fixture::new();
    let registration = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin.health.send_replace(devices(true, false));
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&registration, 2, 1).await;
    let mut spec = prepare(&registration, "first-pod", "app", &[]).await?;
    spec.labels.insert(LABEL_POD_UID.into(), "first-pod".into());
    let agent = Agent::with_overlay(
        FakeRuntime::default(),
        AgentConfig {
            node_name: "n1".into(),
            root_dir: f.root.path().into(),
            node: json!({"metadata": {"name": "n1"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        },
        None,
        Some(registration),
    );
    let runtime = agent.runtime();
    runtime.run_container("sandbox", &spec).await?;
    runtime.state_unknown.store(true, Ordering::Relaxed);
    let (tx, mut frames) = tokio::sync::mpsc::channel(8);
    agent.link.send_replace(Some(Arc::new(Link::new(tx))));
    agent.upsert(json!({
        "metadata": {
            "uid": "first-pod", "namespace": "default", "name": "first",
            "deletionTimestamp": "2026-01-01T00:00:00Z",
        },
        "spec": {
            "nodeName": "n1",
            "containers": [{"name": "app", "image": "x", "resources": {"limits": {(RESOURCE): 1}}}],
        },
    }));
    tokio::time::timeout(Duration::from_secs(3), async {
        while runtime.remove_attempts.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("removal retry while the runtime state is unknown")?;
    assert!(
        tokio::time::timeout(Duration::from_millis(250), frames.recv())
            .await
            .is_err()
    );
    let registration = agent.device_plugins.as_ref().unwrap();
    assert!(registration.manager.has_allocations("first-pod"));
    assert!(
        prepare(registration, "second-pod", "app", &[])
            .await
            .is_err()
    );

    runtime.state_unknown.store(false, Ordering::Relaxed);
    let frame = tokio::time::timeout(Duration::from_secs(8), frames.recv()).await?;
    assert!(
        matches!(frame, Some(AgentFrame::Control(AgentMessage::PodTerminated { uid, .. })) if uid == "first-pod")
    );
    assert!(!registration.manager.has_allocations("first-pod"));
    Ok(())
}

#[tokio::test]
async fn device_plugin_rejects_an_empty_or_corrupt_checkpoint() {
    let f = Fixture::new();
    let path = f.root.path().join("device-plugin-allocations.json");
    std::fs::write(&path, []).unwrap();
    let empty = match Registration::start(f.dir.clone(), f.root.path(), Arc::default()).await {
        Ok(_) => panic!("empty checkpoint was accepted"),
        Err(error) => error,
    };
    assert!(
        format!("{empty:#}").contains("decode device plugin allocation checkpoint"),
        "{empty:#}"
    );
    std::fs::write(&path, b"{").unwrap();
    let corrupt = match Registration::start(f.dir.clone(), f.root.path(), Arc::default()).await {
        Ok(_) => panic!("corrupt checkpoint was accepted"),
        Err(error) => error,
    };
    assert!(
        format!("{corrupt:#}").contains("decode device plugin allocation checkpoint"),
        "{corrupt:#}"
    );
    std::fs::write(&path, b"{}").unwrap();
    let restored = Registration::start(f.dir.clone(), f.root.path(), Arc::default())
        .await
        .unwrap();
    assert!(!restored.manager.has_allocations("pod"));
}

#[tokio::test]
async fn device_plugin_restartable_init_inherits_a_plain_init_device() -> Result<()> {
    let f = Fixture::new();
    let reg = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin.health.send_replace(devices(true, false));
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&reg, 2, 1).await;
    let init = json!({"name": "setup", "resources": {"limits": {RESOURCE: 1}}});
    let side = json!({"name": "side", "resources": {"limits": {RESOURCE: 1}}});
    let app = json!({"name": "app", "resources": {"limits": {RESOURCE: 1}}});
    let error = reg
        .manager
        .admit(
            "pod",
            &[("setup", &init, false), ("side", &side, true)],
            &[("app", &app)],
        )
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("insufficient healthy devices"),
        "{error:#}"
    );
    assert_eq!(plugin.calls.allocations.load(Ordering::Relaxed), 2);
    let mut setup = ContainerSpec::default();
    let mut side_spec = ContainerSpec::default();
    reg.manager
        .prepare("pod", "setup", &init, &[], &mut setup)
        .await?;
    reg.manager
        .prepare("pod", "side", &side, &["setup"], &mut side_spec)
        .await?;
    assert_eq!(setup.env, ["DEVICE_ID=a"]);
    assert_eq!(side_spec.env, ["DEVICE_ID=a"]);
    assert!(prepare(&reg, "pod", "app", &["setup"]).await.is_err());
    assert!(prepare(&reg, "other", "app", &[]).await.is_err());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_plugin_cpu_only_admission_ignores_a_stalled_plugin() -> Result<()> {
    let f = Fixture::new();
    let reg = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin
        .calls
        .allocate_delay_ms
        .store(8_000, Ordering::Relaxed);
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&reg, 2, 2).await;
    let device = json!({"name": "app", "resources": {"limits": {RESOURCE: 1}}});
    let manager = Arc::clone(&reg.manager);
    let slow = tokio::spawn(async move {
        manager
            .admit("slow", &[], &[("app", &device)])
            .await
            .expect("delayed allocation");
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        while plugin.calls.allocations.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("stalled Allocate")?;
    let cpu = json!({"name": "pause", "resources": {"requests": {"cpu": "100m"}}});
    let started = std::time::Instant::now();
    reg.manager.admit("cpu", &[], &[("pause", &cpu)]).await?;
    let mut spec = ContainerSpec::default();
    reg.manager
        .prepare("cpu", "pause", &cpu, &[], &mut spec)
        .await?;
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(!reg.manager.has_allocations("cpu"));
    slow.abort();
    Ok(())
}

#[tokio::test]
async fn device_plugin_registration_options_wait_past_the_dial_deadline() -> Result<()> {
    let f = Fixture::new();
    let reg = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin
        .calls
        .options_delay_ms
        .store(10_250, Ordering::Relaxed);
    let started = std::time::Instant::now();
    let _: api::Empty = rpc(
        &GrpcClient::unix(f.dir.join("kubelet.sock")),
        REGISTER,
        api::RegisterRequest {
            version: "v1beta1".into(),
            endpoint: "sample.sock".into(),
            resource_name: RESOURCE.into(),
            options: None,
        },
        Duration::from_secs(30),
    )
    .await?;
    assert!(started.elapsed() >= Duration::from_secs(10));
    assert!(started.elapsed() < Duration::from_secs(20));
    wait_resources(&reg, 2, 2).await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_plugin_forced_removal_follows_a_failed_stop() -> Result<()> {
    use crate::kube::agent::{
        Agent, AgentConfig, Link,
        podcert_e2e::FakeRuntime,
        protocol::{Frame as AgentFrame, Message as AgentMessage},
        runtime::{LABEL_POD_UID, PodRuntime},
    };

    let f = Fixture::new();
    let registration = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin.health.send_replace(devices(true, false));
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&registration, 2, 1).await;
    let mut spec = prepare(&registration, "first-pod", "app", &[]).await?;
    spec.labels.insert(LABEL_POD_UID.into(), "first-pod".into());
    let agent = Agent::with_overlay(
        FakeRuntime::default(),
        AgentConfig {
            node_name: "n1".into(),
            root_dir: f.root.path().into(),
            node: json!({"metadata": {"name": "n1"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        },
        None,
        Some(registration),
    );
    let runtime = agent.runtime();
    runtime.run_container("sandbox", &spec).await?;
    runtime.stop_fails.store(true, Ordering::Relaxed);
    // Keep the container listed so deletion cannot finish in adopt().
    runtime.removal_blocked.store(true, Ordering::Relaxed);
    let (tx, mut frames) = tokio::sync::mpsc::channel(8);
    agent.link.send_replace(Some(Arc::new(Link::new(tx))));
    agent.upsert(json!({
        "metadata": {
            "uid": "first-pod", "namespace": "default", "name": "first",
            "deletionTimestamp": "2026-01-01T00:00:00Z",
        },
        "spec": {
            "nodeName": "n1",
            "containers": [{"name": "app", "image": "x", "resources": {"limits": {(RESOURCE): 1}}}],
        },
    }));
    tokio::time::timeout(Duration::from_secs(3), async {
        while runtime.stop_attempts.load(Ordering::Relaxed) == 0
            || runtime.remove_attempts.load(Ordering::Relaxed) < 2
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("forced removal after stop failed")?;
    let registration = agent.device_plugins.as_ref().unwrap();
    assert!(registration.manager.has_allocations("first-pod"));
    runtime.removal_blocked.store(false, Ordering::Relaxed);
    let frame = tokio::time::timeout(Duration::from_secs(12), frames.recv()).await?;
    assert!(
        matches!(frame, Some(AgentFrame::Control(AgentMessage::PodTerminated { uid, .. })) if uid == "first-pod")
    );
    let registration = agent.device_plugins.as_ref().unwrap();
    assert!(!registration.manager.has_allocations("first-pod"));
    Ok(())
}

fn hold_link() -> Arc<crate::kube::agent::Link> {
    let (tx, mut frames) = tokio::sync::mpsc::channel(8);
    tokio::spawn(async move { while frames.recv().await.is_some() {} });
    Arc::new(crate::kube::agent::Link::new(tx))
}

fn running_pod(uid: &str) -> serde_json::Value {
    json!({
        "metadata": {"uid": uid, "namespace": "default", "name": "first"},
        "spec": {
            "nodeName": "n1",
            "restartPolicy": "Always",
            "containers": [{"name": "app", "image": "cached:test", "resources": {"limits": {(RESOURCE): 1}}}],
        },
    })
}

fn device_agent(root: &std::path::Path, registration: Registration) -> Arc<crate::kube::agent::Agent<crate::kube::agent::podcert_e2e::FakeRuntime>> {
    use crate::kube::agent::{Agent, AgentConfig};
    let agent = Agent::with_overlay(
        crate::kube::agent::podcert_e2e::FakeRuntime::default(),
        AgentConfig {
            node_name: "n1".into(),
            root_dir: root.into(),
            node: json!({"metadata": {"name": "n1"}}),
            node_ip: "10.0.0.5".into(),
            devices: Default::default(),
            enable_csi: false,
            enable_dra: false,
            service_dataplane: Default::default(),
        },
        None,
        Some(registration),
    );
    agent.link.send_replace(Some(hold_link()));
    agent
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_plugin_inspect_error_does_not_restart_until_the_exit_is_proven() -> Result<()> {
    let f = Fixture::new();
    let registration = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin.health.send_replace(devices(true, false));
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&registration, 2, 1).await;
    let agent = device_agent(f.root.path(), registration);
    let registration = agent.device_plugins.as_ref().unwrap();
    let runtime = agent.runtime();
    runtime.inspect_fails.store(true, Ordering::Relaxed);
    agent.upsert(running_pod("first-pod"));
    tokio::time::timeout(Duration::from_secs(5), async {
        while plugin.calls.starts.load(Ordering::Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .context("container start while inspect is failing")?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(plugin.calls.starts.load(Ordering::Relaxed), 1);
    assert_eq!(runtime.containers.lock().unwrap().len(), 1);
    let id = runtime.containers.lock().unwrap().keys().next().unwrap().clone();
    runtime.exit_tx.lock().unwrap().as_ref().unwrap().send(id).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(plugin.calls.starts.load(Ordering::Relaxed), 1, "inspect error restarted a live attempt");
    assert!(registration.manager.has_allocations("first-pod"));
    assert!(prepare(registration, "second-pod", "app", &[]).await.is_err());

    runtime.inspect_fails.store(false, Ordering::Relaxed);
    runtime.force_exited.store(true, Ordering::Relaxed);
    tokio::time::timeout(Duration::from_secs(3), async {
        while plugin.calls.starts.load(Ordering::Relaxed) < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("restart after inspect recovered")?;
    assert!(registration.manager.has_allocations("first-pod"));
    assert!(prepare(registration, "second-pod", "app", &[]).await.is_err());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_plugin_unknown_status_does_not_restart_until_the_exit_is_proven() -> Result<()> {
    let f = Fixture::new();
    let registration = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin.health.send_replace(devices(true, false));
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&registration, 2, 1).await;
    let agent = device_agent(f.root.path(), registration);
    let registration = agent.device_plugins.as_ref().unwrap();
    let runtime = agent.runtime();
    runtime.state_unknown.store(true, Ordering::Relaxed);
    agent.upsert(running_pod("first-pod"));
    tokio::time::timeout(Duration::from_secs(5), async {
        while plugin.calls.starts.load(Ordering::Relaxed) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .context("container start while status is unknown")?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(plugin.calls.starts.load(Ordering::Relaxed), 1);
    let id = runtime.containers.lock().unwrap().keys().next().unwrap().clone();
    runtime.exit_tx.lock().unwrap().as_ref().unwrap().send(id).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(plugin.calls.starts.load(Ordering::Relaxed), 1, "unknown status restarted a live attempt");
    runtime.state_unknown.store(false, Ordering::Relaxed);
    runtime.force_exited.store(true, Ordering::Relaxed);
    tokio::time::timeout(Duration::from_secs(3), async {
        while plugin.calls.starts.load(Ordering::Relaxed) < 2 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("restart after unknown status became an exit")?;
    assert!(registration.manager.has_allocations("first-pod"));
    Ok(())
}

#[tokio::test]
async fn device_plugin_cold_created_waits_for_checkpointed_devices_and_pre_start() -> Result<()> {
    use crate::kube::agent::{
        pod::{self, PodMsg},
        protocol::{Frame as AgentFrame, Message as AgentMessage},
        runtime::{LABEL_CONTAINER, LABEL_HASH, LABEL_POD_UID, LABEL_ROLE, RuntimeContainer, RuntimeContainerState},
    };
    use crate::kube::controllers::util::hash_of;
    use tokio::sync::mpsc;

    let f = Fixture::new();
    let uid = "first-pod";
    let id = "adopted";
    let reg = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "original.sock");
    f.register("v1beta1", RESOURCE, "original.sock").await?;
    wait_resources(&reg, 2, 2).await;
    assert_eq!(prepare(&reg, uid, "app", &[]).await?.env, ["DEVICE_ID=b"]);
    drop(reg);
    drop(plugin);

    let reg = f.start().await;
    let agent = device_agent(f.root.path(), reg);
    let mut frames = agent.install_test_link();
    let rt = agent.runtime();
    rt.split_start.store(true, Ordering::Relaxed);
    let mut pod = running_pod(uid);
    pod["spec"]["restartPolicy"] = json!("Never");
    rt.listed.lock().unwrap().extend([
        RuntimeContainer {
            id: "sandbox".into(),
            state: RuntimeContainerState::Running,
            labels: [(LABEL_POD_UID.into(), uid.into()), (LABEL_ROLE.into(), "sandbox".into())].into(),
        },
        RuntimeContainer {
            id: id.into(),
            state: RuntimeContainerState::Created,
            labels: [
                (LABEL_POD_UID.into(), uid.into()), (LABEL_CONTAINER.into(), "app".into()),
                (LABEL_HASH.into(), hash_of(&pod["spec"]["containers"][0])),
            ].into(),
        },
    ]);
    let (tx, rx) = mpsc::unbounded_channel();
    let worker = tokio::spawn(pod::run(agent.clone(), pod, tx.clone(), rx));

    async fn waiting(frames: &mut mpsc::Receiver<AgentFrame>, message: &str) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(4), async {
            while let Some(frame) = frames.recv().await {
                if let AgentFrame::Control(AgentMessage::PodStatus { status, .. }) = frame
                    && status.pointer("/containerStatuses/0/state/waiting/message")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|actual| actual.contains(message))
                {
                    return;
                }
            }
            panic!("agent status stream closed");
        }).await.with_context(|| format!("waiting for {message}"))
    }

    waiting(&mut frames, "no registered device plugin").await?;
    assert!(rt.start_calls.lock().unwrap().is_empty());

    let replacement = TestPlugin::start(&f.dir, "replacement.sock");
    replacement.health.send_replace(devices(true, false));
    f.register("v1beta1", RESOURCE, "replacement.sock").await?;
    let reg = agent.device_plugins.as_ref().unwrap();
    wait_resources(reg, 2, 1).await;
    tx.send(PodMsg::Died(id.into()))?;
    waiting(&mut frames, "allocated devices are unavailable or unhealthy").await?;
    assert!(rt.start_calls.lock().unwrap().is_empty());
    assert_eq!(replacement.calls.starts.load(Ordering::Relaxed), 0);

    replacement.calls.fail_pre_start.store(true, Ordering::Relaxed);
    replacement.health.send_replace(devices(true, true));
    wait_resources(reg, 2, 2).await;
    tx.send(PodMsg::Died(id.into()))?;
    waiting(&mut frames, "PreStartContainer").await?;
    assert!(rt.start_calls.lock().unwrap().is_empty());

    replacement.calls.fail_pre_start.store(false, Ordering::Relaxed);
    tx.send(PodMsg::Died(id.into()))?;
    tokio::time::timeout(Duration::from_secs(4), async {
        while rt.start_calls.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await?;
    assert_eq!(*rt.start_calls.lock().unwrap(), [id]);
    assert!(rt.create_calls.lock().unwrap().is_empty());
    assert_eq!(replacement.calls.allocations.load(Ordering::Relaxed), 0);
    assert!(replacement.calls.starts.load(Ordering::Relaxed) >= 2);
    tx.send(PodMsg::Delete { force: false })?;
    worker.await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_plugin_cold_adoption_reconciles_an_exit_without_an_event() -> Result<()> {
    use crate::kube::agent::runtime::{LABEL_ATTEMPT, LABEL_CONTAINER, LABEL_HASH, LABEL_POD_UID, LABEL_ROLE};
    use crate::kube::controllers::util::hash_of;

    let f = Fixture::new();
    let registration = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin.health.send_replace(devices(true, false));
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&registration, 2, 1).await;
    prepare(&registration, "first-pod", "app", &[]).await?;
    let previous_starts = plugin.calls.starts.load(Ordering::Relaxed);
    let agent = device_agent(f.root.path(), registration);
    let runtime = agent.runtime();
    let pod = running_pod("first-pod");
    runtime.containers.lock().unwrap().extend([
        ("sandbox".into(), ContainerSpec {
            labels: std::collections::HashMap::from([
                (LABEL_POD_UID.into(), "first-pod".into()), (LABEL_ROLE.into(), "sandbox".into()),
            ]),
            ..ContainerSpec::default()
        }),
        ("adopted".into(), ContainerSpec {
            labels: std::collections::HashMap::from([
                (LABEL_POD_UID.into(), "first-pod".into()), (LABEL_CONTAINER.into(), "app".into()),
                (LABEL_HASH.into(), hash_of(&pod["spec"]["containers"][0])), (LABEL_ATTEMPT.into(), "4".into()),
            ]),
            ..ContainerSpec::default()
        }),
    ]);
    runtime.state_unknown.store(true, Ordering::Relaxed);
    runtime.force_exited.store(true, Ordering::Relaxed);
    agent.upsert(pod);

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let restarted = runtime.containers.lock().unwrap().values().any(|spec| {
                spec.labels.get(LABEL_CONTAINER).is_some_and(|name| name == "app")
                    && spec.labels.get(LABEL_ATTEMPT).is_some_and(|attempt| attempt == "5")
            });
            if restarted {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.context("restart after adopting the exit without an event")?;
    assert_eq!(plugin.calls.starts.load(Ordering::Relaxed), previous_starts + 1);
    assert!(agent.device_plugins.as_ref().unwrap().manager.has_allocations("first-pod"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_plugin_keeps_the_old_attempt_until_its_removal_is_proven() -> Result<()> {
    use std::collections::HashMap;
    use crate::kube::agent::runtime::{LABEL_ATTEMPT, LABEL_CONTAINER, LABEL_HASH, LABEL_POD_UID, LABEL_ROLE};

    let f = Fixture::new();
    let registration = f.start().await;
    let plugin = TestPlugin::start(&f.dir, "sample.sock");
    plugin.health.send_replace(devices(true, false));
    f.register("v1beta1", RESOURCE, "sample.sock").await?;
    wait_resources(&registration, 2, 1).await;
    prepare(&registration, "first-pod", "app", &[]).await?;
    let earlier_starts = plugin.calls.starts.load(Ordering::Relaxed);
    let agent = device_agent(f.root.path(), registration);
    let registration = agent.device_plugins.as_ref().unwrap();
    let runtime = agent.runtime();
    runtime.containers.lock().unwrap().insert(
        "sandbox".into(),
        ContainerSpec {
            labels: HashMap::from([
                (LABEL_POD_UID.into(), "first-pod".into()),
                (LABEL_ROLE.into(), "sandbox".into()),
            ]),
            ..ContainerSpec::default()
        },
    );
    runtime.containers.lock().unwrap().insert(
        "old-attempt".into(),
        ContainerSpec {
            labels: HashMap::from([
                (LABEL_POD_UID.into(), "first-pod".into()),
                (LABEL_CONTAINER.into(), "app".into()),
                (LABEL_ATTEMPT.into(), "4".into()),
                (LABEL_HASH.into(), "stale".into()),
                (LABEL_ROLE.into(), "container".into()),
            ]),
            ..ContainerSpec::default()
        },
    );
    runtime.removal_blocked.store(true, Ordering::Relaxed);
    agent.upsert(running_pod("first-pod"));
    tokio::time::timeout(Duration::from_secs(3), async {
        while runtime.remove_attempts.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("removal of the spec-hash-mismatched attempt")?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(runtime.containers.lock().unwrap().contains_key("old-attempt"));
    assert_eq!(runtime.containers.lock().unwrap().len(), 2);
    assert_eq!(plugin.calls.starts.load(Ordering::Relaxed), earlier_starts, "a new attempt started beside the old one");
    assert!(registration.manager.has_allocations("first-pod"));
    assert!(prepare(registration, "second-pod", "app", &[]).await.is_err());

    runtime.removal_is_unconfirmed.store(true, Ordering::Relaxed);
    runtime.removal_blocked.store(false, Ordering::Relaxed);
    let attempts = runtime.remove_attempts.load(Ordering::Relaxed);
    tokio::time::timeout(Duration::from_secs(6), async {
        while runtime.remove_attempts.load(Ordering::Relaxed) == attempts {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("removal acknowledgement before the old attempt disappeared")?;
    assert!(runtime.containers.lock().unwrap().contains_key("old-attempt"));
    assert_eq!(plugin.calls.starts.load(Ordering::Relaxed), earlier_starts);
    runtime.removal_is_unconfirmed.store(false, Ordering::Relaxed);
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let replaced = {
                let containers = runtime.containers.lock().unwrap();
                !containers.contains_key("old-attempt")
                    && containers.values().any(|spec| spec.env.iter().any(|entry| entry.starts_with("DEVICE_ID=")))
            };
            if replaced && plugin.calls.starts.load(Ordering::Relaxed) > earlier_starts {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .context("fresh attempt after the old one was removed")?;
    assert!(plugin.calls.starts.load(Ordering::Relaxed) > earlier_starts);
    assert!(registration.manager.has_allocations("first-pod"));
    assert!(prepare(registration, "second-pod", "app", &[]).await.is_err());
    Ok(())
}
