//! Control-plane integrations shared by the CLI and cluster launchers.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum StorageBackend {
    #[default]
    Wal,
    Etcd,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum LocalProvisioner {
    #[default]
    Enabled,
    Disabled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum HpaController {
    Disabled,
    #[default]
    Builtin,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Scheduler {
    #[default]
    Builtin,
    External,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum LoadBalancerOwner {
    #[default]
    Bundled,
    External,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum CloudProvider {
    #[default]
    None,
    External,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum PodRoutesOwner {
    #[default]
    Bundled,
    External,
}

impl PodRoutesOwner {
    pub(crate) fn is_bundled(&self) -> bool {
        *self == Self::Bundled
    }
}

#[derive(Args, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerIntegrations {
    /// Object persistence (embedded Raft is selected separately).
    #[arg(long, value_enum, default_value = "wal")]
    pub storage_backend: StorageBackend,
    /// External etcd v3 client endpoints.
    #[arg(long, value_delimiter = ',')]
    pub etcd_endpoints: Vec<String>,
    /// Dedicated path for this cluster's etcd data and writer lock.
    #[arg(long)]
    pub etcd_prefix: Option<String>,
    /// CA used to verify etcd endpoints.
    #[arg(long, value_name = "FILE")]
    pub etcd_ca_file: Option<PathBuf>,
    /// Etcd client certificate for the cluster's scoped identity.
    #[arg(long, value_name = "FILE")]
    pub etcd_cert_file: Option<PathBuf>,
    /// Protected PEM key for the etcd client certificate.
    #[arg(long, value_name = "FILE")]
    pub etcd_key_file: Option<PathBuf>,
    /// Stable API load balancer address for multi-server external etcd.
    /// Setting this enables frontends with a shared identity and elected writer.
    #[arg(long, value_name = "IP:PORT")]
    pub etcd_api_endpoint: Option<SocketAddr>,
    /// Whether to provision new built-in node-local volumes.
    #[arg(long, value_enum, default_value = "enabled")]
    pub local_provisioner: LocalProvisioner,
    /// Horizontal Pod Autoscaler reconciliation.
    #[arg(long, value_enum, default_value = "builtin")]
    pub hpa_controller: HpaController,
    /// An omitted CLI flag lets an existing multi-frontend etcd cluster keep its stored mode.
    #[arg(skip)]
    #[serde(skip)]
    pub inherit_hpa_controller: bool,
    /// Owner of the default-scheduler profile.
    #[arg(long, value_enum, default_value = "builtin")]
    pub scheduler: Scheduler,
    /// Controller for LoadBalancer Services without a loadBalancerClass.
    #[arg(long, value_enum, default_value = "bundled")]
    pub loadbalancer_owner: LoadBalancerOwner,
    /// Node initialization and metadata from an external cloud controller manager.
    #[arg(long, value_enum, default_value = "none")]
    pub cloud_provider: CloudProvider,
    /// Owner of cross-node Pod routes. External disables the WireGuard overlay.
    #[arg(long, value_enum, default_value = "bundled")]
    pub pod_routes_owner: PodRoutesOwner,
    /// Allow Deployments to opt into rollout policies.
    #[arg(long)]
    pub enable_rollout_policy: bool,
    /// Restrict SELinux context mounts to ReadWriteOncePod (pre-1.37 default).
    /// Other CSI filesystems use recursive labeling and report conflicts as warnings.
    #[arg(long)]
    pub selinux_mount_rwop_only: bool,
    /// CSI is also a node flag on servers with a local agent.
    #[arg(skip)]
    #[serde(skip)]
    pub enable_csi: bool,
    /// DRA is also a node flag on servers with a local agent.
    #[arg(skip)]
    #[serde(skip)]
    pub enable_dra: bool,
}

impl ServerIntegrations {
    pub(crate) fn validate(&self, data_dir: Option<&Path>, ha: bool) -> Result<()> {
        if self.storage_backend == StorageBackend::Etcd {
            ensure!(!ha, "external etcd cannot be combined with embedded Raft");
            ensure!(
                data_dir.is_some(),
                "external etcd requires --data-dir for cluster identity"
            );
            ensure!(
                !self.etcd_endpoints.is_empty(),
                "external etcd requires --etcd-endpoints"
            );
            ensure!(
                self.etcd_endpoints
                    .iter()
                    .all(|e| e.starts_with("https://")),
                "external etcd endpoints must use https"
            );
            ensure!(
                self.etcd_prefix
                    .as_deref()
                    .is_some_and(|p| p.starts_with('/')
                        && p.len() > 1
                        && !p.ends_with('/')
                        && !p.contains("//")
                        && !p.chars().any(char::is_control)),
                "external etcd requires a dedicated absolute --etcd-prefix without a trailing slash"
            );
            ensure!(
                self.etcd_ca_file.is_some()
                    && self.etcd_cert_file.is_some()
                    && self.etcd_key_file.is_some(),
                "external etcd requires --etcd-ca-file, --etcd-cert-file and --etcd-key-file"
            );
            if let Some(endpoint) = self.etcd_api_endpoint {
                ensure!(
                    endpoint.is_ipv4() && !endpoint.ip().is_unspecified() && endpoint.port() != 0,
                    "--etcd-api-endpoint needs a reachable IPv4 address and a nonzero port"
                );
            }
        } else {
            ensure!(
                self.etcd_endpoints.is_empty()
                    && self.etcd_prefix.is_none()
                    && self.etcd_ca_file.is_none()
                    && self.etcd_cert_file.is_none()
                    && self.etcd_key_file.is_none()
                    && self.etcd_api_endpoint.is_none(),
                "etcd connection settings require --storage-backend=etcd"
            );
        }
        Ok(())
    }
}

/// Controller settings that can run inside an existing local dev cell.
#[derive(Args, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct DevIntegrations {
    #[arg(long)]
    pub disable_csi: bool,
    #[arg(long)]
    pub disable_dra: bool,
    #[arg(long)]
    pub disable_device_plugins: bool,
    #[arg(long, value_enum, default_value = "enabled")]
    pub local_provisioner: LocalProvisioner,
    #[arg(long, value_enum, default_value = "builtin")]
    pub hpa_controller: HpaController,
    #[arg(long, value_enum, default_value = "builtin")]
    pub scheduler: Scheduler,
    #[arg(long, value_enum, default_value = "bundled")]
    #[serde(alias = "loadBalancerOwner")]
    pub loadbalancer_owner: LoadBalancerOwner,
    #[arg(long)]
    pub enable_rollout_policy: bool,
}

impl DevIntegrations {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn plugin_args(self) -> Vec<String> {
        let mut args=Vec::new();
        if self.disable_csi { args.push("--disable-csi".into()); }
        if self.disable_dra { args.push("--disable-dra".into()); }
        if self.disable_device_plugins { args.push("--disable-device-plugins".into()); }
        args
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn args(self) -> Vec<String> {
        let mut args = self.plugin_args();
        if self.local_provisioner == LocalProvisioner::Disabled {
            args.push("--local-provisioner=disabled".into());
        }
        if self.hpa_controller == HpaController::Disabled {
            args.push("--hpa-controller=disabled".into());
        }
        if self.scheduler == Scheduler::External {
            args.push("--scheduler=external".into());
        }
        if self.loadbalancer_owner == LoadBalancerOwner::External {
            args.push("--loadbalancer-owner=external".into());
        }
        if self.enable_rollout_policy {
            args.push("--enable-rollout-policy".into());
        }
        args
    }
}

impl From<DevIntegrations> for ServerIntegrations {
    fn from(settings: DevIntegrations) -> Self {
        Self {
            local_provisioner: settings.local_provisioner,
            hpa_controller: settings.hpa_controller,
            scheduler: settings.scheduler,
            loadbalancer_owner: settings.loadbalancer_owner,
            enable_rollout_policy: settings.enable_rollout_policy,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_etcd_is_explicit_and_excludes_raft() {
        let dir = Path::new("/srv/litek8s");
        let options = ServerIntegrations {
            storage_backend: StorageBackend::Etcd,
            etcd_endpoints: vec!["https://etcd.example:2379".into()],
            etcd_prefix: Some("/testing".into()),
            etcd_ca_file: Some(dir.join("ca.pem")),
            etcd_cert_file: Some(dir.join("client.pem")),
            etcd_key_file: Some(dir.join("client.key")),
            ..Default::default()
        };
        assert!(options.validate(Some(dir), false).is_ok());
        assert!(options.validate(Some(dir), true).is_err());
        assert!(options.validate(None, false).is_err());
        assert!(
            ServerIntegrations {
                storage_backend: StorageBackend::Wal,
                ..options
            }
            .validate(Some(dir), false)
            .is_err()
        );
        assert!(ServerIntegrations::default().validate(None, false).is_ok());
    }
}
