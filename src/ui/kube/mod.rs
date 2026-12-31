//! The Kubernetes side: which API server (a running local dev cluster, or a
//! kubeconfig context), the pods Home counts, and the Kubernetes view: a
//! cluster UI for any cluster (see `state` for keys, `rt` for what it does).

pub mod auth;
#[cfg(feature = "ui-client")]
pub mod command;
#[cfg(any(feature = "ui-client", feature = "mcp"))]
pub mod describe;
#[cfg(feature = "ui-client")]
pub mod draw;
pub mod exec;
#[cfg(feature = "ui-client")]
pub mod filter;
#[cfg(feature = "ui-client")]
pub mod forward;
#[cfg(any(feature = "ui-client", feature = "mcp"))]
pub mod gitops;
#[cfg(feature = "ui-client")]
pub mod informer;
#[cfg(feature = "ui-client")]
mod node;
#[cfg(any(feature = "ui-client", feature = "mcp"))]
pub mod objects;
#[cfg(any(feature = "ui-client", feature = "mcp"))]
pub mod ops;
#[cfg(any(feature = "ui-client", feature = "mcp"))]
pub mod resources;
#[cfg(feature = "ui-client")]
pub mod rt;
#[cfg(feature = "ui-client")]
pub mod state;
#[cfg(any(feature = "ui-client", feature = "mcp"))]
pub mod table;
#[cfg(feature = "ui-client")]
pub mod treeview;
#[cfg(feature = "ui-client")]
pub mod uiconfig;
#[cfg(any(feature = "ui-client", feature = "mcp"))]
pub mod yaml;

#[cfg(feature = "ui-client")]
pub use state::{KEffect, KMsg, KubeUi};

/// An Apps view sample of these apps, run by litecd (tests).
#[cfg(test)]
#[cfg(feature = "ui-client")]
pub fn argo_sample(apps: Vec<serde_json::Value>, appsets: Option<Vec<serde_json::Value>>, at: i64) -> crate::ui::argo::ArgoSample {
    crate::ui::argo::ArgoSample { apps, appsets, controller: Some(crate::ui::argo::Controller { name: "litecd".into(), version: "latest".into(), namespace: "argocd".into() }), error: None, at }
}

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use base64::Engine;

use super::client::Endpoint;

/// The API server to use: `context` from the kubeconfig if given; else the
/// local dev cluster if it runs; else the kubeconfig's `litek8s-dev`
/// context (`lkdev-dev` with `$LITEK8S_HOME`), else its current one.
pub fn resolve(context: Option<&str>) -> Result<(Endpoint, String)> {
    let default = crate::dev::kubeconfig::default_context();
    if context.is_none()
        && let Some(state) = crate::dev::running_state()
    {
        let ep = crate::dev::endpoint(&state)?;
        return Ok((ep, default));
    }
    let cfg = auth::load()?;
    let name = match context {
        Some(c) => c.to_string(),
        None if cfg.named("contexts", &default).is_some() => default,
        None => cfg.current().unwrap_or_default(),
    };
    Ok((endpoint_for(&cfg.doc, &name, Path::new("."))?, name))
}

fn named<'a>(cfg: &'a serde_yaml::Value, list: &str, name: &str) -> Option<&'a serde_yaml::Value> {
    cfg[list].as_sequence()?.iter().find(|e| e["name"].as_str() == Some(name))
}

/// Inline `<key>-data` (base64) or the file `<key>` (relative to the
/// kubeconfig's directory).
fn data_or_file(entry: &serde_yaml::Value, key: &str, dir: &Path) -> Result<Option<Vec<u8>>> {
    let dir = &entry["x-litek8s-dir"].as_str().map(std::path::PathBuf::from).unwrap_or_else(|| dir.to_path_buf());
    if let Some(d) = entry[format!("{key}-data").as_str()].as_str() {
        return Ok(Some(base64::engine::general_purpose::STANDARD.decode(d.trim()).with_context(|| format!("{key}-data is not base64"))?));
    }
    if let Some(f) = entry[key].as_str() {
        let p = dir.join(f);
        return Ok(Some(std::fs::read(&p).with_context(|| format!("cannot read {}", p.display()))?));
    }
    Ok(None)
}

pub fn endpoint_for(cfg: &serde_yaml::Value, context: &str, dir: &Path) -> Result<Endpoint> {
    endpoint_with_tls_policy(cfg, context, dir, false)
}

pub(crate) fn resolve_verified(context: Option<&str>) -> Result<Endpoint> {
    let cfg = auth::load()?;
    let name = context.map(str::to_owned).or_else(|| cfg.current()).context("kubeconfig has no current context")?;
    endpoint_with_tls_policy(&cfg.doc, &name, Path::new("."), true)
}

fn endpoint_with_tls_policy(cfg: &serde_yaml::Value, context: &str, dir: &Path, verified: bool) -> Result<Endpoint> {
    let ctx = named(cfg, "contexts", context).with_context(|| format!("no context {context:?} in the kubeconfig"))?;
    let cluster_name = ctx["context"]["cluster"].as_str().unwrap_or_default();
    let user_name = ctx["context"]["user"].as_str().unwrap_or_default();
    let cluster_entry = named(cfg, "clusters", cluster_name).with_context(|| format!("no cluster {cluster_name:?} in the kubeconfig"))?;
    let null = serde_yaml::Value::Null;
    let user_entry = named(cfg, "users", user_name).unwrap_or(&null);
    // Files named in an entry are relative to the kubeconfig that has it.
    let mut cluster = cluster_entry["cluster"].clone();
    let mut user = user_entry["user"].clone();
    for (e, from) in [(&mut cluster, cluster_entry), (&mut user, user_entry)] {
        if let (serde_yaml::Value::Mapping(m), Some(d)) = (e, from["x-litek8s-dir"].as_str()) {
            m.insert("x-litek8s-dir".into(), d.into());
        }
    }
    let (cluster, user) = (&cluster, &user);
    let server = cluster["server"].as_str().context("the cluster has no server")?;
    let insecure = cluster["insecure-skip-tls-verify"].as_bool().unwrap_or(false);
    anyhow::ensure!(!verified || server.starts_with("https://") && !insecure, "the kubeconfig context must use verified HTTPS");
    let creds = auth::dynamic(user_entry, dir).with_context(|| format!("context {context}"))?;
    let tls = if server.starts_with("https://") {
        let ca = data_or_file(cluster, "certificate-authority", dir)?;
        let cert = data_or_file(user, "client-certificate", dir)?;
        let key = data_or_file(user, "client-key", dir)?;
        if insecure && cert.is_none() { None } else { Some(tls_config(ca, cert.zip(key), insecure)?) }
    } else {
        None
    };
    let mut ep = Endpoint::parse_http(server, tls)?;
    if let (Some(name), super::client::Transport::Tls { server_name, .. }) = (cluster["tls-server-name"].as_str(), &mut ep.transport) {
        *server_name = name.to_string();
    }
    ep.creds = creds;
    let user_dir = user["x-litek8s-dir"].as_str().map(std::path::PathBuf::from).unwrap_or_else(|| dir.to_path_buf());
    let token = match (user["token"].as_str(), user["tokenFile"].as_str()) {
        (Some(t), _) => Some(t.to_string()),
        (None, Some(f)) => Some(std::fs::read_to_string(user_dir.join(f))?.trim().to_string()),
        _ => None,
    };
    if let Some(t) = token {
        ep.headers.push(("Authorization".into(), format!("Bearer {t}")));
    } else if let (Some(u), Some(p)) = (user["username"].as_str(), user["password"].as_str()) {
        ep.headers.push(("Authorization".into(), format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}")))));
    }
    Ok(ep)
}

pub(crate) fn tls_config(ca: Option<Vec<u8>>, client: Option<(Vec<u8>, Vec<u8>)>, insecure: bool) -> Result<Arc<rustls::ClientConfig>> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions()?;
    let builder = if insecure {
        builder.dangerous().with_custom_certificate_verifier(Arc::new(crate::registries::NoVerify(provider)))
    } else {
        let mut roots = rustls::RootCertStore::empty();
        match ca {
            Some(pem) => {
                for cert in CertificateDer::pem_slice_iter(&pem) {
                    roots.add(cert?)?;
                }
            }
            None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
        }
        builder.with_root_certificates(roots)
    };
    let mut config = match client {
        Some((cert, key)) => {
            let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&cert).collect::<Result<_, _>>()?;
            builder.with_client_auth_cert(certs, PrivateKeyDer::from_pem_slice(&key)?)?
        }
        None => builder.with_no_client_auth(),
    };
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}


#[cfg(feature = "ui-client")]
mod watches;
#[cfg(feature = "ui-client")]
pub use watches::spawn_watches;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_from_a_kubeconfig() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("token"), "s3cret\n").unwrap();
        let cfg: serde_yaml::Value = serde_yaml::from_str(
            "clusters:\n- name: dev\n  cluster: {server: 'http://127.0.0.1:6443'}\n- name: far\n  cluster: {server: 'https://far.example:6443', insecure-skip-tls-verify: true}\n\
             contexts:\n- name: litek8s-dev\n  context: {cluster: dev, user: dev}\n- name: far\n  context: {cluster: far, user: far}\n- name: gke\n  context: {cluster: far, user: gke}\n\
             users:\n- name: dev\n  user: {}\n- name: far\n  user: {tokenFile: token}\n- name: gke\n  user: {exec: {command: gke-gcloud-auth-plugin}}\n",
        )
        .unwrap();
        let ep = endpoint_for(&cfg, "litek8s-dev", dir.path()).unwrap();
        assert_eq!(ep.display, "http://127.0.0.1:6443");
        assert!(ep.headers.is_empty());
        let ep = endpoint_for(&cfg, "far", dir.path()).unwrap();
        assert_eq!(ep.headers, [("Authorization".to_string(), "Bearer s3cret".to_string())]);
        assert!(matches!(ep.transport, super::super::client::Transport::Tls { config: None, .. }));
        // Exec plugins give tokens per request.
        let ep = endpoint_for(&cfg, "gke", dir.path()).unwrap();
        assert!(ep.creds.is_some() && ep.headers.is_empty());
        assert!(endpoint_for(&cfg, "nope", dir.path()).is_err());
        // `tls-server-name`: the name checked, not the host connected to.
        let cfg: serde_yaml::Value = serde_yaml::from_str(
            "clusters:\n- name: home\n  cluster: {server: 'https://192.168.1.10:6443', insecure-skip-tls-verify: true, tls-server-name: kubernetes.default.svc}\n\
             contexts:\n- name: home\n  context: {cluster: home, user: home}\nusers:\n- name: home\n  user: {}\n",
        )
        .unwrap();
        let ep = endpoint_for(&cfg, "home", dir.path()).unwrap();
        assert!(matches!(&ep.transport, super::super::client::Transport::Tls { addr, server_name, .. } if addr == "192.168.1.10:6443" && server_name == "kubernetes.default.svc"));
    }
}

#[cfg(test)]
#[cfg(feature = "ui-client")]
mod view_tests;
