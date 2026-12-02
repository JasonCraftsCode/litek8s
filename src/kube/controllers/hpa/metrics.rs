use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use serde_json::{Value, json};

use crate::kube::{aggregator, cel, quantity, rbac, server::ApiState};
use crate::obs::{resource_metrics, tsdb};

use super::{adapter, api as hpa_api, util};

const ACCOUNT: &str = "horizontal-pod-autoscaler";
const ACCOUNT_NS: &str = "kube-system";
const ROLE: &str = "system:litek8s:hpa-resource-metrics";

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
        &obs.db,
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

    pub(super) async fn collect(&self, api: Arc<ApiState>, namespace: String) -> Samples {
        let user = self
            .adapter
            .iter()
            .any(|(_, query)| query.is_ok())
            .then(|| adapter_user(&api));
        let resource_token = self.resource.as_ref().map(|_| credential(&api, &namespace));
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
        let adapter = async {
            let mut values = HashMap::new();
            for (index, query) in &self.adapter {
                let result = match (query, &user) {
                    (Ok(query), Some(Ok(user))) if Instant::now() < deadline => {
                        query.fetch(&api, user, deadline).await
                    }
                    (Err(error), _) => Err(anyhow::anyhow!("{error}")),
                    (_, Some(Err(error))) => Err(anyhow::anyhow!("{error:#}")),
                    _ => Err(anyhow::anyhow!("the metric adapter request budget expired")),
                };
                values.insert(*index, result);
            }
            values
        };
        let ((resource, resource_max_age), adapter) = tokio::join!(resource, adapter);
        Samples {
            resource,
            adapter,
            resource_max_age,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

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
            rustls::crypto::ring::default_provider(),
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
                    let response = json!({"kind":"PodMetricsList","items":[{
                        "metadata":{"name":"web","namespace":"default"},
                        "timestamp":"2026-01-01T01:02:03Z","window":"12.5s",
                        "containers":[{"name":"app","usage":{"cpu":"125m","memory":"128Mi"}}],
                    }]});
                    Ok::<_, anyhow::Error>(Response::new(Full::new(Bytes::from(
                        response.to_string(),
                    ))))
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
        assert_eq!(samples["web"]["app"].cpu, Some(125.0));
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
