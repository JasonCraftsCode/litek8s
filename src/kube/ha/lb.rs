//! `litek8s lb`: one fixed address for an HA control plane.
//!
//! kubectl takes one server per cluster, so a kubeconfig cannot list all
//! three servers. This is a TCP load balancer like the one k3s runs on its
//! agents: it learns the servers from any of them
//! (`/apis/server.litek8s.dev/v1/servers`), checks each one's `/readyz`
//! every second, and passes each connection whole (plain HTTP or TLS) to a
//! ready server, preferring the one it used last so watches and long
//! requests stay put (with none ready, an election, to the last one anyway:
//! servers hold requests until there is a leader). A VIP (keepalived) or a DNS name with every server's
//! address work too; see docs/ha.md.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::Value;

use super::authority;

#[derive(Default)]
struct Pool {
    /// Server address → ready.
    servers: BTreeMap<String, bool>,
    last: Option<String>,
}

impl Pool {
    fn pick(&mut self) -> Option<String> {
        if let Some(last) = &self.last {
            if self.servers.get(last) == Some(&true) {
                return Some(last.clone());
            }
        }
        let ready: Vec<&String> = self.servers.iter().filter(|(_, r)| **r).map(|(s, _)| s).collect();
        // None ready (an election): any server still holds the request until
        // there is a leader, better than refusing the connection.
        let pick = match ready.first() {
            Some(s) => s.to_string(),
            None => return self.last.clone().or_else(|| self.servers.keys().next().cloned()),
        };
        self.last = Some(pick.clone());
        Some(pick)
    }
}

/// How the load balancer decides a server is ready.
#[derive(Clone)]
pub enum Check {
    Http,
    Https { ca: Option<String> },
    Tcp,
}

impl Check {
    pub(crate) fn endpoint(&self, authority: &str) -> Result<crate::ui::client::Endpoint> {
        use crate::ui::client::{Endpoint, Transport};
        match self {
            Self::Http => Endpoint::parse_http(&format!("http://{authority}"), None),
            Self::Https { ca } => {
                let tls = match ca {
                    Some(ca) => crate::kube::join::pinned_client_config(ca)?,
                    None => crate::ui::kube_tls_config(None, None, false)?,
                };
                let mut endpoint = Endpoint::parse_http(&format!("https://{authority}"), Some(tls))?;
                if ca.is_some() && let Transport::Tls { server_name, .. } = &mut endpoint.transport {
                    *server_name = crate::kube::join::SERVER_NAME.into();
                }
                Ok(endpoint)
            }
            Self::Tcp => anyhow::bail!("TCP health checks do not have an HTTP endpoint"),
        }
    }
}

/// Run the load balancer on `listen`, starting from the `seeds` servers.
pub async fn run(listen: SocketAddr, seeds: Vec<String>, check: Check) -> Result<()> {
    match &check {
        Check::Https { ca: Some(ca) } => { crate::kube::join::pinned_client_config(ca)?; }
        Check::Https { ca: None } => eprintln!("lb: HTTPS readiness uses system trust. Supply --ca-file for a private cluster CA."),
        Check::Http | Check::Tcp => eprintln!("lb: using only the configured servers. Membership discovery requires verified HTTPS."),
    }
    let pool = Arc::new(Mutex::new(Pool::default()));
    for s in &seeds {
        pool.lock().unwrap().servers.insert(authority(s), false);
    }
    let listener = tokio::net::TcpListener::bind(listen).await.with_context(|| format!("failed to listen on {listen}"))?;
    eprintln!("lb: listening on {listen}");
    tokio::spawn(health(pool.clone(), check));
    loop {
        let (client, peer) = listener.accept().await?;
        let _ = client.set_nodelay(true);
        let pool = pool.clone();
        tokio::spawn(async move {
            // A server that turns out unreachable is marked down; try the next.
            for _ in 0..3 {
                let Some(server) = pool.lock().unwrap().pick() else {
                    eprintln!("lb: no ready API server for {peer}");
                    return;
                };
                match tokio::time::timeout(Duration::from_secs(3), tokio::net::TcpStream::connect(&server)).await {
                    Ok(Ok(upstream)) => {
                        let _ = upstream.set_nodelay(true);
                        let (mut a, mut b) = (client, upstream);
                        let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
                        return;
                    }
                    _ => {
                        let mut p = pool.lock().unwrap();
                        p.servers.insert(server, false);
                        p.last = None;
                    }
                }
            }
        });
    }
}

/// Check every server's readiness each second; learn new servers from them.
async fn health(pool: Arc<Mutex<Pool>>, check: Check) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut round = 0u64;
    loop {
        tick.tick().await;
        let servers: Vec<String> = pool.lock().unwrap().servers.keys().cloned().collect();
        let checks = servers.iter().map(|server| {
            let check = &check;
            async move {
                let probe = async {
                    if matches!(check, Check::Tcp) {
                        return Ok(tokio::net::TcpStream::connect(server).await.is_ok());
                    }
                    let endpoint = check.endpoint(server)?;
                    let response = endpoint.send(hyper::Method::GET, "/readyz", None, Vec::new()).await?;
                    anyhow::Ok(response.status().is_success())
                };
                let ready = matches!(tokio::time::timeout(Duration::from_secs(2), probe).await, Ok(Ok(true)));
                (server.clone(), ready)
            }
        });
        let results = futures_util::future::join_all(checks).await;
        let mut learned = Vec::new();
        if round % 10 == 0 && matches!(check, Check::Https { .. }) {
            for (s, ready) in &results {
                if !*ready {
                    continue;
                }
                let Ok(endpoint) = check.endpoint(s) else { continue };
                let status = tokio::time::timeout(Duration::from_secs(2), membership(&endpoint)).await;
                if let Ok(Ok(v)) = status {
                    learned.extend(v["servers"].as_array().into_iter().flatten().filter(|m| m["voter"] == true).filter_map(|m| m["addr"].as_str().map(str::to_string)));
                    break;
                }
            }
        }
        round += 1;
        let mut p = pool.lock().unwrap();
        for (s, ready) in results {
            let was = p.servers.insert(s.clone(), ready);
            if was != Some(ready) {
                eprintln!("lb: {s} is {}", if ready { "ready" } else { "not ready" });
            }
        }
        for s in learned {
            p.servers.entry(s).or_insert(false);
        }
    }
}

async fn membership(endpoint: &crate::ui::client::Endpoint) -> Result<Value> {
    use http_body_util::BodyExt;
    let response = endpoint.send(hyper::Method::GET, "/apis/server.litek8s.dev/v1/servers", None, Vec::new()).await?;
    let status = response.status();
    anyhow::ensure!(status == hyper::StatusCode::OK, "{} answered {status}", endpoint.display);
    let body = http_body_util::Limited::new(response.into_body(), 128 * 1024).collect().await
        .map_err(|error| anyhow::anyhow!("read server list: {error}"))?;
    Ok(serde_json::from_slice(&body.to_bytes())?)
}

/// `litek8s server list`.
pub(crate) async fn list(endpoint: &crate::ui::client::Endpoint) -> Result<()> {
    let v = tokio::time::timeout(Duration::from_secs(10), membership(endpoint)).await??;
    let last = v["last_log_index"].as_u64();
    println!("{:<20} {:<24} {:<8} {:<8} {}", "NAME", "ADDRESS", "ROLE", "VOTER", "LAG");
    for s in v["servers"].as_array().into_iter().flatten() {
        let role = if s["leader"] == true { "leader" } else { "follower" };
        let lag = match (last, s["matched"].as_u64()) {
            (Some(l), Some(m)) => l.saturating_sub(m).to_string(),
            _ => "-".into(),
        };
        println!("{:<20} {:<24} {:<8} {:<8} {}", s["name"].as_str().unwrap_or_default(), s["addr"].as_str().unwrap_or_default(), role, s["voter"], lag);
    }
    println!("term {}, applied {}", v["term"], v["applied"]);
    Ok(())
}

/// `litek8s server remove NAME`.
pub async fn remove(server: &str, token: &str, name: &str) -> Result<()> {
    let addr = authority(server);
    let token = crate::kube::join::Token::parse(token)?;
    let ca = crate::kube::join::fetch_ca(&addr, &token).await?;
    let peers = super::net::Peers::new(&ca, &token.secret)?;
    let (code, body) = peers
        .call(&addr, hyper::Method::DELETE, &format!("{}/servers/{name}", super::net::PREFIX), Default::default(), Duration::from_secs(60))
        .await?;
    if !code.is_success() {
        anyhow::bail!("{addr} answered {code}: {}", String::from_utf8_lossy(&body));
    }
    println!("server {name} removed; stop it and delete its data directory before it joins again");
    Ok(())
}

pub(crate) async fn remove_authenticated(endpoint: &crate::ui::client::Endpoint, name: &str) -> Result<()> {
    use http_body_util::BodyExt;
    let path = format!("{}/servers/{}", super::net::PREFIX, crate::ui::client::enc(name));
    let response = tokio::time::timeout(Duration::from_secs(60),
        endpoint.send(hyper::Method::DELETE, &path, None, Vec::new())).await??;
    let status = response.status();
    if !status.is_success() {
        let body = http_body_util::Limited::new(response.into_body(), 128 * 1024).collect().await
            .map_err(|error| anyhow::anyhow!("read server removal response: {error}"))?;
        anyhow::bail!("{} answered {status}: {}", endpoint.display, String::from_utf8_lossy(&body.to_bytes()));
    }
    println!("server {name} removed; stop its service");
    Ok(())
}
