//! `litek8s ui`: a terminal UI for the local dev environment, what
//! OrbStack's and Docker Desktop's windows give their users: the dev
//! cluster's state and resources, Docker containers (grouped by compose
//! project) with logs, shells and actions, images and volumes, a free-space
//! view, settings, and a light Kubernetes view. It works over SSH and talks
//! only to litek8s's public APIs (the Docker socket, the Kubernetes API,
//! the dev supervisor's state and CLI), so it shows a remote litek8s the
//! same way. See docs/ui.md.

#[cfg(feature = "ui-client")]
pub mod app;
#[cfg(feature = "ui-client")]
mod argo;
pub(crate) mod client;
#[cfg(feature = "ui-client")]
mod clusters;
#[cfg(feature = "ui-client")]
mod ctx;
#[cfg(feature = "ui-client")]
pub(crate) mod docker;
#[cfg(feature = "ui-client")]
mod exec;
#[cfg(feature = "ui-client")]
mod generic;
#[cfg(feature = "ui-client")]
mod home;
mod kube;
pub(crate) use kube::exec as exec_ws;
#[cfg(feature = "ui-client")]
mod obs;

/// The API server a kubeconfig context (or the local dev cluster) names,
/// for the CLI (`litek8s logs`, `alerts`, `query`).
pub(crate) use kube::resolve as resolve_kube;
pub(crate) use kube::resolve_verified as resolve_verified_kube;
pub(crate) use kube::{endpoint_for as kube_endpoint_for, tls_config as kube_tls_config};
// What `litek8s mcp` reuses of the Kubernetes view.
#[cfg(feature = "mcp")]
pub(crate) use kube::{auth as kube_auth, gitops as kube_gitops, ops as kube_ops, resources as kube_resources, objects as kube_state, yaml as kube_yaml};
#[cfg(feature = "ui-client")]
pub mod theme;
#[cfg(any(feature = "ui-client", feature = "mcp"))]
pub mod model;
#[cfg(feature = "ui-client")]
pub mod view;

pub(crate) mod health;
#[cfg(any(feature = "ui-client", feature = "mcp"))]
pub(crate) mod log_text;

#[cfg(feature = "ui-client")]
mod terminal;
#[cfg(feature = "ui-client")]
pub use terminal::{run, run_with_cli};

#[cfg(any(feature = "ui-launcher", feature = "ui-client"))]
#[derive(Debug, clap::Args)]
pub struct UiArgs {
    /// Docker API to show (default: the local cluster's socket, ~/.litek8s/docker.sock for `dev`)
    #[arg(long, value_name = "URL")]
    pub docker_host: Option<String>,
    /// kubeconfig context to show (default: the local dev cluster)
    #[arg(long)]
    pub context: Option<String>,
    /// The local cluster to show (default: the one shown last, else `dev`)
    #[arg(long)]
    pub cluster: Option<String>,
    /// Start in this namespace of the Kubernetes view
    #[arg(long, short)]
    pub namespace: Option<String>,
    /// Use the mouse (clicks and wheel; takes over terminal text selection)
    #[arg(long)]
    pub mouse: bool,
}

#[cfg(all(test, feature = "ui-client"))]
mod tests;
