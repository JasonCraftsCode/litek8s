//! `litek8s volume move`: a local-path volume to another node.
//!
//! A local-path PersistentVolume is a directory on one node
//! (`<node dir>/crun/volumes/litek8s-pv-<pv>`) and its node affinity pins the
//! pods that use it there. Moving it: stop those pods (`--scale` scales their
//! StatefulSet or Deployment to 0 and back), copy the directory over SSH (the
//! `cluster.litek8s.dev/ssh` annotation `litek8s cluster apply` puts on each
//! Node), check the retained data after the old claim drains, and re-create
//! the PV and claim. Verify the replacement claim's mount before scaling up.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use http_body_util::BodyExt;
use hyper::{Method, StatusCode};
use serde_json::{Value, json};

use crate::kube::controllers::{local_volume, util};
use crate::remote::{Ssh, sh_quote};
use crate::ui::client::{Endpoint, check, enc};

#[derive(Debug, clap::Args)]
pub struct MoveArgs {
    /// The claim: `name` (in --namespace) or `namespace/name`.
    pub claim: String,
    #[arg(
        short = 'n',
        long,
        default_value = "default",
        help = "The claim's namespace"
    )]
    pub namespace: String,
    #[arg(long, value_name = "NODE", help = "The node the volume goes to")]
    pub to: String,
    #[arg(
        long,
        help = "Scale the StatefulSets/Deployments using the claim to 0 for the copy, then back"
    )]
    pub scale: bool,
    #[arg(
        long,
        help = "Remove the copy on the old node once the volume is moved"
    )]
    pub delete_source: bool,
    #[arg(long, value_name = "DIR", default_value = crate::install::NODE_DIR, help = "The node agents' directory on both nodes")]
    pub node_dir: PathBuf,
    #[arg(long, help = "kubeconfig context (default: the current one)")]
    pub context: Option<String>,
    #[arg(short = 'y', long, help = "Do not ask before stopping pods and moving")]
    pub yes: bool,
}

/// A workload scaled down for the copy, to scale back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub kind: &'static str,
    pub name: String,
    pub uid: String,
    pub replicas: i64,
}

impl Owner {
    fn path(&self, ns: &str) -> String {
        let plural = if self.kind == "StatefulSet" {
            "statefulsets"
        } else {
            "deployments"
        };
        format!(
            "/apis/apps/v1/namespaces/{}/{plural}/{}",
            enc(ns),
            enc(&self.name)
        )
    }
}

fn s<'a>(v: &'a Value, ptr: &str) -> &'a str {
    v.pointer(ptr).and_then(Value::as_str).unwrap_or_default()
}

/// `ns/name` or `name` (in `namespace`).
pub fn parse_claim<'a>(claim: &'a str, namespace: &'a str) -> Result<(&'a str, &'a str)> {
    let (ns, name) = claim.split_once('/').unwrap_or((namespace, claim));
    if ns.is_empty() || name.is_empty() || name.contains('/') {
        bail!("claim {claim:?}: want name or namespace/name");
    }
    Ok((ns, name))
}

/// The node a local volume lives on (its node affinity's single hostname).
pub fn pv_node(pv: &Value) -> Option<String> {
    local_volume::managed_node(pv).map(str::to_string)
}

/// Object metadata to create again: no server-set fields.
fn fresh_metadata(meta: &Value, drop_annotations: &[&str]) -> Value {
    let mut m = serde_json::Map::new();
    for key in ["name", "namespace", "labels"] {
        if let Some(v) = meta.get(key) {
            m.insert(key.into(), v.clone());
        }
    }
    let annotations: serde_json::Map<String, Value> = meta["annotations"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| !drop_annotations.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if !annotations.is_empty() {
        m.insert("annotations".into(), Value::Object(annotations));
    }
    Value::Object(m)
}

/// The PV again, on `node`, bound in advance to its claim.
pub fn moved_pv(pv: &Value, node: &str) -> Value {
    let mut spec = pv["spec"].clone();
    let key = pv
        .pointer("/spec/nodeAffinity/required/nodeSelectorTerms/0/matchExpressions/0/key")
        .and_then(Value::as_str)
        .unwrap_or("kubernetes.io/hostname");
    spec["nodeAffinity"] = json!({"required": {"nodeSelectorTerms": [
        {"matchExpressions": [{"key": key, "operator": "In", "values": [node]}]}
    ]}});
    spec["claimRef"] = json!({
        "apiVersion": "v1",
        "kind": "PersistentVolumeClaim",
        "namespace": s(pv, "/spec/claimRef/namespace"),
        "name": s(pv, "/spec/claimRef/name"),
    });
    json!({"apiVersion": "v1", "kind": "PersistentVolume", "metadata": fresh_metadata(&pv["metadata"], &[]), "spec": spec})
}

/// The claim again, asking for that PV by name.
pub fn moved_pvc(pvc: &Value, pv_name: &str) -> Value {
    let mut spec = pvc["spec"].clone();
    spec["volumeName"] = json!(pv_name);
    let meta = fresh_metadata(
        &pvc["metadata"],
        &[
            "pv.kubernetes.io/bind-completed",
            "pv.kubernetes.io/bound-by-controller",
            "volume.kubernetes.io/selected-node",
            local_volume::BOUND_VOLUME_UID,
        ],
    );
    json!({"apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": meta, "spec": spec})
}

/// Live consumers and scheduled terminal Pods that still hold claim protection.
pub fn pods_using<'a>(pods: &'a [Value], claim: &str) -> Vec<&'a Value> {
    pods.iter()
        .filter(|p| !util::is_terminal(p) || !s(p, "/spec/nodeName").is_empty())
        .filter(|p| {
            p.pointer("/spec/volumes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .any(|v| {
                    v.pointer("/persistentVolumeClaim/claimName")
                        .and_then(Value::as_str)
                        == Some(claim)
                })
        })
        .collect()
}

/// The shell commands on a node: where the data is, and how to read it.
pub fn volume_dir(node_dir: &std::path::Path, pv: &str) -> String {
    format!("{}/crun/volumes/litek8s-pv-{pv}", node_dir.display())
}

/// `<files> <bytes>` of a directory, as both sides print it.
pub fn measure_script(dir: &str) -> String {
    let d = sh_quote(dir);
    format!(
        "test -d {d} && test ! -L {d} || {{ echo missing; exit 0; }}; echo \"$(find {d} | wc -l) $(du -sb {d} | cut -f1)\""
    )
}

fn checksum_script(dir: &str) -> String {
    tar_script(&archive_checksum(dir))
}

fn delete_verified_source_script(dir: &str, expected: &str) -> String {
    let path = sh_quote(dir);
    let expected = sh_quote(expected);
    tar_script(&format!(
        r#"test ! -L {path}
sum=$({})
test "${{sum%% *}}" = {expected} || {{ echo 'retained source checksum mismatch' >&2; exit 1; }}
rm -rf -- {path} {path}.labels"#,
        archive_checksum(dir)
    ))
}

// GNU tar can warn about unreadable or unsupported metadata without failing.
// Keep the archive on stdout and fail on any diagnostic as well as on errors.
fn tar_script(commands: &str) -> String {
    let script = format!(
        r#"checked_tar() {{
    local diagnostics status=0
    diagnostics=$(TAR_OPTIONS= tar --warning=all "$@" 2>&1 >&3) || status=$?
    if [[ -n $diagnostics ]]; then
        printf '%s\n' "$diagnostics" >&2
        return 1
    fi
    return "$status"
}} 3>&1
{commands}"#
    );
    format!("LC_ALL=C bash -e -o pipefail -c {}", sh_quote(&script))
}

const TAR_METADATA: &str = "--numeric-owner --acls --xattrs --xattrs-include='*'";

fn archive_create(dir: &str) -> String {
    // PAX stores the ACLs, xattrs and subsecond mtimes. Omit timestamps that
    // change on reads or extraction and give extended headers stable names.
    format!(
        "checked_tar {TAR_METADATA} --sort=name --format=pax \
         --pax-option='exthdr.name=%d/PaxHeaders/%f,delete=atime,delete=ctime' -C {} -cf - .",
        sh_quote(dir)
    )
}

fn archive_checksum(dir: &str) -> String {
    format!("{} | sha256sum", archive_create(dir))
}

fn archive_extract(dir: &str) -> String {
    let path = sh_quote(dir);
    tar_script(&format!(
        "mkdir -- {path}\nchecked_tar {TAR_METADATA} --same-owner -C {path} -xpf -"
    ))
}

fn check_checksum(expected: &str, actual: &str, what: &str) -> Result<()> {
    let valid = |sum: &str| sum.len() == 64 && sum.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !valid(expected) || !valid(actual) {
        bail!("the {what} checksum command returned an invalid SHA-256 digest");
    }
    if actual != expected {
        bail!("{what} checksum mismatch (expected {expected}, got {actual})");
    }
    Ok(())
}

fn check_copy(before: &str, source: &str, target: &str) -> Result<()> {
    check_checksum(before, source, "source during copy")?;
    check_checksum(before, target, "destination copy")
}

fn node_ssh(node: &Value) -> Result<Ssh> {
    let name = s(node, "/metadata/name");
    let raw = node
        .pointer("/metadata/annotations/cluster.litek8s.dev~1ssh")
        .and_then(Value::as_str)
        .with_context(|| format!("node {name} has no {} annotation: it was not installed by `litek8s cluster apply`, so litek8s does not know how to reach it over SSH", crate::cluster::ANNOTATION_SSH))?;
    let ssh: Ssh =
        serde_json::from_str(raw).with_context(|| format!("node {name}: bad SSH annotation"))?;
    ssh.validate()?;
    Ok(ssh)
}

fn require_crun(node: &Value) -> Result<()> {
    let runtime = s(node, "/status/nodeInfo/containerRuntimeVersion");
    if !runtime
        .strip_prefix("crun://")
        .is_some_and(|version| !version.is_empty())
    {
        bail!(
            "node {} reports runtime {runtime:?}. Volume move requires crun on both nodes",
            s(node, "/metadata/name")
        );
    }
    Ok(())
}

fn require_managed_hostname(node: &Value, owner: &str) -> Result<()> {
    let name = s(node, "/metadata/name");
    let hostname = s(node, "/metadata/labels/kubernetes.io~1hostname");
    // Match the managed-volume affinity enforced by the scheduler and agent.
    if name != owner || hostname != owner {
        bail!(
            "node {name} has kubernetes.io/hostname {hostname:?}; the bundled volume requires node name and hostname {owner:?}"
        );
    }
    Ok(())
}

async fn verify_node(ep: &Endpoint, original: &Value) -> Result<()> {
    let name = s(original, "/metadata/name");
    let current = ep
        .json(Method::GET, &format!("/api/v1/nodes/{}", enc(name)), None)
        .await?;
    let uid = s(original, "/metadata/uid");
    if uid.is_empty()
        || s(&current, "/metadata/uid") != uid
        || util::is_deleting(&current)
        || current.pointer("/metadata/annotations/cluster.litek8s.dev~1ssh")
            != original.pointer("/metadata/annotations/cluster.litek8s.dev~1ssh")
    {
        bail!("node {name} changed during the move");
    }
    require_crun(&current)?;
    require_managed_hostname(&current, name)
}

async fn ssh_output(ssh: &Ssh, script: &str) -> Result<String> {
    let out = tokio::process::Command::new("ssh")
        .args(ssh.args(true))
        .arg(script)
        .stdin(Stdio::null())
        .output()
        .await
        .with_context(|| format!("running ssh {}", ssh.display()))?;
    if !out.status.success() {
        bail!(
            "ssh {}: {}",
            ssh.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// tar on the old node, through this machine, into the new one.
async fn copy(from: &Ssh, to: &Ssh, dir: &str) -> Result<()> {
    let mut src = tokio::process::Command::new("ssh")
        .args(from.args(true))
        .arg(tar_script(&archive_create(dir)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context("starting ssh to the old node")?;
    let out: Stdio = src.stdout.take().context("no tar output")?.try_into()?;
    let dst = tokio::process::Command::new("ssh")
        .args(to.args(true))
        .arg(archive_extract(dir))
        .stdin(out)
        .status();
    let (a, b) = tokio::join!(src.wait(), dst);
    if !a?.success() {
        bail!("reading the volume on {} failed", from.display());
    }
    if !b?.success() {
        bail!("writing the volume on {} failed", to.display());
    }
    Ok(())
}

async fn checksum(ssh: &Ssh, dir: &str) -> Result<String> {
    let out = ssh_output(ssh, &checksum_script(dir)).await?;
    Ok(read_digest(&out).to_owned())
}

fn read_digest(output: &str) -> &str {
    output.split_whitespace().next().unwrap_or_default()
}

const VERIFY_MOUNT: &str = "/volume-move-data";

fn verifier(claim: &str, node: &str) -> Value {
    json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {"generateName": "litek8s-volume-move-"},
        "spec": {
            "nodeName": node,
            "automountServiceAccountToken": false,
            "restartPolicy": "Never",
            "activeDeadlineSeconds": 900,
            "terminationGracePeriodSeconds": 1,
            "securityContext": {
                "runAsNonRoot": true, "runAsUser": 65534,
                "seccompProfile": {"type": "RuntimeDefault"},
            },
            "volumes": [{"name": "data", "persistentVolumeClaim": {"claimName": claim, "readOnly": true}}],
            "containers": [{
                "name": "verify", "image": "busybox:1.36.1", "command": ["/bin/sleep", "900"],
                "securityContext": {"allowPrivilegeEscalation": false, "capabilities": {"drop": ["ALL"]}},
                "volumeMounts": [{"name": "data", "mountPath": VERIFY_MOUNT, "readOnly": true}],
            }],
        }
    })
}

fn verifier_container(pod: &Value) -> Result<Option<&str>> {
    let Some(status) = pod
        .pointer("/status/containerStatuses")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|status| s(status, "/name") == "verify")
    else {
        return Ok(None);
    };
    if status.pointer("/state/running").is_none() {
        return Ok(None);
    }
    let id = s(status, "/containerID")
        .strip_prefix("crun://")
        .filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .context("verification Pod is not running in a recognized crun container")?;
    Ok(Some(id))
}

fn mounted_checksum_script(node_dir: &std::path::Path, id: &str, dir: &str) -> String {
    // The crun shim writes the container's host PID next to its OCI bundle.
    // Hash through the mounted volume and prove it is the directory we copy.
    let init_pid = sh_quote(&format!(
        "{}/crun/containers/{id}/init.pid",
        node_dir.display()
    ));
    let dir = sh_quote(dir);
    tar_script(&format!(
        r#"pid=$(cat -- {init_pid}) || {{ echo 'cannot find verifier in --node-dir' >&2; exit 1; }}
[[ $pid =~ ^[1-9][0-9]*$ ]]
cd "/proc/$pid/root{VERIFY_MOUNT}"
test {dir} -ef . || {{ echo 'verification Pod mounted a different directory' >&2; exit 1; }}
{}"#,
        archive_checksum(".")
    ))
}

async fn mounted_checksum(
    ep: &Endpoint,
    ns: &str,
    pod: &Value,
    ssh: &Ssh,
    node_dir: &std::path::Path,
    dir: &str,
) -> Result<String> {
    let node = s(pod, "/spec/nodeName");
    let claim = s(pod, "/spec/volumes/0/persistentVolumeClaim/claimName");
    let collection = format!("/api/v1/namespaces/{}/pods", enc(ns));
    let created = ep.json(Method::POST, &collection, Some(pod)).await?;
    let name = s(&created, "/metadata/name");
    let uid = s(&created, "/metadata/uid");
    if name.is_empty() || uid.is_empty() {
        bail!("the verification Pod has no name or UID");
    }
    let path = format!("{collection}/{}", enc(name));
    let verified = async {
        let start = Instant::now();
        loop {
            let current = ep.json(Method::GET, &path, None).await?;
            if s(&current, "/metadata/uid") != uid
                || s(&current, "/spec/nodeName") != node
                || current["spec"]["volumes"] != pod["spec"]["volumes"]
                || s(&current, "/spec/containers/0/name") != "verify"
                || current["spec"]["containers"][0]["volumeMounts"]
                    != pod["spec"]["containers"][0]["volumeMounts"]
                || util::is_deleting(&current)
            {
                bail!("the verification Pod changed or is being deleted");
            }
            if let Some(id) = verifier_container(&current)? {
                let out = ssh_output(ssh, &mounted_checksum_script(node_dir, id, dir)).await?;
                return Ok(read_digest(&out).to_owned());
            }
            if matches!(s(&current, "/status/phase"), "Failed" | "Succeeded")
                || start.elapsed() > Duration::from_secs(120)
            {
                bail!(
                    "verification Pod {ns}/{name} did not mount {claim} on {node} (phase {})",
                    s(&current, "/status/phase")
                );
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    .await;
    let cleanup = async {
        ep.json(
            Method::DELETE,
            &path,
            Some(&json!({"preconditions": {"uid": uid}})),
        )
        .await?;
        wait_gone(ep, &path, "the verification Pod").await
    }
    .await;
    match (verified, cleanup) {
        (result, Ok(())) => result,
        (Ok(_), Err(cleanup)) => {
            Err(cleanup).context(format!("removing verification Pod {ns}/{name}"))
        }
        (Err(error), Err(cleanup)) => Err(error.context(format!(
            "could not remove verification Pod {ns}/{name}: {cleanup:#}"
        ))),
    }
}

struct MoveBinding<'a> {
    pv_uid: &'a str,
    claim_uid: &'a str,
    node: &'a str,
}

impl MoveBinding<'_> {
    fn is_bound(&self, pv: &Value, pvc: &Value) -> bool {
        !self.pv_uid.is_empty()
            && !self.claim_uid.is_empty()
            && s(pv, "/metadata/uid") == self.pv_uid
            && s(pvc, "/metadata/uid") == self.claim_uid
            && local_volume::backing(pv) == Some(local_volume::Backing::Managed(self.node))
            && !util::is_deleting(pv)
            && !util::is_deleting(pvc)
            && local_volume::bound_to(pv, pvc)
    }

    fn restored(&self, pv: &Value, pvc: &Value) -> bool {
        self.is_bound(pv, pvc) && local_volume::recorded_volume_uid(pvc) == self.pv_uid
    }

    async fn read(&self, ep: &Endpoint, pv_path: &str, pvc_path: &str) -> Result<(Value, Value)> {
        let (pv, pvc) = tokio::try_join!(
            ep.json(Method::GET, pv_path, None),
            ep.json(Method::GET, pvc_path, None),
        )?;
        if s(&pv, "/metadata/uid") != self.pv_uid
            || s(&pvc, "/metadata/uid") != self.claim_uid
            || local_volume::managed_node(&pv) != Some(self.node)
        {
            bail!("the volume, claim or node changed during the move");
        }
        Ok((pv, pvc))
    }

    async fn wait_bound(&self, ep: &Endpoint, pv_path: &str, pvc_path: &str) -> Result<()> {
        let start = Instant::now();
        loop {
            let (pv, pvc) = self.read(ep, pv_path, pvc_path).await?;
            if self.restored(&pv, &pvc) {
                return Ok(());
            }
            if util::is_deleting(&pv)
                || util::is_deleting(&pvc)
                || s(&pvc, "/status/phase") == "Lost"
            {
                bail!("the replacement volume or claim is being deleted or has lost its binding");
            }
            if start.elapsed() > Duration::from_secs(120) {
                bail!("the replacement volume and claim did not bind after 2 minutes");
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
}

async fn wait_gone(ep: &Endpoint, path: &str, what: &str) -> Result<()> {
    let start = Instant::now();
    loop {
        let response = tokio::time::timeout(
            Duration::from_secs(30),
            ep.send(Method::GET, path, None, Vec::new()),
        )
        .await
        .with_context(|| format!("checking whether {what} was deleted"))??;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        let status = response.status();
        check(status, &response.into_body().collect().await?.to_bytes())?;
        if start.elapsed() > Duration::from_secs(120) {
            bail!("{what} is still there after 2 minutes");
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

fn original_claim_held(pv: &Value, pv_uid: &str, ns: &str, name: &str, claim_uid: &str) -> bool {
    s(pv, "/metadata/uid") == pv_uid
        && s(pv, "/spec/persistentVolumeReclaimPolicy") == "Retain"
        && !util::is_deleting(pv)
        && s(pv, "/spec/claimRef/namespace") == ns
        && s(pv, "/spec/claimRef/name") == name
        && s(pv, "/spec/claimRef/uid") == claim_uid
}

fn released_for_original_claim(
    pv: &Value,
    pv_uid: &str,
    ns: &str,
    name: &str,
    claim_uid: &str,
) -> bool {
    original_claim_held(pv, pv_uid, ns, name, claim_uid) && s(pv, "/status/phase") == "Released"
}

async fn wait_released(
    ep: &Endpoint,
    path: &str,
    pv_uid: &str,
    ns: &str,
    name: &str,
    claim_uid: &str,
) -> Result<Value> {
    let start = Instant::now();
    loop {
        let pv = ep.json(Method::GET, path, None).await?;
        if !original_claim_held(&pv, pv_uid, ns, name, claim_uid) {
            bail!("the old volume changed or is being deleted");
        }
        if released_for_original_claim(&pv, pv_uid, ns, name, claim_uid) {
            return Ok(pv);
        }
        if start.elapsed() > Duration::from_secs(120) {
            bail!("the old volume was not released after 2 minutes");
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn list_pods(ep: &Endpoint, ns: &str) -> Result<Vec<Value>> {
    let v = ep
        .json(
            Method::GET,
            &format!("/api/v1/namespaces/{}/pods", enc(ns)),
            None,
        )
        .await?;
    v["items"]
        .as_array()
        .cloned()
        .context("the Pod list has no items")
}

async fn require_no_pods(ep: &Endpoint, ns: &str, claim: &str) -> Result<()> {
    if !pods_using(&list_pods(ep, ns).await?, claim).is_empty() {
        bail!("pods began using {ns}/{claim} during the move");
    }
    Ok(())
}

fn controlling_owner<'a>(obj: &'a Value, what: &str) -> Result<&'a Value> {
    obj.pointer("/metadata/ownerReferences")
        .and_then(Value::as_array)
        .and_then(|references| {
            references.iter().find(|reference| {
                reference.get("controller").and_then(Value::as_bool) == Some(true)
            })
        })
        .with_context(|| {
            format!(
                "{what} has no controlling owner: stop it yourself, then run again without --scale"
            )
        })
}

fn require_same_object(reference: &Value, object: &Value, kind: &str) -> Result<()> {
    let expected = s(reference, "/uid");
    let actual = s(object, "/metadata/uid");
    let name = s(reference, "/name");
    if expected.is_empty() || actual != expected || s(object, "/metadata/name") != name {
        bail!(
            "{kind} {name} uid is {actual:?}, expected controlling ownerReference {expected:?}: leaving its replica count unchanged"
        );
    }
    Ok(())
}

fn owner_from(kind: &'static str, reference: &Value, object: &Value) -> Result<Owner> {
    require_same_object(reference, object, kind)?;
    Ok(Owner {
        kind,
        name: s(reference, "/name").to_string(),
        uid: s(object, "/metadata/uid").to_string(),
        replicas: observed_replicas(object),
    })
}

/// Pod → ReplicaSet → Deployment, both controlling UIDs required.
fn deployment_from_chain(pod: &Value, replicaset: &Value, deployment: &Value) -> Result<Owner> {
    let pod_name = s(pod, "/metadata/name");
    let replicaset_ref = controlling_owner(pod, &format!("pod {pod_name}"))?;
    if s(replicaset_ref, "/kind") != "ReplicaSet" {
        bail!(
            "pod {pod_name} belongs to a {}: stop it yourself, then run again without --scale",
            s(replicaset_ref, "/kind")
        );
    }
    require_same_object(replicaset_ref, replicaset, "ReplicaSet")?;
    let deployment_ref = controlling_owner(
        replicaset,
        &format!("ReplicaSet {}", s(replicaset_ref, "/name")),
    )?;
    if s(deployment_ref, "/kind") != "Deployment" {
        bail!("pod {pod_name}: its ReplicaSet has no Deployment; stop it yourself");
    }
    owner_from("Deployment", deployment_ref, deployment)
}

fn statefulset_from_pod(pod: &Value, statefulset: &Value) -> Result<Owner> {
    let pod_name = s(pod, "/metadata/name");
    let reference = controlling_owner(pod, &format!("pod {pod_name}"))?;
    if s(reference, "/kind") != "StatefulSet" {
        bail!(
            "pod {pod_name} belongs to a {}: stop it yourself, then run again without --scale",
            s(reference, "/kind")
        );
    }
    owner_from("StatefulSet", reference, statefulset)
}

/// The StatefulSets and Deployments behind `pods` (a ReplicaSet's owner).
async fn owners_of(ep: &Endpoint, ns: &str, pods: &[&Value]) -> Result<Vec<Owner>> {
    let mut out: Vec<Owner> = Vec::new();
    for pod in pods {
        let pod_name = s(pod, "/metadata/name");
        let reference = controlling_owner(pod, &format!("pod {pod_name}"))?;
        let owner = match s(reference, "/kind") {
            "StatefulSet" => {
                let object = ep
                    .json(
                        Method::GET,
                        &format!(
                            "/apis/apps/v1/namespaces/{}/statefulsets/{}",
                            enc(ns),
                            enc(s(reference, "/name"))
                        ),
                        None,
                    )
                    .await?;
                statefulset_from_pod(pod, &object)?
            }
            "ReplicaSet" => {
                let replicaset = ep
                    .json(
                        Method::GET,
                        &format!(
                            "/apis/apps/v1/namespaces/{}/replicasets/{}",
                            enc(ns),
                            enc(s(reference, "/name"))
                        ),
                        None,
                    )
                    .await?;
                require_same_object(reference, &replicaset, "ReplicaSet")?;
                let deployment_ref = controlling_owner(
                    &replicaset,
                    &format!("ReplicaSet {}", s(reference, "/name")),
                )?;
                if s(deployment_ref, "/kind") != "Deployment" {
                    bail!("pod {pod_name}: its ReplicaSet has no Deployment; stop it yourself");
                }
                let deployment = ep
                    .json(
                        Method::GET,
                        &format!(
                            "/apis/apps/v1/namespaces/{}/deployments/{}",
                            enc(ns),
                            enc(s(deployment_ref, "/name"))
                        ),
                        None,
                    )
                    .await?;
                deployment_from_chain(pod, &replicaset, &deployment)?
            }
            kind => bail!(
                "pod {pod_name} belongs to a {kind}: stop it yourself, then run again without --scale"
            ),
        };
        if out
            .iter()
            .any(|existing| existing.kind == owner.kind && existing.uid == owner.uid)
        {
            continue;
        }
        out.push(owner);
    }
    Ok(out)
}

fn observed_replicas(obj: &Value) -> i64 {
    obj.pointer("/spec/replicas")
        .and_then(Value::as_i64)
        .unwrap_or(1)
}

/// Pause or resume only while this is still the recorded owner in the replica
/// state the move expects. A replacement with the same name is not patched.
fn scale_change(owner: &Owner, current: &Value, to_zero: bool) -> Result<Option<Value>> {
    let uid = s(current, "/metadata/uid");
    if owner.uid.is_empty() || uid != owner.uid {
        bail!(
            "{} {} uid is {uid:?}, expected {}: leaving its replica count unchanged",
            owner.kind,
            owner.name,
            owner.uid
        );
    }
    let observed = observed_replicas(current);
    let expected = if to_zero { owner.replicas } else { 0 };
    if observed != expected {
        bail!(
            "{} {} has {observed} replicas, expected {expected}: leaving its replica count unchanged",
            owner.kind,
            owner.name
        );
    }
    let desired = if to_zero { 0 } else { owner.replicas };
    if observed == desired {
        return Ok(None);
    }
    let mut ops = vec![json!({"op": "test", "path": "/metadata/uid", "value": owner.uid})];
    if current.pointer("/spec/replicas").is_some() {
        ops.push(json!({"op": "test", "path": "/spec/replicas", "value": expected}));
        ops.push(json!({"op": "replace", "path": "/spec/replicas", "value": desired}));
    } else {
        ops.push(json!({"op": "add", "path": "/spec/replicas", "value": desired}));
    }
    Ok(Some(Value::Array(ops)))
}

struct ScaleReport {
    changed: Vec<Owner>,
    errors: Vec<String>,
}

async fn scale_owner(ep: &Endpoint, ns: &str, owner: &Owner, to_zero: bool) -> Result<bool> {
    let current = ep
        .json(Method::GET, &owner.path(ns), None)
        .await
        .with_context(|| format!("reading {} {}", owner.kind, owner.name))?;
    let Some(patch) = scale_change(owner, &current, to_zero)? else {
        return Ok(false);
    };
    let replicas = if to_zero { 0 } else { owner.replicas };
    ep.json_typed(
        Method::PATCH,
        &owner.path(ns),
        "application/json-patch+json",
        Some(&patch),
    )
    .await
    .with_context(|| {
        format!(
            "scaling {} {} to {replicas} while its uid and replica count still match",
            owner.kind, owner.name
        )
    })?;
    println!("  {} {} → {replicas}", owner.kind, owner.name);
    Ok(true)
}

/// Pause stops after the first failure. Resume and other compensations try
/// every selected owner even when one of them fails.
async fn scale_each(
    ep: &Endpoint,
    ns: &str,
    owners: &[Owner],
    to_zero: bool,
    stop_on_error: bool,
) -> ScaleReport {
    let mut changed = Vec::new();
    let mut errors = Vec::new();
    for owner in owners {
        match scale_owner(ep, ns, owner, to_zero).await {
            Ok(true) => changed.push(owner.clone()),
            Ok(false) => {}
            Err(error) => {
                errors.push(format!("{:#}", error));
                if stop_on_error {
                    break;
                }
            }
        }
    }
    ScaleReport { changed, errors }
}

fn scale_error(errors: &[String]) -> Result<()> {
    if errors.is_empty() {
        Ok(())
    } else {
        bail!("{}", errors.join("; "))
    }
}

async fn wait_no_pods(ep: &Endpoint, ns: &str, claim: &str) -> Result<()> {
    let start = Instant::now();
    loop {
        let pods = list_pods(ep, ns).await?;
        let left = pods_using(&pods, claim);
        if left.is_empty() {
            return Ok(());
        }
        if start.elapsed() > Duration::from_secs(300) {
            let names: Vec<&str> = left.iter().map(|p| s(p, "/metadata/name")).collect();
            bail!(
                "pods still using {claim} after 5 minutes: {}",
                names.join(", ")
            );
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn confirm(question: &str) -> Result<bool> {
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

pub async fn run(args: MoveArgs) -> Result<()> {
    let (ns, claim) = parse_claim(&args.claim, &args.namespace)?;
    if !args.node_dir.is_absolute() {
        bail!("--node-dir must be an absolute path on both nodes");
    }
    let ep = crate::obs::cli::endpoint(args.context.as_deref())?;
    let version = ep.json(Method::GET, "/version", None).await?;
    if !crate::mcp::guard::is_litek8s_version(&version) {
        bail!("volume move requires a litek8s API server");
    }
    let pvc_path = format!(
        "/api/v1/namespaces/{}/persistentvolumeclaims/{}",
        enc(ns),
        enc(claim)
    );
    let pvc = ep
        .json(Method::GET, &pvc_path, None)
        .await
        .with_context(|| format!("claim {ns}/{claim}"))?;
    let pv_name = s(&pvc, "/spec/volumeName").to_string();
    if pv_name.is_empty() {
        bail!("claim {ns}/{claim} is not bound to a volume yet");
    }
    let pv_path = format!("/api/v1/persistentvolumes/{}", enc(&pv_name));
    let pv = ep.json(Method::GET, &pv_path, None).await?;
    let from = pv_node(&pv)
        .with_context(|| format!("{pv_name}: volume move requires a bundled local-path PV"))?;
    let original = MoveBinding {
        pv_uid: s(&pv, "/metadata/uid"),
        claim_uid: s(&pvc, "/metadata/uid"),
        node: &from,
    };
    if !original.is_bound(&pv, &pvc) {
        bail!("{ns}/{claim} is not bound to {pv_name} on {from}");
    }
    if !original.restored(&pv, &pvc) {
        bail!(
            "{ns}/{claim} has no matching recorded PV identity. Upgrade the API server and wait for it to reconcile the binding before moving the volume"
        );
    }
    if from == args.to {
        bail!("{ns}/{claim} is already on {from}");
    }
    let from_node = ep
        .json(Method::GET, &format!("/api/v1/nodes/{}", enc(&from)), None)
        .await
        .with_context(|| format!("node {from}"))?;
    let to_node = ep
        .json(
            Method::GET,
            &format!("/api/v1/nodes/{}", enc(&args.to)),
            None,
        )
        .await
        .with_context(|| format!("node {}", args.to))?;
    require_crun(&from_node)?;
    require_crun(&to_node)?;
    require_managed_hostname(&from_node, &from)?;
    require_managed_hostname(&to_node, &args.to)?;
    let (from_ssh, to_ssh) = (node_ssh(&from_node)?, node_ssh(&to_node)?);
    let dir = volume_dir(&args.node_dir, &pv_name);

    let before = ssh_output(&from_ssh, &measure_script(&dir)).await?;
    if before == "missing" {
        bail!("{from} needs a volume directory at {dir}. Check --node-dir");
    }
    let target = sh_quote(&dir);
    if ssh_output(
        &to_ssh,
        &format!(
            "test -d \"$(dirname -- {target})\" || {{ echo 'missing crun volume parent on --node-dir' >&2; exit 1; }}; if test -e {target} || test -L {target}; then echo exists; fi"
        ),
    )
    .await?
        == "exists"
    {
        bail!(
            "{dir} already exists on {}: choose a target with no copy of this volume",
            args.to
        );
    }

    let pods = list_pods(&ep, ns).await?;
    let using = pods_using(&pods, claim);
    let finished: Vec<_> = using
        .iter()
        .filter(|pod| util::is_terminal(pod))
        .map(|pod| s(pod, "/metadata/name"))
        .collect();
    if !finished.is_empty() {
        bail!(
            "finished Pods still hold {ns}/{claim}: {}. Delete them before moving the volume",
            finished.join(", ")
        );
    }
    let owners = if using.is_empty() {
        Vec::new()
    } else if args.scale {
        owners_of(&ep, ns, &using).await?
    } else {
        let names: Vec<&str> = using.iter().map(|p| s(p, "/metadata/name")).collect();
        bail!(
            "{} use {ns}/{claim}: stop them, or pass --scale to scale their owners to 0 and back",
            names.join(", ")
        );
    };
    let (files, bytes) = before.split_once(' ').unwrap_or((&before, "?"));
    println!("{ns}/{claim} ({pv_name}): {from} → {}", args.to);
    println!("  {files} files, {bytes} bytes, copied over SSH through this machine");
    for o in &owners {
        println!(
            "  {} {} is scaled to 0 for the copy, then back to {}",
            o.kind, o.name, o.replicas
        );
    }
    println!(
        "  a GitOps controller that heals replicas (Argo CD, litecd) may scale them back early: pause it first"
    );
    if !args.yes && !confirm("Move it?")? {
        bail!("nothing moved");
    }
    verify_node(&ep, &to_node).await?;

    let saved = std::env::temp_dir().join(format!(
        "litek8s-volume-move-{pv_name}-{}.json",
        std::process::id()
    ));
    let manifest = serde_json::to_vec_pretty(&json!({"pv": pv, "pvc": pvc}))?;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&saved)?
        .write_all(&manifest)?;
    println!("  saved the original PV and claim in {}", saved.display());

    let mut paused = Vec::new();
    let copied = async {
        let pause = scale_each(&ep, ns, &owners, true, true).await;
        paused = pause.changed;
        scale_error(&pause.errors)?;
        wait_no_pods(&ep, ns, claim).await?;
        verify_node(&ep, &from_node).await?;
        verify_node(&ep, &to_node).await?;
        let before = mounted_checksum(
            &ep,
            ns,
            &verifier(claim, &from),
            &from_ssh,
            &args.node_dir,
            &dir,
        )
        .await
        .context("verifying the source claim's mount")?;
        require_no_pods(&ep, ns, claim).await?;
        copy(&from_ssh, &to_ssh, &dir).await?;
        let (source, target) =
            tokio::try_join!(checksum(&from_ssh, &dir), checksum(&to_ssh, &dir))?;
        check_copy(&before, &source, &target)?;
        require_no_pods(&ep, ns, claim).await?;
        verify_node(&ep, &from_node).await?;
        verify_node(&ep, &to_node).await?;
        let (current_pv, current_pvc) = original.read(&ep, &pv_path, &pvc_path).await?;
        if !original.restored(&current_pv, &current_pvc) {
            bail!("the source volume and claim are no longer bound");
        }
        println!("  verified the copy on {} (SHA-256 {target})", args.to);
        anyhow::Ok((current_pv, current_pvc, before))
    }
    .await;
    let (current_pv, current_pvc, expected) = match copied {
        Ok(copy) => copy,
        Err(error) => {
            let recovery = async {
                let (pv, pvc) = original.read(&ep, &pv_path, &pvc_path).await?;
                if !original.is_bound(&pv, &pvc) {
                    bail!("the source volume and claim are no longer bound");
                }
                verify_node(&ep, &from_node).await?;
                let resume = scale_each(&ep, ns, &paused, false, false).await;
                scale_error(&resume.errors)
            }
            .await;
            return match recovery {
                Ok(()) => Err(error),
                Err(recovery) => {
                    Err(error.context(format!("could not resume writers on {from}: {recovery:#}")))
                }
            };
        }
    };

    let new_pv = moved_pv(&current_pv, &args.to);
    let new_pvc = moved_pvc(&current_pvc, &pv_name);
    let cutover = async {
        // Retain: deleting the PV object must not take the old copy with it.
        let retained = ep.json_typed(
            Method::PATCH,
            &pv_path,
            "application/merge-patch+json",
            Some(&json!({"metadata": {"resourceVersion": s(&current_pv, "/metadata/resourceVersion")},
                "spec": {"persistentVolumeReclaimPolicy": "Retain"}})),
        )
        .await?;
        if s(&retained, "/metadata/uid") != original.pv_uid
            || s(&retained, "/spec/persistentVolumeReclaimPolicy") != "Retain"
        {
            bail!("could not confirm Retain on the source volume");
        }
        verify_node(&ep, &to_node).await?;
        ep.json(
            Method::DELETE,
            &pvc_path,
            Some(&json!({"preconditions": {
                "uid": original.claim_uid, "resourceVersion": s(&current_pvc, "/metadata/resourceVersion"),
            }})),
        )
        .await?;
        wait_gone(&ep, &pvc_path, "the claim").await?;
        // A short-lived writer can finish after the last Pod list and before
        // protection releases the deleting claim. Check the data after that drain.
        require_no_pods(&ep, ns, claim).await?;
        verify_node(&ep, &from_node).await?;
        check_checksum(
            &expected,
            &checksum(&from_ssh, &dir).await?,
            "retained source after claim drain",
        )?;
        let retained = wait_released(&ep, &pv_path, original.pv_uid, ns, claim, original.claim_uid).await?;
        if !released_for_original_claim(&retained, original.pv_uid, ns, claim, original.claim_uid) {
            bail!("the old volume no longer belongs to the original claim");
        }
        ep.json(
            Method::DELETE,
            &pv_path,
            Some(&json!({"preconditions": {
                "uid": original.pv_uid, "resourceVersion": s(&retained, "/metadata/resourceVersion"),
            }})),
        )
        .await?;
        wait_gone(&ep, &pv_path, "the volume").await?;
        verify_node(&ep, &to_node).await?;
        require_no_pods(&ep, ns, claim).await?;
        let replacement_pv = ep
            .json(Method::POST, "/api/v1/persistentvolumes", Some(&new_pv))
            .await
            .with_context(|| format!("re-creating {pv_name}"))?;
        let pv_uid = s(&replacement_pv, "/metadata/uid");
        if pv_uid.is_empty()
            || pv_uid == original.pv_uid
            || s(&replacement_pv, "/metadata/name") != pv_name
            || local_volume::managed_node(&replacement_pv) != Some(args.to.as_str())
        {
            bail!("the replacement volume has an unexpected identity or destination");
        }
        let replacement_pvc = ep
            .json(
                Method::POST,
                &format!("/api/v1/namespaces/{}/persistentvolumeclaims", enc(ns)),
                Some(&new_pvc),
            )
            .await
            .with_context(|| format!("re-creating {ns}/{claim}"))?;
        let claim_uid = s(&replacement_pvc, "/metadata/uid");
        if claim_uid.is_empty()
            || claim_uid == original.claim_uid
            || s(&replacement_pvc, "/metadata/name") != claim
        {
            bail!("the replacement claim has an unexpected identity");
        }
        let replacement = MoveBinding {
            pv_uid,
            claim_uid,
            node: &args.to,
        };
        replacement.wait_bound(&ep, &pv_path, &pvc_path).await?;
        verify_node(&ep, &to_node).await?;
        require_no_pods(&ep, ns, claim).await?;
        let mounted = mounted_checksum(
            &ep,
            ns,
            &verifier(claim, &args.to),
            &to_ssh,
            &args.node_dir,
            &dir,
        )
        .await
        .context("verifying the replacement claim's mount")?;
        check_checksum(&expected, &mounted, "replacement mount")?;
        replacement.wait_bound(&ep, &pv_path, &pvc_path).await?;
        verify_node(&ep, &to_node).await?;
        verify_node(&ep, &from_node).await?;
        check_checksum(
            &expected,
            &checksum(&from_ssh, &dir).await?,
            "retained source",
        )?;
        require_no_pods(&ep, ns, claim).await?;
        println!(
            "  {ns}/{claim} is bound to {pv_name} on {} (mounted SHA-256 {mounted})",
            args.to
        );
        anyhow::Ok((pv_uid.to_owned(), claim_uid.to_owned()))
    }
    .await;
    let (pv_uid, claim_uid) = cutover.with_context(|| {
        format!(
            "volume cutover stopped with workloads paused. Inspect the volumes and saved manifests at {}",
            saved.display()
        )
    })?;

    let resume = scale_each(&ep, ns, &paused, false, false).await;
    scale_error(&resume.errors).with_context(|| {
        format!(
            "resuming workloads on {}; the source was kept and original manifests are in {}",
            args.to,
            saved.display()
        )
    })?;
    if args.delete_source {
        // Avoid removing a source that has changed since the retained check.
        let deletion = async {
            let replacement = MoveBinding {
                pv_uid: &pv_uid,
                claim_uid: &claim_uid,
                node: &args.to,
            };
            let (pv, pvc) = replacement.read(&ep, &pv_path, &pvc_path).await?;
            if !replacement.restored(&pv, &pvc) {
                bail!("the replacement volume and claim are no longer bound");
            }
            verify_node(&ep, &to_node).await?;
            verify_node(&ep, &from_node).await?;
            ssh_output(&from_ssh, &delete_verified_source_script(&dir, &expected)).await
        }
        .await;
        deletion.with_context(|| format!(
            "removing the source on {from} after resuming workloads on {}. Original manifests are in {}",
            args.to, saved.display()
        ))?;
        println!("  removed the old copy on {from}");
    } else {
        println!(
            "  the old copy stays on {from} at {dir}: remove it once the workload looks right"
        );
    }
    let _ = std::fs::remove_file(saved);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pv() -> Value {
        json!({
            "metadata": {"name": "pvc-1", "uid": "u", "resourceVersion": "9", "creationTimestamp": "t",
                "finalizers": ["kubernetes.io/pv-protection"],
                "annotations": {"pv.kubernetes.io/provisioned-by": "litek8s.dev/local-path"}},
            "spec": {
                "capacity": {"storage": "5Gi"}, "accessModes": ["ReadWriteOnce"],
                "persistentVolumeReclaimPolicy": "Delete", "storageClassName": "local-path",
                "local": {"path": "/var/lib/litek8s/volumes/pvc-1"},
                "claimRef": {"namespace": "db", "name": "data-0", "uid": "c", "resourceVersion": "3"},
                "nodeAffinity": {"required": {"nodeSelectorTerms": [{"matchExpressions": [
                    {"key": "kubernetes.io/hostname", "operator": "In", "values": ["n1"]}]}]}}
            },
            "status": {"phase": "Bound"}
        })
    }

    #[test]
    fn claims_parse_with_or_without_namespace() {
        assert_eq!(
            parse_claim("db/data-0", "default").unwrap(),
            ("db", "data-0")
        );
        assert_eq!(parse_claim("data-0", "db").unwrap(), ("db", "data-0"));
        assert!(parse_claim("a/b/c", "x").is_err());
        assert!(parse_claim("/x", "x").is_err());
    }

    #[test]
    fn a_volume_names_one_node() {
        assert_eq!(pv_node(&pv()).as_deref(), Some("n1"));
        let mut two = pv();
        two["spec"]["nodeAffinity"]["required"]["nodeSelectorTerms"][0]["matchExpressions"][0]["values"] =
            json!(["n1", "n2"]);
        assert_eq!(pv_node(&two), None);
        assert_eq!(pv_node(&json!({"spec": {}})), None);
    }

    #[test]
    fn the_moved_volume_keeps_its_claim_and_policy_on_the_new_node() {
        let m = moved_pv(&pv(), "n2");
        assert_eq!(pv_node(&m).as_deref(), Some("n2"));
        assert_eq!(
            m["metadata"],
            json!({"name": "pvc-1", "annotations": {"pv.kubernetes.io/provisioned-by": "litek8s.dev/local-path"}})
        );
        assert_eq!(
            m["spec"]["claimRef"],
            json!({"apiVersion": "v1", "kind": "PersistentVolumeClaim", "namespace": "db", "name": "data-0"})
        );
        assert_eq!(m["spec"]["persistentVolumeReclaimPolicy"], "Delete");
        assert_eq!(m["spec"]["local"]["path"], "/var/lib/litek8s/volumes/pvc-1");
        assert!(m.get("status").is_none());
    }

    #[test]
    fn the_moved_claim_asks_for_the_volume_by_name() {
        let pvc = json!({
            "metadata": {"name": "data-0", "namespace": "db", "uid": "c", "labels": {"app": "db"},
                "annotations": {"pv.kubernetes.io/bind-completed": "yes", "pv.kubernetes.io/bound-by-controller": "yes", "keep": "me", "volume.kubernetes.io/selected-node": "n1", (local_volume::BOUND_VOLUME_UID): "u"}},
            "spec": {"accessModes": ["ReadWriteOnce"], "resources": {"requests": {"storage": "5Gi"}},
                "storageClassName": "local-path", "volumeName": "pvc-1"},
            "status": {"phase": "Bound"}
        });
        let m = moved_pvc(&pvc, "pvc-1");
        assert_eq!(
            m["metadata"],
            json!({"name": "data-0", "namespace": "db", "labels": {"app": "db"}, "annotations": {"keep": "me"}})
        );
        assert_eq!(m["spec"]["volumeName"], "pvc-1");
        assert_eq!(m["spec"]["resources"]["requests"]["storage"], "5Gi");
    }

    #[test]
    fn a_move_requires_the_replacement_binding_and_destination() {
        let mut pv = moved_pv(&pv(), "n2");
        pv["metadata"]["uid"] = json!("replacement-pv");
        pv["spec"]["claimRef"]["uid"] = json!("replacement-claim");
        pv["status"]["phase"] = json!("Bound");
        let mut pvc = json!({
            "metadata": {"name": "data-0", "namespace": "db", "uid": "replacement-claim",
                "annotations": {(local_volume::BOUND_VOLUME_UID): "replacement-pv"}},
            "spec": {"volumeName": "pvc-1"}, "status": {"phase": "Bound"},
        });
        let binding = MoveBinding {
            pv_uid: "replacement-pv",
            claim_uid: "replacement-claim",
            node: "n2",
        };
        assert!(binding.restored(&pv, &pvc));
        assert!(
            !MoveBinding {
                node: "n1",
                ..binding
            }
            .restored(&pv, &pvc)
        );
        assert!(
            !MoveBinding {
                pv_uid: "old-pv",
                ..binding
            }
            .restored(&pv, &pvc)
        );
        assert!(
            !MoveBinding {
                claim_uid: "old-claim",
                ..binding
            }
            .restored(&pv, &pvc)
        );
        pv["spec"]["claimRef"]["uid"] = json!("old-claim");
        assert!(!binding.restored(&pv, &pvc));
        pv["spec"]["claimRef"]["uid"] = json!("replacement-claim");
        pvc["metadata"]["annotations"][local_volume::BOUND_VOLUME_UID] = json!("old-pv");
        assert!(!binding.restored(&pv, &pvc));
        pvc["metadata"]["annotations"] = json!({});
        assert!(!binding.restored(&pv, &pvc));
        pvc["metadata"]["annotations"][local_volume::BOUND_VOLUME_UID] = json!("replacement-pv");
        pvc["status"]["phase"] = json!("Lost");
        assert!(!binding.restored(&pv, &pvc));
    }

    #[test]
    fn checksum_verification_rejects_same_size_corruption_and_source_changes() {
        use sha2::{Digest, Sha256};

        let before = format!("{:x}", Sha256::digest(b"original"));
        let corrupt = format!("{:x}", Sha256::digest(b"changed!"));
        assert!(check_copy(&before, &before, &before).is_ok());
        assert!(check_copy(&before, &before, &corrupt).is_err());
        assert!(check_copy(&before, &corrupt, &corrupt).is_err());
        assert!(check_copy("", "", "").is_err());
    }

    #[test]
    fn scheduled_terminal_pods_still_hold_the_claim() {
        let pod = |name: &str, claim: &str, phase: &str, node: &str| {
            json!({"metadata": {"name": name}, "status": {"phase": phase},
            "spec": {"nodeName": node, "volumes": [
                {"name": "d", "persistentVolumeClaim": {"claimName": claim}}
            ]}})
        };
        let pods = vec![
            pod("active", "data-0", "Running", "n1"),
            pod("pending", "data-0", "Pending", ""),
            pod("different-claim", "data-1", "Running", "n1"),
            pod("finished", "data-0", "Succeeded", "n1"),
            pod("failed", "data-0", "Failed", "n1"),
            pod("unscheduled", "data-0", "Failed", ""),
        ];
        let names: Vec<&str> = pods_using(&pods, "data-0")
            .iter()
            .map(|p| s(p, "/metadata/name"))
            .collect();
        assert_eq!(names, ["active", "pending", "finished", "failed"]);
    }

    #[test]
    fn move_requires_positive_crun_runtime_identification() {
        let mut node = json!({"metadata": {"name": "n2"}});
        assert!(require_crun(&node).is_err());
        for runtime in ["docker://28.0", "containerd://2.1", "crun://"] {
            node["status"] = json!({"nodeInfo": {"containerRuntimeVersion": runtime}});
            let error = require_crun(&node).unwrap_err().to_string();
            assert!(error.contains("node n2"));
            assert!(error.contains(runtime));
        }
        node["status"]["nodeInfo"]["containerRuntimeVersion"] = json!("crun://1.21");
        assert!(require_crun(&node).is_ok());
    }

    #[test]
    fn move_requires_the_managed_hostname_to_match_the_node_name() {
        let mut node = json!({"metadata": {"name": "n2"}});
        assert!(require_managed_hostname(&node, "n2").is_err());
        node["metadata"]["labels"]["kubernetes.io/hostname"] = json!("alias");
        assert!(
            require_managed_hostname(&node, "n2")
                .unwrap_err()
                .to_string()
                .contains("node n2 has kubernetes.io/hostname \"alias\"")
        );
        assert!(require_managed_hostname(&node, "alias").is_err());
        node["metadata"]["labels"]["kubernetes.io/hostname"] = json!("n2");
        assert!(require_managed_hostname(&node, "n2").is_ok());
    }

    #[test]
    fn tar_metadata_diagnostics_fail_the_copy_and_disarm_source_deletion() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("old volume");
        let target = tmp.path().join("new volume");
        std::fs::create_dir(&source).unwrap();
        let source_sentinel = source.join("sentinel");
        std::fs::write(&source_sentinel, "original").unwrap();
        let source = source.to_str().unwrap();
        let target = target.to_str().unwrap();
        let digest = "0123456789abcdef".repeat(4);
        for (tool, script) in [
            (
                "tar",
                r#"#!/bin/sh
test -z "$TAR_OPTIONS" || exit 2
if [ "$TAR_TEST_WARNING" = yes ]; then
    echo 'tar: cannot preserve extended attributes' >&2
fi
printf archive
"#
                .to_string(),
            ),
            (
                "sha256sum",
                format!("#!/bin/sh\ncat >/dev/null\nprintf '%s  -\\n' {digest}\n"),
            ),
        ] {
            let path = tmp.path().join(tool);
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = std::env::join_paths(
            std::iter::once(tmp.path().to_owned())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let run = |script: &str, warning: &str| {
            Command::new("bash")
                .args(["-c", script])
                .env("PATH", &path)
                .env("TAR_OPTIONS", "--no-xattrs --no-acls")
                .env("TAR_TEST_WARNING", warning)
                .output()
                .unwrap()
        };
        let archive = tar_script(&archive_create(source));
        let success = run(&archive, "no");
        assert!(success.status.success());
        assert_eq!(success.stdout, b"archive");
        assert!(run(&checksum_script(source), "no").status.success());
        for script in [
            archive,
            archive_extract(target),
            checksum_script(source),
            delete_verified_source_script(source, &digest),
        ] {
            let failure = run(&script, "yes");
            assert!(!failure.status.success(), "{script}");
            assert_eq!(
                failure.stderr,
                b"tar: cannot preserve extended attributes\n"
            );
        }
        assert_eq!(std::fs::read(source_sentinel).unwrap(), b"original");
    }

    #[test]
    fn verifier_uses_the_claim_read_only_and_accepts_only_a_running_crun_container() {
        let mut pod = verifier("db-data", "n2");
        assert_eq!(s(&pod, "/spec/nodeName"), "n2");
        assert_eq!(
            pod["spec"]["volumes"][0]["persistentVolumeClaim"],
            json!({"claimName": "db-data", "readOnly": true})
        );
        assert_eq!(
            pod["spec"]["containers"][0]["volumeMounts"][0],
            json!({"name": "data", "mountPath": VERIFY_MOUNT, "readOnly": true})
        );
        assert!(verifier_container(&pod).unwrap().is_none());
        let id = "0123456789abcdef0123456789abcdef";
        pod["status"]["containerStatuses"] = json!([{
            "name": "verify", "state": {"running": {}}, "containerID": format!("crun://{id}"),
        }]);
        assert_eq!(verifier_container(&pod).unwrap(), Some(id));
        pod["status"]["containerStatuses"][0]["containerID"] = json!(format!("containerd://{id}"));
        assert!(verifier_container(&pod).is_err());
        pod["status"]["containerStatuses"][0]["containerID"] = json!("crun://../bundle");
        assert!(verifier_container(&pod).is_err());
    }

    #[test]
    fn scale_change_leaves_a_replacement_owner_unchanged() {
        let owner = Owner {
            kind: "Deployment",
            name: "web".into(),
            uid: "deploy-1".into(),
            replicas: 3,
        };
        let replacement = json!({"metadata": {"uid": "deploy-2"}, "spec": {"replicas": 1}});
        let error = scale_change(&owner, &replacement, false).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("leaving its replica count unchanged")
        );
        assert!(scale_change(&owner, &replacement, true).is_err());

        let running = json!({"metadata": {"uid": "deploy-1"}, "spec": {"replicas": 3}});
        let pause = scale_change(&owner, &running, true).unwrap().unwrap();
        assert_eq!(pause[0]["path"], "/metadata/uid");
        assert_eq!(pause[0]["value"], "deploy-1");
        assert_eq!(pause[1]["value"], 3);
        assert_eq!(pause[2]["op"], "replace");
        assert_eq!(pause[2]["value"], 0);

        let paused = json!({"metadata": {"uid": "deploy-1"}, "spec": {"replicas": 0}});
        let resume = scale_change(&owner, &paused, false).unwrap().unwrap();
        assert_eq!(resume[1]["op"], "test");
        assert_eq!(resume[1]["value"], 0);
        assert_eq!(resume[2]["value"], 3);
        assert!(scale_change(&owner, &paused, true).is_err());
        assert!(scale_change(&owner, &running, false).is_err());
        let drifted = json!({"metadata": {"uid": "deploy-1"}, "spec": {"replicas": 2}});
        assert!(scale_change(&owner, &drifted, true).is_err());
    }

    #[test]
    fn owner_chain_checks_both_controlling_uids() {
        let pod = json!({"metadata": {"name": "web-0", "ownerReferences": [
            {"kind": "ReplicaSet", "name": "web-rs", "uid": "rs-1", "controller": true}
        ]}});
        let replicaset = json!({"metadata": {"name": "web-rs", "uid": "rs-1", "ownerReferences": [
            {"kind": "Deployment", "name": "web", "uid": "deploy-1", "controller": true}
        ]}});
        let deployment =
            json!({"metadata": {"name": "web", "uid": "deploy-1"}, "spec": {"replicas": 3}});
        let owner = deployment_from_chain(&pod, &replicaset, &deployment).unwrap();
        assert_eq!(owner.uid, "deploy-1");
        assert_eq!(owner.replicas, 3);

        let replaced_rs = json!({"metadata": {"name": "web-rs", "uid": "rs-2", "ownerReferences": [
            {"kind": "Deployment", "name": "web", "uid": "deploy-1", "controller": true}
        ]}});
        assert!(deployment_from_chain(&pod, &replaced_rs, &deployment).is_err());
        let replaced_deploy =
            json!({"metadata": {"name": "web", "uid": "deploy-2"}, "spec": {"replicas": 3}});
        assert!(deployment_from_chain(&pod, &replicaset, &replaced_deploy).is_err());

        let set_pod = json!({"metadata": {"name": "db-0", "ownerReferences": [
            {"kind": "StatefulSet", "name": "db", "uid": "sts-1", "controller": true}
        ]}});
        let set = json!({"metadata": {"name": "db", "uid": "sts-1"}, "spec": {"replicas": 2}});
        assert_eq!(statefulset_from_pod(&set_pod, &set).unwrap().uid, "sts-1");
        let other = json!({"metadata": {"name": "db", "uid": "sts-2"}, "spec": {"replicas": 2}});
        assert!(statefulset_from_pod(&set_pod, &other).is_err());
    }

    #[test]
    fn rollback_stays_limited_to_successful_pauses() {
        let web = Owner {
            kind: "Deployment",
            name: "web".into(),
            uid: "deploy-1".into(),
            replicas: 3,
        };
        let api = Owner {
            kind: "Deployment",
            name: "api".into(),
            uid: "deploy-2".into(),
            replicas: 2,
        };
        let already_zero = json!({"metadata": {"uid": "deploy-1"}, "spec": {"replicas": 0}});
        assert!(scale_change(&web, &already_zero, true).is_err());
        let mut paused = Vec::new();
        let running = json!({"metadata": {"uid": "deploy-2"}, "spec": {"replicas": 2}});
        if scale_change(&api, &running, true).unwrap().is_some() {
            paused.push(api.clone());
        }
        assert_eq!(
            paused
                .iter()
                .map(|owner| owner.uid.as_str())
                .collect::<Vec<_>>(),
            vec!["deploy-2"]
        );
        assert!(paused.iter().all(|owner| owner.uid != web.uid));
    }

    #[test]
    fn released_cutover_keeps_the_original_claim() {
        let pv = json!({
            "metadata": {"uid": "pv-1"},
            "spec": {
                "persistentVolumeReclaimPolicy": "Retain",
                "claimRef": {"namespace": "default", "name": "data", "uid": "claim-1"}
            },
            "status": {"phase": "Released"}
        });
        assert!(released_for_original_claim(
            &pv, "pv-1", "default", "data", "claim-1"
        ));
        let mut other = pv.clone();
        other["spec"]["claimRef"]["uid"] = json!("claim-2");
        assert!(!released_for_original_claim(
            &other, "pv-1", "default", "data", "claim-1"
        ));
        other = pv.clone();
        other["spec"]["claimRef"]["name"] = json!("other");
        assert!(!released_for_original_claim(
            &other, "pv-1", "default", "data", "claim-1"
        ));
        other = pv.clone();
        other["spec"]["claimRef"]["namespace"] = json!("other");
        assert!(!released_for_original_claim(
            &other, "pv-1", "default", "data", "claim-1"
        ));
        other = pv.clone();
        other["status"]["phase"] = json!("Bound");
        assert!(!released_for_original_claim(
            &other, "pv-1", "default", "data", "claim-1"
        ));
        assert!(original_claim_held(
            &other, "pv-1", "default", "data", "claim-1"
        ));
    }

    #[test]
    fn the_volume_dir_is_the_crun_runtime_volume() {
        assert_eq!(
            volume_dir(std::path::Path::new("/var/lib/litek8s/node-agent"), "pvc-1"),
            "/var/lib/litek8s/node-agent/crun/volumes/litek8s-pv-pvc-1"
        );
        assert!(measure_script("/a b").contains("'/a b'"));
    }
}
