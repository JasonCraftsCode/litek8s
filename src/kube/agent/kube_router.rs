//! Health of the pinned host kube-router profile. The upstream health
//! endpoint covers enabled controllers, so check the enabled components
//! and their first successful reconciles using the provider's metrics.

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;

pub(super) const PROVIDER: &str = "kube-router";
pub(super) const PROFILE: &str = "cni/kube-router";
const VERSION: &str = "2.10.0";
const HEALTH_PORT: u16 = 20244;
const METRICS_PORT: u16 = 20245;
const LIMIT: usize = 256 << 10;

pub(super) async fn health(dual_stack: bool) -> Result<()> {
    let (status, metrics) =
        tokio::try_join!(get(HEALTH_PORT, "/healthz"), get(METRICS_PORT, "/metrics"))?;
    ensure!(
        status == "OK\n",
        "kube-router health endpoint reported an unexpected response"
    );
    validate_metrics(&metrics, dual_stack)
}

async fn get(port: u16, path: &str) -> Result<String> {
    let request = async {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let socket = tokio::net::TcpStream::connect(addr).await?;
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(socket)).await?;
        let receive = async {
            let request = hyper::Request::builder()
                .uri(path)
                .header("host", "127.0.0.1")
                .body(Empty::<Bytes>::new())?;
            let response = sender.send_request(request).await?;
            ensure!(
                response.status().is_success(),
                "kube-router {path} returned {}",
                response.status()
            );
            let body = Limited::new(response.into_body(), LIMIT)
                .collect()
                .await
                .map_err(|error| anyhow::anyhow!("read kube-router {path}: {error}"))?;
            String::from_utf8(body.to_bytes().to_vec()).context("kube-router body is not UTF-8")
        };
        tokio::select! {
            biased;
            result = receive => result,
            result = connection => {
                result?;
                bail!("kube-router closed the {path} connection before delivering the response");
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(3), request)
        .await
        .with_context(|| format!("kube-router {path} timed out"))?
        .with_context(|| format!("kube-router {path} on loopback port {port}"))
}

fn validate_metrics(metrics: &str, dual_stack: bool) -> Result<()> {
    let samples = crate::obs::expo::parse(metrics).samples;
    let label = |labels: &[(String, String)], wanted: &str| {
        labels
            .iter()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.clone())
    };
    let mut version = false;
    let mut routes = false;
    let mut firewall = false;
    let mut firewall_v6 = false;
    for (labels, value) in samples {
        match label(&labels, "__name__").as_deref() {
            Some("kube_router_build_info") => {
                version = label(&labels, "version")
                    .is_some_and(|version| version.trim_start_matches('v') == VERSION);
            }
            Some("kube_router_controller_routes_sync_time_count") => {
                routes = value.is_finite() && value > 0.0
            }
            Some("kube_router_controller_iptables_v4_restore_time_count") => {
                firewall = value.is_finite() && value > 0.0
            }
            Some("kube_router_controller_iptables_v6_restore_time_count") => {
                firewall_v6 = value.is_finite() && value > 0.0
            }
            Some("kube_router_controller_ipvs_services_sync_time_count") => {
                bail!("kube-router's Service proxy must be disabled")
            }
            _ => {}
        }
    }
    ensure!(version, "kube-router v{VERSION} is required");
    ensure!(
        routes && firewall,
        "kube-router route and IPv4 firewall controllers must both complete a sync"
    );
    ensure!(
        !dual_stack || firewall_v6,
        "kube-router must complete an IPv6 firewall sync on a dual-stack node"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::agent::{NodeIntegrationOptions, PodNetworkMode, PolicyProvider};

    #[test]
    fn requires_pinned_routing_and_firewall_without_service_proxy() {
        let healthy = concat!(
            "kube_router_build_info{goversion=\"go1.26.3\",version=\"v2.10.0\"} 1\n",
            "kube_router_controller_routes_sync_time_count 2\n",
            "kube_router_controller_iptables_v4_restore_time_count 1\n",
        );
        assert!(validate_metrics(healthy, false).is_ok());
        assert!(validate_metrics(healthy, true).is_err());
        let dual_stack =
            format!("{healthy}kube_router_controller_iptables_v6_restore_time_count 1\n");
        assert!(validate_metrics(&dual_stack, true).is_ok());
        assert!(validate_metrics("OK\n", false).is_err());
        assert!(validate_metrics(&healthy.replace("v2.10.0", "v2.9.0"), false).is_err());
        assert!(validate_metrics(&healthy.replace("time_count 1", "time_count 0"), false).is_err());
        assert!(
            validate_metrics(
                &format!("{healthy}kube_router_controller_ipvs_services_sync_time_count 0\n"),
                false
            )
            .is_err()
        );
    }

    #[test]
    fn external_policy_requires_the_named_bridge_profile() {
        let mut options = NodeIntegrationOptions {
            pod_network: PodNetworkMode::Cni,
            policy_provider: PolicyProvider::External,
            ..Default::default()
        };
        assert!(options.validate_network_profile().is_err());
        options.external_policy_provider = Some(PROVIDER.into());
        assert!(options.validate_network_profile().is_ok());
        assert_eq!(options.network_profile(), PROFILE);
        options.pod_network = PodNetworkMode::Runtime;
        assert!(options.validate_network_profile().is_err());
        options.external_policy_provider = None;
        options.policy_provider = PolicyProvider::None;
        assert!(options.validate_network_profile().is_ok());
        assert_eq!(options.network_profile(), "runtime/none");
    }
}
