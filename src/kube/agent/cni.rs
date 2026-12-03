//! CNI network-list execution for a crun sandbox. Store the applied config
//! and the attempted chain prefix before invoking each plugin so DEL can
//! recover after a partial ADD or a killed agent.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::crun::net::Subnet;
use crate::kube::ip::Cidr;
use super::runtime::{LABEL_POD_NAME, LABEL_POD_NAMESPACE, LABEL_POD_UID, SandboxSpec};

const IFNAME: &str = "eth0";
const MAX_BYTES: usize = 1024 * 1024;
const PLUGIN_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    name: String,
    cni_version: String,
    #[serde(default)]
    disable_check: bool,
    plugins: Vec<Value>,
}

#[derive(Clone)]
pub(super) struct Network {
    config: Config,
    bin_dir: PathBuf,
    subnet: Subnet,
    subnet_v6: Option<Cidr>,
    host_ip: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Attachment {
    config: Config,
    bin_dir: PathBuf,
    container_id: String,
    netns: PathBuf,
    args: String,
    port_mappings: Vec<Value>,
    attempted: usize,
    result: Option<Value>,
    pub complete: bool,
}

impl Network {
    pub async fn load(
        config: &Path,
        bin_dir: &Path,
        subnet: Subnet,
        subnet_v6: Option<Cidr>,
        host_ip: String,
    ) -> Result<Self> {
        let config = admin_path(config)?;
        ensure!(
            std::fs::metadata(&config)?.len() <= MAX_BYTES as u64,
            "CNI config exceeds the size limit"
        );
        let config: Config =
            serde_json::from_slice(&std::fs::read(config)?).context("read CNI network list")?;
        ensure!(valid_name(&config.name), "invalid CNI network name");
        ensure!(
            matches!(config.cni_version.as_str(), "0.4.0" | "1.0.0" | "1.1.0"),
            "CNI network list requires cniVersion 0.4.0, 1.0.0 or 1.1.0"
        );
        ensure!(
            (1..=8).contains(&config.plugins.len()),
            "CNI network list must contain one to eight plugins"
        );
        let bin_dir = admin_path(bin_dir)?;
        ensure!(bin_dir.is_dir(), "CNI executable path is not a directory");
        let network = Self {
            config,
            bin_dir,
            subnet,
            subnet_v6,
            host_ip,
        };
        network.health()?;
        for plugin in &network.config.plugins {
            let name = plugin_name(plugin)?;
            let result =
                execute(&network.bin_dir, name, "VERSION", "", "", "", Value::Null).await?;
            let result: Value = serde_json::from_slice(&result)
                .with_context(|| format!("CNI {name} VERSION returned invalid JSON"))?;
            ensure!(
                result["supportedVersions"]
                    .as_array()
                    .is_some_and(|versions| versions
                        .iter()
                        .any(|version| version == network.config.cni_version.as_str())),
                "CNI plugin {name} does not support {}",
                network.config.cni_version
            );
        }
        Ok(network)
    }

    pub fn health(&self) -> Result<()> {
        for plugin in &self.config.plugins {
            executable(&self.bin_dir, plugin_name(plugin)?)?;
        }
        Ok(())
    }

    pub(super) fn validate_kube_router(&self) -> Result<()> {
        let supported = matches!(self.config.plugins.as_slice(), [bridge, portmap]
            if bridge["type"] == "bridge" && bridge["bridge"] == "kube-bridge"
                && bridge["ipam"]["type"] == "host-local" && portmap["type"] == "portmap");
        ensure!(
            supported,
            "kube-router requires the kube-bridge bridge, host-local IPAM and portmap CNI chain"
        );
        Ok(())
    }

    pub fn dual_stack(&self) -> bool {
        self.subnet_v6.is_some()
    }

    pub fn host_ip(&self) -> &str {
        &self.host_ip
    }

    pub fn attachment(&self, id: &str, netns: PathBuf, spec: &SandboxSpec) -> Result<Attachment> {
        let label = |key| -> Result<&str> {
            let value = spec
                .labels
                .get(key)
                .context("CNI sandbox is missing Pod identity")?;
            ensure!(valid_name(value), "invalid CNI Pod identity");
            Ok(value)
        };
        let namespace = label(LABEL_POD_NAMESPACE)?;
        let name = label(LABEL_POD_NAME)?;
        let uid = label(LABEL_POD_UID)?;
        let args = format!(
            "IgnoreUnknown=1;K8S_POD_NAMESPACE={namespace};K8S_POD_NAME={name};K8S_POD_UID={uid};K8S_POD_INFRA_CONTAINER_ID={id}"
        );
        let port_mappings = spec.host_ports.iter().enumerate().map(|(index, (container, host, protocol))| {
            json!({"hostPort": host, "containerPort": container, "protocol": protocol.to_ascii_lowercase(), "hostIP": spec.host_port_ips.get(index).map(String::as_str).unwrap_or_default()})
        }).collect();
        Ok(Attachment {
            config: self.config.clone(),
            bin_dir: self.bin_dir.clone(),
            container_id: id.into(),
            netns,
            args,
            port_mappings,
            attempted: 0,
            result: None,
            complete: false,
        })
    }

    pub async fn add(
        &self,
        attachment: &mut Attachment,
        mut persist: impl FnMut(&Attachment) -> Result<()> + Send,
    ) -> Result<(Ipv4Addr, Option<Ipv6Addr>)> {
        let mut assigned_ports = false;
        for index in 0..attachment.config.plugins.len() {
            let plugin = &attachment.config.plugins[index];
            assigned_ports |= plugin
                .pointer("/capabilities/portMappings")
                .and_then(Value::as_bool)
                == Some(true);
            attachment.attempted = index + 1;
            persist(attachment)?;
            let result = attachment.invoke(plugin, "ADD").await?;
            let value: Value =
                serde_json::from_slice(&result).context("CNI ADD returned invalid JSON")?;
            ensure!(
                value["cniVersion"] == attachment.config.cni_version.as_str(),
                "CNI ADD returned a result for a different CNI version"
            );
            attachment.result = Some(value);
            persist(attachment)?;
        }
        ensure!(
            assigned_ports || attachment.port_mappings.is_empty(),
            "CNI configuration has no plugin with the portMappings capability"
        );
        let addresses = assigned_ips(
            attachment
                .result
                .as_ref()
                .context("CNI chain returned no result")?,
            &attachment.netns,
            self.subnet,
            self.subnet_v6,
        )?;
        attachment.complete = true;
        persist(attachment)?;
        Ok(addresses)
    }
}

impl Attachment {
    /// DEL is best-effort across every plugin, even if an earlier DEL fails;
    /// the attachment remains on disk until all of them accept teardown.
    pub async fn delete(&self) -> Result<()> {
        let mut failed = None;
        for plugin in self.config.plugins.iter().take(self.attempted).rev() {
            if let Err(error) = self.invoke(plugin, "DEL").await {
                failed = Some(error);
            }
        }
        failed.map_or(Ok(()), Err)
    }

    pub async fn check(&self) -> Result<()> {
        if self.config.disable_check || !self.complete {
            return Ok(());
        }
        for plugin in &self.config.plugins {
            self.invoke(plugin, "CHECK").await?;
        }
        Ok(())
    }

    async fn invoke(&self, plugin: &Value, action: &str) -> Result<Vec<u8>> {
        let name = plugin_name(plugin)?;
        let mut input = plugin
            .as_object()
            .context("CNI plugin config must be a JSON object")?
            .clone();
        input.insert("name".into(), json!(self.config.name));
        input.insert("cniVersion".into(), json!(self.config.cni_version));
        input.remove("prevResult");
        if let Some(result) = &self.result {
            input.insert("prevResult".into(), result.clone());
        }
        if plugin
            .pointer("/capabilities/portMappings")
            .and_then(Value::as_bool)
            == Some(true)
        {
            input.insert(
                "runtimeConfig".into(),
                json!({"portMappings": self.port_mappings}),
            );
        }
        let path = if self.netns.exists() {
            self.netns
                .to_str()
                .context("CNI namespace path is not UTF-8")?
        } else {
            ""
        };
        execute(
            &self.bin_dir,
            name,
            action,
            &self.container_id,
            path,
            &self.args,
            Value::Object(input),
        )
        .await
    }
}

fn assigned_ips(result: &Value, namespace: &Path, subnet: Subnet, subnet_v6: Option<Cidr>) -> Result<(Ipv4Addr, Option<Ipv6Addr>)> {
    let mut v4 = None;
    let mut v6 = None;
    let interfaces = result["interfaces"]
        .as_array()
        .context("CNI result has no network interfaces")?;
    for entry in result["ips"]
        .as_array()
        .context("CNI result has no pod IPs")?
    {
        let Some(interface) = entry["interface"]
            .as_u64()
            .and_then(|index| interfaces.get(index as usize))
        else {
            continue;
        };
        if interface["name"] != IFNAME
            || interface["sandbox"].as_str().map(Path::new) != Some(namespace)
        {
            continue;
        }
        let address = entry["address"]
            .as_str()
            .and_then(|text| text.split_once('/'))
            .context("invalid CNI address")?
            .0;
        match address.parse::<IpAddr>().context("invalid CNI Pod IP")? {
            IpAddr::V4(address) => {
                ensure!(subnet.contains(address), "CNI assigned Pod IP {address} outside the node Pod CIDR {}", subnet.cidr());
                ensure!(v4.replace(address).is_none(), "CNI assigned more than one IPv4 Pod IP");
            }
            IpAddr::V6(address) => {
                let subnet = subnet_v6.context("CNI returned an IPv6 address on a single-stack node")?;
                ensure!(subnet.contains(address.into()), "CNI assigned Pod IP {address} outside the node Pod CIDR {subnet}");
                ensure!(v6.replace(address).is_none(), "CNI assigned more than one IPv6 Pod IP");
            }
        }
    }
    ensure!(v6.is_some() == subnet_v6.is_some(), "CNI result lacks an IPv6 Pod IP");
    Ok((v4.context("CNI result lacks an IPv4 address for the Pod interface")?, v6))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && !matches!(name, "." | "..")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

fn plugin_name(plugin: &Value) -> Result<&str> {
    plugin["type"]
        .as_str()
        .filter(|name| valid_name(name))
        .context("invalid CNI plugin type")
}

fn admin_path(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "CNI paths must be absolute");
    let canonical = path
        .canonicalize()
        .with_context(|| format!("resolve CNI path {}", path.display()))?;
    for item in canonical.ancestors() {
        let metadata = std::fs::metadata(item)?;
        ensure!(
            metadata.uid() == 0 && metadata.permissions().mode() & 0o022 == 0,
            "CNI path {} must be root-owned and writable only by root",
            item.display()
        );
    }
    Ok(canonical)
}

fn executable(bin_dir: &Path, plugin: &str) -> Result<PathBuf> {
    ensure!(valid_name(plugin), "invalid CNI plugin name");
    let binary = admin_path(&bin_dir.join(plugin))?;
    let metadata = std::fs::metadata(&binary)?;
    ensure!(
        binary.starts_with(bin_dir)
            && metadata.is_file()
            && metadata.permissions().mode() & 0o111 != 0,
        "CNI plugin {plugin} must be executable and inside its configured directory"
    );
    Ok(binary)
}

async fn execute(
    bin_dir: &Path,
    plugin: &str,
    command: &str,
    id: &str,
    netns: &str,
    args: &str,
    input: Value,
) -> Result<Vec<u8>> {
    let binary = executable(bin_dir, plugin)?;
    let payload = if input.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&input)?
    };
    ensure!(
        payload.len() <= MAX_BYTES,
        "CNI request exceeds the size limit"
    );
    let mut child = tokio::process::Command::new(binary)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("CNI_PATH", bin_dir)
        .env("CNI_COMMAND", command)
        .env("CNI_CONTAINERID", id)
        .env("CNI_NETNS", netns)
        .env("CNI_IFNAME", IFNAME)
        .env("CNI_ARGS", args)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().context("missing CNI stdin")?;
    let mut stdout = child
        .stdout
        .take()
        .context("missing CNI stdout")?
        .take((MAX_BYTES + 1) as u64);
    let mut stderr = child
        .stderr
        .take()
        .context("missing CNI stderr")?
        .take((MAX_BYTES + 1) as u64);
    let result = tokio::time::timeout(PLUGIN_TIMEOUT, async {
        let mut output = Vec::new();
        let mut errors = Vec::new();
        let write = async {
            if let Err(error) = stdin.write_all(&payload).await
                && error.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(error);
            }
            drop(stdin);
            Ok(())
        };
        tokio::try_join!(
            write,
            stdout.read_to_end(&mut output),
            stderr.read_to_end(&mut errors)
        )?;
        ensure!(
            output.len() <= MAX_BYTES && errors.len() <= MAX_BYTES,
            "CNI plugin output exceeds the limit"
        );
        let status = child.wait().await?;
        if !status.success() {
            let message: String =
                String::from_utf8_lossy(if output.is_empty() { &errors } else { &output })
                    .chars()
                    .take(512)
                    .collect();
            bail!("CNI {command} {plugin} failed: {}", message.trim());
        }
        Ok(output)
    })
    .await;
    match result {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => {
            let _ = child.kill().await;
            Err(error)
        }
        Err(_) => {
            let _ = child.kill().await;
            bail!("CNI {command} {plugin} timed out");
        }
    }
}

#[cfg(test)]
pub(super) fn test_attachment(container_id: &str) -> Attachment {
    Attachment {
        config: Config {
            name: "test".into(),
            cni_version: "1.0.0".into(),
            disable_check: true,
            plugins: vec![json!({"type": "bridge"})],
        },
        bin_dir: PathBuf::from("/tmp/cni"),
        container_id: container_id.into(),
        netns: PathBuf::from("/tmp/netns"),
        args: String::new(),
        port_mappings: Vec::new(),
        attempted: 0,
        result: None,
        complete: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_only_a_single_ip_from_the_assigned_pod_cidr() {
        let path = Path::new("/run/netns/pod");
        let subnet = Subnet::parse("10.42.3.0/24").unwrap();
        let mut result = json!({
            "interfaces": [{"name":"cni0"},{"name":"eth0","sandbox":path}],
            "ips": [{"address":"10.42.3.1/24","interface":0},{"address":"10.42.3.4/24","interface":1}]
        });
        assert_eq!(
            assigned_ips(&result, path, subnet, None).unwrap(),
            (Ipv4Addr::new(10, 42, 3, 4), None)
        );
        result["ips"][1]["address"] = json!("10.42.4.4/24");
        assert!(assigned_ips(&result, path, subnet, None).is_err());
        assert!(assigned_ips(&result, Path::new("/run/netns/other"), subnet, None).is_err());
    }

    #[test]
    fn dual_stack_cni_checks_each_family_and_the_pod_interface() {
        let path = Path::new("/run/netns/pod");
        let v4 = Subnet::parse("10.42.3.0/24").unwrap();
        let v6 = Some("fd42:42:42:3::/64".parse().unwrap());
        let mut result = json!({
            "interfaces": [{"name":"cni0"},{"name":"eth0","sandbox":path}],
            "ips": [
                {"address":"fd42:42:42:3::1/64","interface":0},
                {"address":"fd42:42:42:3::2/64","interface":1},
                {"address":"10.42.3.2/24","interface":1}
            ]
        });
        assert_eq!(assigned_ips(&result, path, v4, v6).unwrap(), ("10.42.3.2".parse().unwrap(), Some("fd42:42:42:3::2".parse().unwrap())));
        assert!(assigned_ips(&result, path, v4, None).is_err());
        result["ips"][1]["address"] = json!("fd42:42:42:2::2/64");
        assert!(assigned_ips(&result, path, v4, v6).is_err());
        result["ips"][1]["interface"] = json!(0);
        assert!(assigned_ips(&result, path, v4, v6).is_err());
    }
}
