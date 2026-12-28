//! Pass a protected worker's TLS stream to one operator-selected Service.
//! Neither the request nor the Pod supplies a destination. Resolve the live
//! Pod rather than trusting DNS, forwarding headers or endpoint IPs alone.
use std::net::{IpAddr, SocketAddrV4};
use std::time::Duration;

use anyhow::{Result, ensure};
use serde::Deserialize;
use tokio::net::{TcpSocket, TcpStream};

use super::Gateway;
use crate::kube::{
    cel::lib::{is_dns1035_label, is_dns1123_label},
    controllers::util::{self, s},
    ip::Cidr,
    join::SERVICE_CIDR,
    server::ApiState,
    service,
};

#[derive(Deserialize, PartialEq)]
#[serde(try_from = "String")]
pub(super) struct Service {
    name: String,
    namespace: String,
    port: u16,
}

impl TryFrom<String> for Service {
    type Error = anyhow::Error;

    fn try_from(raw: String) -> Result<Self> {
        let Some((host, port)) = raw.split_once(".svc:") else {
            anyhow::bail!("expected name.namespace.svc:port")
        };
        let Some((name, namespace)) = host.split_once('.') else {
            anyhow::bail!("missing service namespace")
        };
        let number: u16 = port.parse()?;
        ensure!(
            is_dns1035_label(name).is_empty() && is_dns1123_label(namespace).is_empty() && number != 0 && number.to_string() == port,
            "invalid gateway service"
        );
        Ok(Self {
            name: name.into(),
            namespace: namespace.into(),
            port: number,
        })
    }
}

impl Service {
    fn backend(&self, api: &ApiState, gateway: &Gateway, peer: IpAddr) -> Option<(SocketAddrV4, String)> {
        let node = api.get_object("", "nodes", "", &gateway.node)?;
        let subnet: Cidr = s(&node, "/spec/podCIDR").parse().ok()?;
        let bridge = IpAddr::V4(*gateway.listen.ip());
        // Only local Pod traffic and the host's bridge probe reach the relay.
        if util::is_deleting(&node) || !(8..=30).contains(&subnet.prefix) || subnet.at(1)? != bridge || !subnet.contains(peer) {
            return None;
        }
        let ns = &self.namespace;
        let svc = api.get_object("", "services", ns, &self.name)?;
        let spec = &svc["spec"];
        let selector = spec["selector"].as_object()?;
        let services: Cidr = SERVICE_CIDR.parse().ok()?;
        if util::is_deleting(&svc)
            || spec["type"] != "ClusterIP"
            || service::externally_accessible(&svc)
            || selector.is_empty()
            || !services.contains(spec["clusterIP"].as_str()?.parse().ok()?)
        {
            return None;
        }
        let port = spec["ports"]
            .as_array()?
            .iter()
            .find(|p| service::port_protocol(p) == "TCP" && service::port_number(p, "/port") == Some(self.port))?;
        let target = if port["targetPort"].is_null() {
            self.port
        } else {
            service::port_number(port, "/targetPort")?
        };
        service::ready_backend(api, ns, &self.name, port, |endpoint, ip, number| {
            let IpAddr::V4(addr) = ip else { return None };
            if ip == bridge || addr.is_loopback() || !subnet.contains(ip) || number != target || s(endpoint, "/targetRef/uid").is_empty() {
                return None;
            }
            let pod = service::endpoint_pod(api, ns, endpoint, ip)?;
            if !util::is_ready(&pod)
                || pod["status"]["phase"] != "Running"
                || pod["spec"]["nodeName"] != gateway.node
                || pod["spec"]["hostNetwork"] == true
                || !selector
                    .iter()
                    .all(|(key, value)| value.is_string() && pod["metadata"]["labels"][key] == *value)
            {
                return None;
            }
            Some((SocketAddrV4::new(addr, target), util::uid(&pod)))
        })
        .ok()
    }

    pub(super) async fn relay(&self, api: &ApiState, gateway: &Gateway, mut worker: TcpStream, peer: IpAddr) -> Result<()> {
        let Some(target) = self.backend(api, gateway, peer) else {
            return Ok(());
        };
        let mut upstream = connect(gateway.listen, target.0).await?;
        // No bytes to a replaced Pod if an endpoint rolled during connect.
        if self.backend(api, gateway, peer) == Some(target) {
            tokio::io::copy_bidirectional(&mut worker, &mut upstream).await?;
        }
        Ok(())
    }
}

// Pin the source for gateway Pod ingress policies, even on multi-homed hosts.
async fn connect(bridge: SocketAddrV4, target: SocketAddrV4) -> Result<TcpStream> {
    let socket = TcpSocket::new_v4()?;
    socket.bind(SocketAddrV4::new(*bridge.ip(), 0).into())?;
    Ok(tokio::time::timeout(Duration::from_secs(3), socket.connect(target.into())).await??)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kube::store::ObjectKey;
    use serde_json::{Value, json};
    use std::net::SocketAddr;
    use tokio::net::TcpListener;

    fn policy() -> Value {
        json!({
            "listen":"10.42.0.1:9443", "agentGatewayRoute":"tools",
            "agentGatewayService":"agentgateway.actors-system.svc:9443", "routes":{}
        })
    }

    #[test]
    fn relay_requires_a_shared_route_and_single_service_name() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        let load = |policy: Value| {
            std::fs::write(file.path(), policy.to_string()).unwrap();
            Gateway::load(file.path().into(), "worker".into())
        };
        assert!(load(policy())?.agent_gateway_service.is_some());
        let mut invalid = policy();
        invalid.as_object_mut().unwrap().remove("agentGatewayRoute");
        assert!(load(invalid).is_err());
        for bad in [
            "",
            "10.42.0.1:9443",
            "evil.svc:9443",
            "x.y.z.svc:1234",
            "a.b.svc:0",
            "a.b.svc:65536",
            "a.b.svc:9443/url",
            "a.b.svc:9443?other",
            "a.b.svc:9443.svc:9443",
            "a.b.svc:9443@x",
            "https://a.b.svc:9443",
            "gateway.root..svc:9443",
        ] {
            let mut invalid = policy();
            invalid["agentGatewayService"] = json!(bad);
            assert!(load(invalid).is_err(), "accepted {bad}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn relay_only_selects_a_live_local_gateway_pod() -> Result<()> {
        let api = ApiState::open(None, "127.0.0.1:0".into(), false)?;
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(file.path(), policy().to_string())?;
        let gateway = Gateway::load(file.path().into(), "worker".into())?;
        let relay = gateway.agent_gateway_service.as_ref().unwrap();
        let backend = || relay.backend(&api, &gateway, "10.42.0.7".parse().unwrap());
        assert!(backend().is_none());
        let ns = "actors-system";
        let service = ObjectKey::new("", "services", ns, "agentgateway");
        let pod = ObjectKey::new("", "pods", ns, "gateway-1");
        let ep = ObjectKey::new("", "endpoints", ns, "agentgateway");
        api.store()
            .create(
                ObjectKey::new("", "nodes", "", "worker"),
                json!({"metadata":{"name":"worker"},"spec":{"podCIDR":"10.42.0.0/24"}}),
            )
            .unwrap();
        let svc = api
            .store()
            .create(
                service.clone(),
                json!({
                    "metadata":{"name":"agentgateway","namespace":ns},
                    "spec":{"type":"ClusterIP","clusterIP":"10.43.0.7","selector":{"role":"gateway"},
                        "ports":[{"port":9443,"targetPort":8443,"protocol":"TCP"}]}
                }),
            )
            .unwrap();
        let gw = api
            .store()
            .create(
                pod.clone(),
                json!({
                    "metadata":{"name":"gateway-1","namespace":ns,"labels":{"role":"gateway"},"uid":"p1"},
                    "spec":{"nodeName":"worker"},"status":{"phase":"Running","podIP":"10.42.0.8",
                        "conditions":[{"type":"Ready","status":"True"}]}
                }),
            )
            .unwrap();
        assert!(backend().is_none());
        let endpoints = api
            .store()
            .create(
                ep.clone(),
                json!({
                    "metadata":{"name":"agentgateway","namespace":ns},
                    "subsets":[{"addresses":[{"ip":"10.42.0.8","targetRef":{"kind":"Pod","namespace":ns,
                            "name":"gateway-1","uid":"p1"}}],"ports":[{"port":8443}]}]
                }),
            )
            .unwrap();
        let expected = Some(("10.42.0.8:8443".parse()?, "p1".to_string()));
        assert_eq!(backend(), expected);
        assert_eq!(relay.backend(&api, &gateway, "10.42.0.1".parse()?), expected);
        assert!(relay.backend(&api, &gateway, "192.0.2.1".parse()?).is_none());
        for (key, original, path, replacement) in [
            (&service, &svc, "/spec/type", json!("ExternalName")),
            (&service, &svc, "/spec/type", json!("NodePort")),
            (&service, &svc, "/spec/clusterIP", json!("None")),
            (&service, &svc, "/spec/selector", json!({})),
            (&service, &svc, "/spec/ports/0/protocol", json!("UDP")),
            (&pod, &gw, "/status/conditions/0/status", json!("False")),
            (&pod, &gw, "/spec/nodeName", json!("remote")),
            (&pod, &gw, "/spec", json!({"nodeName":"worker","hostNetwork":true})),
            (&pod, &gw, "/metadata/labels/role", json!("unrelated")),
            (&ep, &endpoints, "/subsets/0/ports/0/port", json!(6443)),
            (&ep, &endpoints, "/subsets/0/addresses/0/targetRef/uid", json!("other-pod")),
            (&ep, &endpoints, "/subsets/0/addresses/0/ip", json!("10.42.0.1")),
            (&ep, &endpoints, "/subsets/0/addresses/0/ip", json!("192.0.2.1")),
        ] {
            let mut changed = original.clone();
            *changed.pointer_mut(path).unwrap() = replacement;
            api.store().update(key.clone(), changed, None).unwrap();
            assert!(backend().is_none(), "allowed {path}");
            api.store().update(key.clone(), original.clone(), None).unwrap();
            assert_eq!(backend(), expected);
        }
        Ok(())
    }

    #[tokio::test]
    async fn relay_binds_the_ingress_policy_source() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let SocketAddr::V4(target) = listener.local_addr()? else {
            unreachable!()
        };
        let bridge = "127.0.0.1:9443".parse()?;
        let stream = connect(bridge, target).await?;
        let (_, peer) = listener.accept().await?;
        assert_eq!(peer.ip(), *bridge.ip());
        assert_eq!(peer, stream.local_addr()?);
        Ok(())
    }
}
