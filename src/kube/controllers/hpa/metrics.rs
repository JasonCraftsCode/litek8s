use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{StreamExt, stream};
use tokio::time::Instant;

use serde_json::{Value, json};

use crate::kube::{aggregator, cel, quantity, rbac, server::ApiState};
use crate::obs::{resource_metrics, tsdb};

use super::{adapter, api as hpa_api, util};

const ACCOUNT: &str = "horizontal-pod-autoscaler";
const ACCOUNT_NS: &str = "kube-system";
const ROLE: &str = "system:litek8s:hpa-resource-metrics";
const MAX_REQUESTS_PER_COLLECTION: usize = 4;

/// Keep the controller's deadline and sample validation independent of the
/// metrics provider and compare against the lifetime of each live Pod.
#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub(super) timestamp: i64,
    pub(super) window: i64,
    pub(super) cpu: Option<f64>,
    pub(super) memory: Option<f64>,
}

impl Sample {
    pub(super) fn from_builtin(usage: resource_metrics::Usage, has_memory: bool) -> Self {
        Self {
            timestamp: usage.ts,
            window: usage.window_ms,
            // Match the milli-value of the nanocore quantity served by metrics.k8s.io.
            cpu: (usage.cpu_cores.is_finite() && usage.cpu_cores >= 0.0)
                .then_some(((usage.cpu_cores * 1e9).round() / 1e6).ceil()),
            memory: has_memory.then_some(usage.memory_bytes * 1000.0),
        }
    }

    fn from_aggregate(pod: &Value, container: &Value) -> Option<Self> {
        let timestamp = util::parse_time(pod["timestamp"].as_str()?)?.timestamp_millis();
        let nanos = cel::eval::parse_go_duration(pod["window"].as_str()?).ok()?;
        // Keep the start of the sampled interval conservative when comparing
        // it with the millisecond Pod and container timestamps.
        let window = u64::try_from(nanos).ok()?.div_ceil(1_000_000) as i64;
        let usage = |name: &str| {
            quantity::nonnegative_milli_value(&container["usage"][name]).map(|value| value as f64)
        };
        Some(Self {
            timestamp,
            window,
            cpu: usage("cpu"),
            memory: usage("memory"),
        })
    }
}

pub(super) type PodSamples = HashMap<String, BTreeMap<String, Sample>>;

pub(super) fn builtin(api: &ApiState, namespace: &str) -> anyhow::Result<PodSamples> {
    let Some(obs) = api.obs.get() else {
        anyhow::bail!("no resource metrics API is configured");
    };
    Ok(resource_metrics::container_samples(
        &obs.source(),
        tsdb::now_ms(),
        obs.config.interval.as_millis() as i64,
        Some(namespace),
        Sample::from_builtin,
    )
    .into_iter()
    .map(|((_, pod), samples)| (pod, samples))
    .collect())
}

pub(super) fn selected_api_service(api: &ApiState) -> Option<Value> {
    aggregator::service_for(api, resource_metrics::GROUP, resource_metrics::VERSION)
}

fn bootstrap_identity(api: &ApiState, role: &str, rules: Value) -> anyhow::Result<()> {
    use rbac::GROUP as RBAC;
    for (group, plural, namespace, object) in [
        (
            "",
            "serviceaccounts",
            Some(ACCOUNT_NS),
            json!({"metadata": {"name": ACCOUNT}}),
        ),
        (
            RBAC,
            "clusterroles",
            None,
            json!({
                "metadata": {"name": role},
                "rules": rules,
            }),
        ),
        (
            RBAC,
            "clusterrolebindings",
            None,
            json!({
                "metadata": {"name": role},
                "roleRef": {"apiGroup": RBAC, "kind": "ClusterRole", "name": role},
                "subjects": [{"kind": "ServiceAccount", "name": ACCOUNT, "namespace": ACCOUNT_NS}],
            }),
        ),
    ] {
        let name = util::name(&object);
        if api
            .get_object(group, plural, namespace.unwrap_or_default(), &name)
            .is_none()
            && let Err(error) = api.create_object(group, plural, namespace, object)
            && !error.is_already_exists()
        {
            anyhow::bail!("creating the autoscaler's metrics identity: {error}");
        }
    }
    Ok(())
}

fn user() -> rbac::UserInfo {
    rbac::UserInfo {
        username: format!("system:serviceaccount:{ACCOUNT_NS}:{ACCOUNT}"),
        groups: vec![
            "system:serviceaccounts".into(),
            format!("system:serviceaccounts:{ACCOUNT_NS}"),
        ],
        ..Default::default()
    }
    .authenticated()
}

pub(super) fn adapter_user(api: &ApiState) -> anyhow::Result<rbac::UserInfo> {
    bootstrap_identity(
        api,
        "system:litek8s:hpa-adapter-metrics",
        json!([{
            "apiGroups": [aggregator::CUSTOM_METRICS, aggregator::EXTERNAL_METRICS],
            "resources": ["*"],
            "verbs": ["get", "list"]
        }]),
    )?;
    Ok(user())
}

pub(super) fn credential(api: &Arc<ApiState>, namespace: &str) -> anyhow::Result<String> {
    bootstrap_identity(
        api,
        ROLE,
        json!([{
            "apiGroups": [resource_metrics::GROUP], "resources": ["pods"], "verbs": ["list"]
        }]),
    )?;
    let user = user();
    if api.authz.mode == rbac::Mode::Rbac {
        let attributes =
            rbac::Attributes::resource("list", resource_metrics::GROUP, "pods", namespace, "");
        if !api.rbac.policy(api).authorize(&user, &attributes).allowed {
            anyhow::bail!("the autoscaler's ServiceAccount cannot list resource metrics");
        }
    }
    // The extension may delegate token authentication and the list
    // authorization back to us. This audience excludes the Kubernetes API.
    let (token, _) = api.mint_token(
        ACCOUNT_NS,
        ACCOUNT,
        vec!["https://metrics.k8s.io".into()],
        120,
        None,
    )?;
    Ok(token)
}

pub(super) async fn aggregate(
    api: Arc<ApiState>,
    service: Value,
    namespace: String,
    token: String,
) -> anyhow::Result<PodSamples> {
    let pods = aggregator::pod_metrics(&api, &service, &namespace, &token).await?;
    Ok(pods
        .into_iter()
        .filter_map(|pod| {
            if pod.pointer("/metadata/namespace").and_then(Value::as_str)
                != Some(namespace.as_str())
            {
                return None;
            }
            let name = pod.pointer("/metadata/name")?.as_str()?.to_owned();
            let containers = pod["containers"]
                .as_array()?
                .iter()
                .filter_map(|c| {
                    Some((
                        c["name"].as_str()?.to_owned(),
                        Sample::from_aggregate(&pod, c)?,
                    ))
                })
                .collect();
            Some((name, containers))
        })
        .collect())
}

/// A pending request remains valid while its endpoint and query are the same.
pub(super) fn endpoint(mut service: Value) -> Value {
    json!({
        "metadata": {"uid": service["metadata"]["uid"].take()},
        "spec": service["spec"].take()
    })
}

type AdapterQueries = Vec<(usize, Result<adapter::Query, String>)>;

#[derive(PartialEq, Eq)]
pub(super) struct Plan {
    uses_resource: bool,
    resource: Option<Value>,
    adapter: AdapterQueries,
}

pub(super) struct Samples {
    pub(super) resource: anyhow::Result<PodSamples>,
    pub(super) adapter: HashMap<usize, anyhow::Result<Vec<Value>>>,
    pub(super) resource_max_age: i64,
}

impl Plan {
    pub(super) fn new(api: &ApiState, namespace: &str, hpa: &Value, selector: &str) -> Self {
        let mut uses_resource = false;
        let mut adapter = Vec::new();
        for (index, metric) in hpa["spec"]["metrics"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            match hpa_api::metric_key(metric) {
                Some("resource" | "containerResource") => uses_resource = true,
                _ => {
                    adapter.push((
                        index,
                        adapter::Query::new(api, namespace, metric, selector)
                            .map_err(|error| error.to_string()),
                    ));
                }
            }
        }
        let resource = uses_resource
            .then(|| selected_api_service(api))
            .flatten()
            .map(endpoint);
        Self {
            uses_resource,
            resource,
            adapter,
        }
    }

    pub(super) fn uses_network(&self) -> bool {
        self.resource.is_some() || self.adapter.iter().any(|(_, query)| query.is_ok())
    }

    pub(super) fn local(&self, api: &ApiState, namespace: &str) -> Samples {
        let (resource, resource_max_age) = if self.resource.is_some() {
            (
                Err(anyhow::anyhow!(
                    "the resource metrics request ended without a result"
                )),
                60_000,
            )
        } else {
            self.local_resource(api, namespace)
        };
        Samples {
            resource,
            resource_max_age,
            adapter: self
                .adapter
                .iter()
                .map(|(index, query)| {
                    let error = query
                        .as_ref()
                        .err()
                        .map(String::as_str)
                        .unwrap_or("the metric adapter request ended without a result");
                    (*index, Err(anyhow::anyhow!("{error}")))
                })
                .collect(),
        }
    }

    fn local_resource(&self, api: &ApiState, namespace: &str) -> (anyhow::Result<PodSamples>, i64) {
        let age = api.obs.get().map_or(30_000, |obs| {
            (obs.config.interval.as_millis() as i64 * 3).max(30_000)
        });
        let pods = if self.uses_resource {
            builtin(api, namespace)
        } else {
            Ok(PodSamples::new())
        };
        (pods, age)
    }

    /// Prepare credentials in the controller task, under its Raft leader
    /// or etcd writer scope. Only the reads run in the spawned task.
    pub(super) fn prepare_collection(
        self: Arc<Self>,
        api: Arc<ApiState>,
        namespace: String,
    ) -> impl Future<Output = Samples> {
        let user = self
            .adapter
            .iter()
            .any(|(_, query)| query.is_ok())
            .then(|| adapter_user(&api));
        let resource_token = self.resource.as_ref().map(|_| credential(&api, &namespace));
        async move {
            let deadline = Instant::now() + Duration::from_secs(5);
            let resource = async {
                match (self.resource.as_ref(), resource_token) {
                    (Some(service), Some(Ok(token))) => (
                        aggregate(api.clone(), service.clone(), namespace.clone(), token).await,
                        60_000,
                    ),
                    (_, Some(Err(error))) => (Err(error), 60_000),
                    _ => self.local_resource(&api, &namespace),
                }
            };
            let queries = (0..self.adapter.len()).map(|position| {
                let (index, query) = &self.adapter[position];
                let api = &api;
                let user = &user;
                async move {
                    let result = match (query, user) {
                        (Ok(query), Some(Ok(user))) => query.fetch(api, user, deadline).await,
                        (Err(error), _) => Err(anyhow::anyhow!("{error}")),
                        (_, Some(Err(error))) => Err(anyhow::anyhow!("{error:#}")),
                        _ => Err(anyhow::anyhow!(
                            "the metric adapter identity is unavailable"
                        )),
                    };
                    (*index, result)
                }
            });
            let adapter_slots = MAX_REQUESTS_PER_COLLECTION - usize::from(self.resource.is_some());
            let adapter = stream::iter(queries)
                .buffer_unordered(adapter_slots)
                .collect();
            let ((resource, resource_max_age), adapter) = tokio::join!(resource, adapter);
            Samples {
                resource,
                adapter,
                resource_max_age,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    fn register_adapter(
        api: &ApiState,
        name: &str,
        group: &str,
        version: &str,
        listener: &tokio::net::TcpListener,
        ca: &str,
    ) -> anyhow::Result<()> {
        api.create_object(
            "",
            "services",
            Some("default"),
            json!({
                "metadata": {"name": name}, "spec": {"ports": [{"port": 443}]}
            }),
        )?;
        api.create_object("", "endpoints", Some("default"), json!({
            "metadata": {"name": name},
            "subsets": [{"addresses": [{"ip": "127.0.0.1"}], "ports": [{"port": listener.local_addr()?.port()}]}]
        }))?;
        register_metrics_api(api, name, group, version, ca)
    }

    fn register_metrics_api(
        api: &ApiState,
        name: &str,
        group: &str,
        version: &str,
        ca: &str,
    ) -> anyhow::Result<()> {
        api.create_object("apiregistration.k8s.io", "apiservices", None, json!({
            "metadata": {"name": format!("{version}.{group}")},
            "spec": {"group": group, "version": version, "groupPriorityMinimum": 100, "versionPriority": 100,
                "service": {"name": name, "namespace": "default", "port": 443},
                "caBundle": base64::engine::general_purpose::STANDARD.encode(ca)}
        }))?;
        Ok(())
    }

    #[tokio::test]
    async fn adapter_http_requests_are_bounded_and_cancelled_with_the_collection()
    -> anyhow::Result<()> {
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

        use http_body_util::StreamBody;
        use hyper::{
            Response,
            body::{Bytes, Frame},
            server::conn::http1,
            service::service_fn,
        };
        use hyper_util::rt::TokioIo;
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use tokio::{net::TcpListener, sync::mpsc, task::JoinSet, time::timeout};

        use super::super::{Controller, MAX_METRIC_COLLECTIONS};

        struct ActiveRequest {
            count: Arc<AtomicUsize>,
            activity: mpsc::UnboundedSender<bool>,
        }

        impl Drop for ActiveRequest {
            fn drop(&mut self) {
                self.count.fetch_sub(1, Relaxed);
                let _ = self.activity.send(false);
            }
        }

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let cert = rcgen::generate_simple_self_signed(vec!["adapter.default.svc".into()])?;
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()).into(),
        )?;
        register_adapter(
            &api,
            "adapter",
            aggregator::EXTERNAL_METRICS,
            "v1beta1",
            &listener,
            &cert.cert.pem(),
        )?;

        register_metrics_api(
            &api,
            "adapter",
            resource_metrics::GROUP,
            resource_metrics::VERSION,
            &cert.cert.pem(),
        )?;

        let (activity, mut events) = mpsc::unbounded_channel();
        let count = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut server = JoinSet::<std::io::Result<()>>::new();
        server.spawn({
            let count = count.clone();
            let peak = peak.clone();
            async move {
                let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
                let mut connections = JoinSet::new();
                loop {
                    let (socket, _) = match listener.accept().await {
                        Ok(connection) => connection,
                        Err(error) => return Err(error),
                    };
                    let acceptor = acceptor.clone();
                    let activity = activity.clone();
                    let count = count.clone();
                    let peak = peak.clone();
                    connections.spawn(async move {
                        let io = acceptor.accept(socket).await?;
                        let service = service_fn(move |_| {
                            let count = count.clone();
                            let peak = peak.clone();
                            let activity = activity.clone();
                            async move {
                                peak.fetch_max(count.fetch_add(1, Relaxed) + 1, Relaxed);
                                let _ = activity.send(true);
                                let active = ActiveRequest { count, activity };
                                // Send headers, then hold the request open in the body.
                                let stalled = stream::poll_fn(move |_| {
                                    let _ = &active;
                                    std::task::Poll::<
                                        Option<Result<Frame<Bytes>, std::convert::Infallible>>,
                                    >::Pending
                                });
                                Ok::<_, std::convert::Infallible>(Response::new(StreamBody::new(
                                    stalled,
                                )))
                            }
                        });
                        // Cancelling the client may close the socket without a TLS shutdown.
                        let _ = http1::Builder::new()
                            .serve_connection(TokioIo::new(io), service)
                            .await;
                        anyhow::Ok(())
                    });
                }
            }
        });

        let external = (0..MAX_REQUESTS_PER_COLLECTION + 2)
            .map(|i| json!({"type": "External", "external": {"metric": {"name": format!("backlog-{i}")}}}))
            .collect::<Vec<_>>();
        let external_only = json!({"spec": {"metrics": external}});
        let mut mixed = external;
        mixed.push(json!({"type": "Resource", "resource": {"name": "cpu"}}));
        let mixed = json!({"spec": {"metrics": mixed}});
        let mut controller = Controller::default();
        let start = |controller: &mut Controller, index| {
            let hpa = if index == 0 { &external_only } else { &mixed };
            assert!(
                controller
                    .samples(&api, "default", &format!("hpa-{index}"), hpa, "")
                    .is_none()
            );
        };
        let limit = MAX_REQUESTS_PER_COLLECTION * MAX_METRIC_COLLECTIONS;
        let prompt = Duration::from_secs(1);
        start(&mut controller, 0);
        for _ in 0..MAX_REQUESTS_PER_COLLECTION {
            assert_eq!(timeout(prompt, events.recv()).await?, Some(true));
        }
        assert!(
            timeout(Duration::from_millis(100), events.recv())
                .await
                .is_err()
        );
        assert_eq!(peak.load(Relaxed), MAX_REQUESTS_PER_COLLECTION);
        for index in 1..=MAX_METRIC_COLLECTIONS {
            start(&mut controller, index);
        }
        for _ in MAX_REQUESTS_PER_COLLECTION..limit {
            assert_eq!(timeout(prompt, events.recv()).await?, Some(true));
        }
        assert!(
            timeout(Duration::from_millis(100), events.recv())
                .await
                .is_err()
        );
        assert_eq!(peak.load(Relaxed), limit);

        controller.forget("default", "hpa-0");
        start(&mut controller, MAX_METRIC_COLLECTIONS);
        assert!(
            !controller
                .requests
                .contains_key(&("default".into(), format!("hpa-{MAX_METRIC_COLLECTIONS}")))
        );
        for _ in 0..MAX_REQUESTS_PER_COLLECTION {
            assert_eq!(timeout(prompt, events.recv()).await?, Some(false));
        }
        drop(controller);
        for _ in MAX_REQUESTS_PER_COLLECTION..limit {
            assert_eq!(timeout(prompt, events.recv()).await?, Some(false));
        }
        assert_eq!(count.load(Relaxed), 0);
        assert_eq!(peak.load(Relaxed), limit);
        assert!(
            timeout(Duration::from_millis(100), events.recv())
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn replacement_and_replica_bounds_wait_for_the_cancelled_collection() -> anyhow::Result<()>
    {
        use super::super::{Controller, Request};
        use tokio::{net::TcpListener, sync::oneshot, time::timeout};

        let api = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let cert = rcgen::generate_simple_self_signed(vec!["adapter.default.svc".into()])?;
        register_adapter(
            &api,
            "adapter",
            aggregator::EXTERNAL_METRICS,
            "v1beta1",
            &listener,
            &cert.cert.pem(),
        )?;
        let external = |name| {
            json!({"spec": {"metrics": [
                {"type": "External", "external": {"metric": {"name": name}}}
            ]}})
        };
        let plan = Arc::new(Plan::new(&api, "default", &external("old"), ""));
        assert!(plan.uses_network());

        api.create_object(
            "apps",
            "deployments",
            Some("default"),
            json!({
                "metadata": {"name":"web"},
                "spec": {
                    "replicas": 1,
                    "selector":{"matchLabels":{"app":"web"}},
                    "template": {
                        "metadata":{"labels":{"app":"web"}},
                        "spec":{"containers":[{"name":"web", "image":"busybox"}]}
                    }
                }
            }),
        )?;
        api.create_object(
            "autoscaling",
            "horizontalpodautoscalers",
            Some("default"),
            json!({
                "metadata":{"name":"test"},
                "spec":{
                    "scaleTargetRef":{"apiVersion":"apps/v1", "kind":"Deployment", "name":"web"},
                    "minReplicas":2, "maxReplicas":4,
                    "metrics":[{"type":"External", "external":{
                        "metric":{"name":"old"}, "target":{"type":"Value", "value":"1"}
                    }}]
                }
            }),
        )?;

        for out_of_bounds in [false, true] {
            let mut controller = Controller::default();
            let key = ("default".to_owned(), "test".to_owned());
            let (send, received) = oneshot::channel();
            let (started, running) = oneshot::channel();
            let (release, finish) = std::sync::mpsc::channel();
            let task = tokio::spawn(async move {
                // Keep the future in a poll after abort() so cancellation is observable.
                tokio::task::block_in_place(|| {
                    let _ = started.send(());
                    let _ = finish.recv();
                });
                std::future::pending::<()>().await;
                drop(send);
            });
            let old = Some(task.id());
            controller.requests.insert(
                key.clone(),
                Request {
                    plan: plan.clone(),
                    task: controller.track(&key,task),
                    received,
                    cancelled: false,
                },
            );
            let deadline = Duration::from_secs(2);
            timeout(deadline, running).await??;

            let replacement = external("new");
            if out_of_bounds {
                controller.reconcile(&api, "default", "test").await?;
                assert_eq!(controller.requests[&key].task.id(), old);
                assert!(controller.requests[&key].cancelled);
                let scaled = api
                    .get_object("apps", "deployments", "default", "web")
                    .unwrap();
                assert_eq!(scaled["spec"]["replicas"], 2);
            }
            assert!(
                controller
                    .samples(&api, "default", "test", &replacement, "")
                    .is_none()
            );
            assert_eq!(controller.requests[&key].task.id(), old);
            assert!(controller.requests[&key].cancelled);
            release.send(())?;
            timeout(deadline, async {
                while !controller.requests[&key].task.is_finished() {
                    tokio::task::yield_now().await;
                }
            })
            .await?;

            assert!(
                controller
                    .samples(&api, "default", "test", &replacement, "")
                    .is_none()
            );
            assert_ne!(controller.requests[&key].task.id(), old);
        }
        Ok(())
    }

    #[tokio::test]
    async fn slow_metric_does_not_starve_a_healthy_metric_in_either_order() -> anyhow::Result<()> {
        use http_body_util::Full;
        use hyper::{
            Request, Response,
            body::{Bytes, Incoming},
        };
        use hyper_util::rt::TokioIo;
        use rustls::pki_types::PrivatePkcs8KeyDer;
        use tokio::net::TcpListener;

        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.set_authorization_mode(rbac::Mode::Rbac);
        let api = Arc::new(api);
        let slow = TcpListener::bind("127.0.0.1:0").await?;
        let healthy = TcpListener::bind("127.0.0.1:0").await?;
        let cert = rcgen::generate_simple_self_signed(vec!["healthy.default.svc".into()])?;
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()).into(),
        )?;
        for (name, group, version, listener) in [
            ("slow", aggregator::CUSTOM_METRICS, "v1beta2", &slow),
            ("healthy", aggregator::EXTERNAL_METRICS, "v1beta1", &healthy),
        ] {
            register_adapter(&api, name, group, version, listener, &cert.cert.pem())?;
        }

        // Keep the slow listener open without completing either TLS handshake.
        let _slow = slow;
        let mut server = tokio::task::JoinSet::new();
        server.spawn(async move {
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            for _ in 0..2 {
                let io = acceptor.accept(healthy.accept().await?.0).await?;
                let service = hyper::service::service_fn(|request: Request<Incoming>| async move {
                    assert_eq!(
                        request.uri().path(),
                        "/apis/external.metrics.k8s.io/v1beta1/namespaces/default/backlog"
                    );
                    Ok::<_, std::convert::Infallible>(Response::new(Full::new(Bytes::from_static(
                        br#"{"kind":"ExternalMetricValueList","items":[{"value":"100"}]}"#,
                    ))))
                });
                hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(io), service)
                    .await?;
            }
            anyhow::Ok(())
        });
        let pods = json!({"type": "Pods", "pods": {"metric": {"name": "backlog"}}});
        let external = json!({"type": "External", "external": {"metric": {"name": "backlog"}}});
        let plan = |metrics| {
            Arc::new(Plan::new(
                &api,
                "default",
                &json!({"spec": {"metrics": metrics}}),
                "app=worker",
            ))
            .prepare_collection(api.clone(), "default".into())
        };
        let (slow_first, healthy_first) = tokio::join!(
            plan([pods.clone(), external.clone()]),
            plan([external, pods]),
        );
        for (mut samples, slow_index, healthy_index) in [(slow_first, 0, 1), (healthy_first, 1, 0)]
        {
            let error = samples.adapter.remove(&slow_index).unwrap().unwrap_err();
            assert!(error.to_string().contains("timed out"), "{error:#}");
            let values = samples.adapter.remove(&healthy_index).unwrap()?;
            assert_eq!(values, [json!({"value": "100"})]);
        }
        server.join_next().await.unwrap()??;
        Ok(())
    }

    #[test]
    fn aggregate_credential_has_its_own_audience_and_a_read_only_identity() -> anyhow::Result<()> {
        let mut api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        api.set_authorization_mode(rbac::Mode::Rbac);
        let api = Arc::new(api);
        let token = credential(&api, "default")?;
        assert!(
            api.authenticate_service_account(&token, &crate::kube::sa_token::DEFAULT_AUDIENCES)
                .is_err()
        );
        assert!(
            api.authenticate_service_account(&token, &["https://metrics.k8s.io"])
                .is_ok()
        );
        let payload = token.split('.').nth(1).expect("JWT payload");
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload)?;
        let claims: Value = serde_json::from_slice(&payload)?;
        let user = rbac::UserInfo {
            username: claims["sub"].as_str().unwrap().into(),
            ..Default::default()
        };
        let policy = api.rbac.policy(&api);
        assert_eq!(claims["aud"], json!(["https://metrics.k8s.io"]));
        assert!(
            policy
                .authorize(
                    &user,
                    &rbac::Attributes::resource("list", "metrics.k8s.io", "pods", "default", "")
                )
                .allowed
        );
        assert!(
            !policy
                .authorize(
                    &user,
                    &rbac::Attributes::resource("list", "", "secrets", "default", "")
                )
                .allowed
        );
        Ok(())
    }

    #[tokio::test]
    async fn selected_extension_receives_bearer_only_over_verified_tls() -> anyhow::Result<()> {
        use http_body_util::Full;
        use hyper::body::Bytes;
        use hyper::{Response, server::conn::http1, service::service_fn};
        use hyper_util::rt::TokioIo;
        use rustls::pki_types::PrivatePkcs8KeyDer;

        let state = Arc::new(ApiState::open(None, "127.0.0.1:0".into(), false)?);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let cert = rcgen::generate_simple_self_signed(vec!["metrics.default.svc".into()])?;
        state.create_object(
            "",
            "services",
            Some("default"),
            json!({
                "metadata":{"name":"metrics"}, "spec":{"ports":[{"port":443}]},
            }),
        )?;
        state.create_object("", "endpoints", Some("default"), json!({
            "metadata":{"name":"metrics"},
            "subsets":[{"addresses":[{"ip":"127.0.0.1"}], "ports":[{"port":listener.local_addr()?.port()}]}],
        }))?;
        let mut selected = state.create_object("apiregistration.k8s.io", "apiservices", None, json!({
            "metadata":{"name":"v1beta1.metrics.k8s.io"},
            "spec":{
                "group":"metrics.k8s.io", "version":"v1beta1", "groupPriorityMinimum":100, "versionPriority":100,
                "service":{"namespace":"default", "name":"metrics"},
                "caBundle":base64::engine::general_purpose::STANDARD.encode(cert.cert.pem()),
            },
        }))?;
        let tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()).into(),
        )?;
        let token = credential(&state, "default")?;
        let expected = format!("Bearer {token}");
        let backend = tokio::spawn(async move {
            let (conn, _) = listener.accept().await?;
            let conn = tokio_rustls::TlsAcceptor::from(Arc::new(tls))
                .accept(conn)
                .await?;
            let service = service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                let expected = expected.clone();
                async move {
                    assert_eq!(
                        request.uri().path(),
                        "/apis/metrics.k8s.io/v1beta1/namespaces/default/pods"
                    );
                    assert_eq!(
                        request.headers().get("authorization").unwrap().to_str()?,
                        expected
                    );
                    let response = r#"{"kind":"PodMetricsList","items":[{
                        "metadata":{"name":"web","namespace":"default"},
                        "timestamp":"2026-01-01T01:02:03Z","window":"12.5s",
                        "containers":[{"name":"app","usage":{"cpu":0.00100000000000000001,"memory":"128Mi"}}]
                    }]}"#;
                    Ok::<_, anyhow::Error>(Response::new(Full::new(Bytes::from(response))))
                }
            });
            http1::Builder::new()
                .serve_connection(TokioIo::new(conn), service)
                .await?;
            anyhow::Ok(())
        });
        let samples = aggregate(
            state.clone(),
            selected.clone(),
            "default".into(),
            token.clone(),
        )
        .await?;
        assert_eq!(samples["web"]["app"].cpu, Some(2.0));
        assert_eq!(samples["web"]["app"].window, 12_500);
        backend.await??;

        selected["spec"]["insecureSkipTLSVerify"] = json!(true);
        let result = aggregate(state, selected, "default".into(), token).await;
        assert!(result.is_err_and(|error| error.to_string().contains("requires verified TLS")));
        Ok(())
    }

    #[test]
    fn aggregated_usage_uses_kubernetes_milli_value() {
        let builtin = Sample::from_builtin(
            resource_metrics::Usage {
                ts: 100_000,
                window_ms: 10_000,
                cpu_cores: 0.0011,
                memory_bytes: 128.0 * 1024.0 * 1024.0,
            },
            true,
        );
        let aggregate = Sample::from_aggregate(
            &json!({"timestamp":"1970-01-01T00:01:40Z", "window":"10s"}),
            &json!({"usage":{"cpu":"1100000n","memory":"128Mi"}}),
        )
        .unwrap();
        assert_eq!(builtin.cpu, Some(2.0));
        assert_eq!(aggregate.cpu, builtin.cpu);
        assert_eq!(aggregate.memory, builtin.memory);
        assert_eq!(
            quantity::nonnegative_milli_value(&json!("15000000n")),
            Some(15)
        );
        assert_eq!(quantity::nonnegative_milli_value(&json!(0.0011)), Some(2));
        assert_eq!(quantity::nonnegative_milli_value(&json!("1n")), Some(1));
        assert_eq!(quantity::nonnegative_milli_value(&json!("-1n")), None);
    }

    #[test]
    fn aggregated_cpu_preserves_long_decimal_quantities() {
        let pod = json!({"timestamp":"1970-01-01T00:01:40Z", "window":"10s"});
        for (cpu, milli) in [
            ("0.1000000000000000000000000000000000", 100.0),
            ("0.0009999999999999999999999999999999999", 1.0),
            ("0.0010000000000000000000000000000000001", 2.0),
            ("100.00000000000000000000000000000000001E-5", 2.0),
        ] {
            let sample = Sample::from_aggregate(&pod, &json!({"usage":{"cpu":cpu}})).unwrap();
            assert_eq!(sample.cpu, Some(milli), "{cpu}");
        }
    }

    #[test]
    fn aggregate_window_keeps_a_fractional_millisecond_before_container_start() {
        let sample = Sample::from_aggregate(
            &json!({"timestamp":"1970-01-01T00:01:40Z", "window":"4.0005s"}),
            &json!({"usage":{"cpu":"1m"}}),
        )
        .unwrap();
        assert_eq!(sample.window, 4_001);
        assert!(sample.timestamp - sample.window < 96_000);
    }
}
