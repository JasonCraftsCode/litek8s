//! `litek8s volume move`: a managed local-path volume to another node.
//!
//! A bundled local-path PersistentVolume stores its bytes in the crun runtime
//! directory (`<node dir>/crun/volumes/litek8s-pv-<pv>`). Its node affinity
//! pins the pods that use it there. Moving it: stop those pods (`--scale`
//! scales their StatefulSet or Deployment to 0 and back), copy that directory
//! over SSH (the `cluster.litek8s.dev/ssh` annotation `litek8s cluster apply`
//! puts on each Node), check both copies hold the same files and bytes, and
//! re-create the PV (same name, same claim) with the new node in its affinity.
//!
//! A declared `hostPath` or any other local path is mounted from that path,
//! not from the runtime directory. Copying the runtime directory would leave
//! the real bytes behind. Those moves, backing selection, and the ordinary
//! local claim's protection finalizer belong to Piece 2's local volume
//! controller at integration. This command refuses them.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use hyper::Method;
use serde_json::{Value, json};

use crate::kube::controllers::util::is_terminal;
use crate::kube::controllers::{scheduler, util};
use crate::remote::{Ssh, sh_quote};
use crate::ui::client::{Endpoint, enc};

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
    let terms = pv
        .pointer("/spec/nodeAffinity/required/nodeSelectorTerms")?
        .as_array()?;
    let [term] = terms.as_slice() else {
        return None;
    };
    let exprs = term["matchExpressions"].as_array()?;
    let [e] = exprs.as_slice() else { return None };
    let values = e["values"].as_array()?;
    match (e["operator"].as_str(), values.as_slice()) {
        (Some("In"), [v]) => v.as_str().map(str::to_string),
        _ => None,
    }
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

/// Verify that `pvc` and `pv` are actively bound to each other by UID.
pub(crate) fn verify_bound<'a>(
    pvc: &'a Value,
    pv: &'a Value,
    ns: &str,
    claim: &str,
    pv_name: &str,
) -> Result<(&'a str, &'a str)> {
    if s(pvc, "/metadata/namespace") != ns || s(pvc, "/metadata/name") != claim {
        bail!("claim {ns}/{claim} metadata does not match the requested claim");
    }
    if util::is_deleting(pvc) || util::is_deleting(pv) {
        bail!("claim {ns}/{claim} or volume {pv_name} is being deleted");
    }
    if s(pv, "/metadata/name") != pv_name
        || s(pv, "/status/phase") != "Bound"
        || !util::claim_bound_to_volume(pvc, pv)
    {
        bail!("claim {ns}/{claim} is not actively bound to {pv_name}");
    }
    let claim_uid = s(pvc, "/metadata/uid");
    let pv_uid = s(pv, "/metadata/uid");
    if claim_uid.is_empty() || pv_uid.is_empty() {
        bail!("claim {ns}/{claim} or volume {pv_name} is missing a UID");
    }
    Ok((claim_uid, pv_uid))
}

/// Resolve the single cluster Node selected by `pv`'s node affinity.
pub(crate) fn resolve_source_node<'a>(pv: &Value, nodes: &'a [Value]) -> Result<&'a Value> {
    let pv_name = s(pv, "/metadata/name");
    if scheduler::volume_node_selector(pv).is_none() {
        bail!("{pv_name}: its node affinity does not pin it to one node");
    }
    let matched: Vec<&Value> = nodes
        .iter()
        .filter(|node| scheduler::volume_fits_node(pv, node))
        .collect();
    match matched.as_slice() {
        [node] => Ok(*node),
        [] => bail!("{pv_name}: its node affinity matches no node"),
        many => {
            let names: Vec<&str> = many.iter().map(|n| s(n, "/metadata/name")).collect();
            bail!(
                "{pv_name}: its node affinity matches multiple nodes ({})",
                names.join(", ")
            );
        }
    }
}

/// The volume whose bytes live in the crun runtime directory this command copies.
///
/// Piece 2 selects declared-path backing and moves those volumes. A hostPath,
/// or a local path other than the bundled `/var/lib/litek8s/volumes/<pv>`
/// marker, is not that directory: the agent mounts the declared path and the
/// copy here would leave it on the source node. This check is the managed
/// subset (`bundled_volume_node`: local-path provisioner, generated path, and
/// one hostname affinity). At integration, use Piece 2's managed-node check
/// so a generated path without the provisioner annotation can still move, and
/// a volume marked as a declared path cannot.
pub(crate) fn require_managed_move(pv: &Value) -> Result<()> {
    let name = s(pv, "/metadata/name");
    if pv.pointer("/spec/hostPath").is_some_and(Value::is_object) {
        bail!("{name} declares hostPath. volume move copies only the bundled runtime directory and would leave that path behind");
    }
    if scheduler::bundled_volume_node(pv).is_none() {
        bail!("{name} is not a managed local-path volume. volume move copies only the bundled runtime directory");
    }
    Ok(())
}

/// Build the replacement PV manifest for `to_node` and verify that its node
/// affinity uniquely selects `to_node` among `nodes`.
pub(crate) fn moved_pv_for_destination(
    pv: &Value,
    to_node: &Value,
    nodes: &[Value],
) -> Result<Value> {
    require_managed_move(pv)?;
    let to_name = s(to_node, "/metadata/name");
    if to_name.is_empty() || util::is_deleting(to_node) {
        bail!("destination node {to_name:?} is unavailable");
    }
    let selector_value = if scheduler::bundled_volume_node(pv).is_some() {
        to_name.to_string()
    } else {
        let key = pv
            .pointer("/spec/nodeAffinity/required/nodeSelectorTerms/0/matchExpressions/0/key")
            .and_then(Value::as_str)
            .unwrap_or("kubernetes.io/hostname");
        util::labels_of(to_node)
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .with_context(|| {
                format!("destination node {to_name} has no {key:?} label for volume affinity")
            })?
    };
    let candidate = moved_pv(pv, &selector_value);
    let selected = resolve_source_node(&candidate, nodes).with_context(|| {
        format!("proposed affinity for destination node {to_name} is not unique")
    })?;
    if s(selected, "/metadata/name") != to_name {
        bail!(
            "proposed affinity selected node {} instead of destination {to_name}",
            s(selected, "/metadata/name")
        );
    }
    Ok(candidate)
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
        ],
    );
    json!({"apiVersion": "v1", "kind": "PersistentVolumeClaim", "metadata": meta, "spec": spec})
}

/// Pods with a volume from `claim`, including finished Pods assigned to a node.
pub fn pods_using<'a>(pods: &'a [Value], claim: &str) -> Vec<&'a Value> {
    pods.iter()
        .filter(|p| !is_terminal(p) || !s(p, "/spec/nodeName").is_empty())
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
        "test -d {d} || {{ echo missing; exit 0; }}; echo \"$(find {d} | wc -l) $(du -sb {d} | cut -f1)\""
    )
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
    let d = sh_quote(dir);
    let mut src = tokio::process::Command::new("ssh")
        .args(from.args(true))
        .arg(format!("tar -C {d} --numeric-owner -cf - ."))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .context("starting ssh to the old node")?;
    let out: Stdio = src.stdout.take().context("no tar output")?.try_into()?;
    let dst = tokio::process::Command::new("ssh")
        .args(to.args(true))
        .arg(format!("mkdir -p {d} && tar -C {d} --numeric-owner -xpf -"))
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

fn gone(e: &anyhow::Error) -> bool {
    let m = format!("{e:#}").to_ascii_lowercase();
    m.contains("not found") || m.contains("404")
}

async fn wait_gone(ep: &Endpoint, path: &str, what: &str) -> Result<()> {
    let start = Instant::now();
    loop {
        match ep.json(Method::GET, path, None).await {
            Err(e) if gone(&e) => return Ok(()),
            Err(e) => return Err(e),
            Ok(_) if start.elapsed() > Duration::from_secs(120) => {
                bail!("{what} is still there after 2 minutes")
            }
            Ok(_) => tokio::time::sleep(Duration::from_secs(1)).await,
        }
    }
}

async fn list_nodes(ep: &Endpoint) -> Result<Vec<Value>> {
    let v = ep.json(Method::GET, "/api/v1/nodes", None).await?;
    Ok(v["items"].as_array().cloned().unwrap_or_default())
}

async fn list_pods(ep: &Endpoint, ns: &str) -> Result<Vec<Value>> {
    let v = ep
        .json(
            Method::GET,
            &format!("/api/v1/namespaces/{}/pods", enc(ns)),
            None,
        )
        .await?;
    Ok(v["items"].as_array().cloned().unwrap_or_default())
}

/// The StatefulSets and Deployments behind `pods` (a ReplicaSet's owner).
async fn owners_of(ep: &Endpoint, ns: &str, pods: &[&Value]) -> Result<Vec<Owner>> {
    let mut out: Vec<Owner> = Vec::new();
    for p in pods {
        let pname = s(p, "/metadata/name");
        let Some(o) = p.pointer("/metadata/ownerReferences/0") else {
            bail!("pod {pname} has no owner: stop it yourself, then run again without --scale");
        };
        let (kind, name) = match s(o, "/kind") {
            "StatefulSet" => ("StatefulSet", s(o, "/name").to_string()),
            "ReplicaSet" => {
                let rs = ep
                    .json(
                        Method::GET,
                        &format!(
                            "/apis/apps/v1/namespaces/{}/replicasets/{}",
                            enc(ns),
                            enc(s(o, "/name"))
                        ),
                        None,
                    )
                    .await?;
                match rs.pointer("/metadata/ownerReferences/0") {
                    Some(d) if s(d, "/kind") == "Deployment" => {
                        ("Deployment", s(d, "/name").to_string())
                    }
                    _ => bail!("pod {pname}: its ReplicaSet has no Deployment; stop it yourself"),
                }
            }
            k => bail!(
                "pod {pname} belongs to a {k}: stop it yourself, then run again without --scale"
            ),
        };
        if out.iter().any(|x| x.kind == kind && x.name == name) {
            continue;
        }
        let mut owner = Owner {
            kind,
            name,
            replicas: 0,
        };
        let obj = ep.json(Method::GET, &owner.path(ns), None).await?;
        owner.replicas = obj
            .pointer("/spec/replicas")
            .and_then(Value::as_i64)
            .unwrap_or(1);
        out.push(owner);
    }
    Ok(out)
}

async fn scale(ep: &Endpoint, ns: &str, owners: &[Owner], to_zero: bool) -> Result<()> {
    for o in owners {
        let replicas = if to_zero { 0 } else { o.replicas };
        ep.json_typed(
            Method::PATCH,
            &o.path(ns),
            "application/merge-patch+json",
            Some(&json!({"spec": {"replicas": replicas}})),
        )
        .await
        .with_context(|| format!("scaling {} {} to {replicas}", o.kind, o.name))?;
        println!("  {} {} → {replicas}", o.kind, o.name);
    }
    Ok(())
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
    use std::io::Write;
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

pub async fn run(args: MoveArgs) -> Result<()> {
    let (ns, claim) = parse_claim(&args.claim, &args.namespace)?;
    let ep = crate::obs::cli::endpoint(args.context.as_deref())?;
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
    let (claim_uid, pv_uid) = verify_bound(&pvc, &pv, ns, claim, &pv_name)?;
    let (claim_uid, pv_uid) = (claim_uid.to_string(), pv_uid.to_string());
    require_managed_move(&pv)?;
    let nodes = list_nodes(&ep).await?;
    let from_node = resolve_source_node(&pv, &nodes)?.clone();
    let from = s(&from_node, "/metadata/name").to_string();
    if from == args.to {
        bail!("{ns}/{claim} is already on {from}");
    }
    let to_node = nodes
        .iter()
        .find(|n| s(n, "/metadata/name") == args.to)
        .cloned()
        .with_context(|| format!("node {}", args.to))?;
    let to_uid = s(&to_node, "/metadata/uid").to_string();
    let _ = moved_pv_for_destination(&pv, &to_node, &nodes)?;
    let (from_ssh, to_ssh) = (node_ssh(&from_node)?, node_ssh(&to_node)?);
    let dir = volume_dir(&args.node_dir, &pv_name);

    let before = ssh_output(&from_ssh, &measure_script(&dir)).await?;
    if before == "missing" {
        bail!("{dir} is not on {from} (another --node-dir, or a node runtime other than crun?)");
    }
    let target = ssh_output(
        &to_ssh,
        &format!(
            "test -e {d} && ls -A {d} | head -1; true",
            d = sh_quote(&dir)
        ),
    )
    .await?;
    if !target.is_empty() {
        bail!(
            "{dir} already exists on {} and is not empty: remove it first",
            args.to
        );
    }

    let pods = list_pods(&ep, ns).await?;
    let using = pods_using(&pods, claim);
    let finished: Vec<&str> = using
        .iter()
        .filter(|pod| is_terminal(pod))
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

    scale(&ep, ns, &owners, true).await?;
    let moved = async {
        wait_no_pods(&ep, ns, claim).await?;
        copy(&from_ssh, &to_ssh, &dir).await?;
        let after = ssh_output(&to_ssh, &measure_script(&dir)).await?;
        let source = ssh_output(&from_ssh, &measure_script(&dir)).await?;
        if after != source {
            bail!("the copy on {} ({after}) differs from the original ({source}); nothing else changed", args.to);
        }
        let pods = list_pods(&ep, ns).await?;
        if !pods_using(&pods, claim).is_empty() {
            bail!("pods began using {ns}/{claim} while the data was being copied");
        }
        println!("  copied and checked: {after} (files bytes)");
        let current_pvc = ep.json(Method::GET, &pvc_path, None).await?;
        let current_pv = ep.json(Method::GET, &pv_path, None).await?;
        if verify_bound(&current_pvc, &current_pv, ns, claim, &pv_name)?
            != (claim_uid.as_str(), pv_uid.as_str())
        {
            bail!("claim {ns}/{claim} or volume {pv_name} changed during the copy");
        }
        let current_nodes = list_nodes(&ep).await?;
        require_managed_move(&current_pv).context("the volume stopped being a managed local-path volume during the copy")?;
        if s(resolve_source_node(&current_pv, &current_nodes)?, "/metadata/name") != from {
            bail!("source node affinity for {pv_name} changed during the copy");
        }
        let current_to_node = current_nodes
            .iter()
            .find(|n| s(n, "/metadata/name") == args.to && s(n, "/metadata/uid") == to_uid)
            .with_context(|| format!("destination node {} changed during the copy", args.to))?;
        let new_pv = moved_pv_for_destination(&current_pv, current_to_node, &current_nodes)?;
        let new_pvc = moved_pvc(&current_pvc, &pv_name);
        anyhow::Ok((current_pvc, current_pv, new_pv, new_pvc))
    }
    .await;
    let (current_pvc, current_pv, new_pv, new_pvc) = match moved {
        Ok(state) => state,
        Err(e) => {
            let _ = scale(&ep, ns, &owners, false).await;
            return Err(e);
        }
    };

    // Keep the original manifests where a person can find them if the swap stops halfway.
    let saved = std::env::temp_dir().join(format!("litek8s-volume-move-{pv_name}.json"));
    std::fs::write(
        &saved,
        serde_json::to_vec_pretty(&json!({"pv": current_pv, "pvc": current_pvc}))?,
    )?;
    // Retain: deleting the PV object must not take the old copy with it.
    let retained = ep
        .json_typed(
            Method::PATCH,
            &pv_path,
            "application/merge-patch+json",
            Some(&json!({
                "metadata": {"resourceVersion": s(&current_pv, "/metadata/resourceVersion")},
                "spec": {"persistentVolumeReclaimPolicy": "Retain"},
            })),
        )
        .await?;
    if s(&retained, "/metadata/uid") != pv_uid
        || s(&retained, "/spec/persistentVolumeReclaimPolicy") != "Retain"
        || s(&retained, "/spec/claimRef/uid") != claim_uid
        || s(&retained, "/spec/claimRef/name") != claim
        || s(&retained, "/spec/claimRef/namespace") != ns
    {
        bail!("could not confirm {pv_name} is still bound to {ns}/{claim}");
    }
    ep.json(
        Method::DELETE,
        &pvc_path,
        Some(&json!({"preconditions": {
            "uid": claim_uid,
            "resourceVersion": s(&current_pvc, "/metadata/resourceVersion"),
        }})),
    )
    .await?;
    wait_gone(&ep, &pvc_path, "the claim").await?;
    let released_pv = ep.json(Method::GET, &pv_path, None).await?;
    if s(&released_pv, "/metadata/uid") != pv_uid
        || s(&released_pv, "/spec/persistentVolumeReclaimPolicy") != "Retain"
        || s(&released_pv, "/spec/claimRef/uid") != claim_uid
        || s(&released_pv, "/spec/claimRef/name") != claim
        || s(&released_pv, "/spec/claimRef/namespace") != ns
        || util::is_deleting(&released_pv)
    {
        bail!("volume {pv_name} changed before deletion");
    }
    ep.json(
        Method::DELETE,
        &pv_path,
        Some(&json!({"preconditions": {
            "uid": pv_uid,
            "resourceVersion": s(&released_pv, "/metadata/resourceVersion"),
        }})),
    )
    .await?;
    wait_gone(&ep, &pv_path, "the volume").await?;
    ep.json(Method::POST, "/api/v1/persistentvolumes", Some(&new_pv))
        .await
        .with_context(|| {
            format!(
                "re-creating {pv_name} (the original is in {})",
                saved.display()
            )
        })?;
    ep.json(
        Method::POST,
        &format!("/api/v1/namespaces/{}/persistentvolumeclaims", enc(ns)),
        Some(&new_pvc),
    )
    .await
    .with_context(|| {
        format!(
            "re-creating {ns}/{claim} (the original is in {})",
            saved.display()
        )
    })?;
    println!("  {pv_name} now on {}", args.to);

    scale(&ep, ns, &owners, false).await?;
    if args.delete_source {
        ssh_output(
            &from_ssh,
            &format!("rm -rf {d} {d}.labels", d = sh_quote(&dir)),
        )
        .await?;
        println!("  removed the old copy on {from}");
    } else {
        let left = ssh_output(
            &from_ssh,
            &format!("test -d {} && echo kept || true", sh_quote(&dir)),
        )
        .await?;
        if left == "kept" {
            println!(
                "  the old copy stays on {from} at {dir}: remove it once the workload looks right"
            );
        } else {
            println!(
                "  {from} removed its old copy with the PV (litek8s before 0.2.19 ignores Retain there)"
            );
        }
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
                "annotations": {"pv.kubernetes.io/bind-completed": "yes", "keep": "me", "volume.kubernetes.io/selected-node": "n1"}},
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
    fn live_and_assigned_finished_pods_with_the_claim_count() {
        let pod = |name: &str, claim: &str, phase: &str| {
            json!({"metadata": {"name": name}, "status": {"phase": phase},
                "spec": {"volumes": [{"name": "d", "persistentVolumeClaim": {"claimName": claim}}]}})
        };
        let mut finished = pod("d", "data-0", "Succeeded");
        finished["spec"]["nodeName"] = json!("n1");
        let pods = vec![
            pod("a", "data-0", "Running"),
            pod("b", "data-1", "Running"),
            pod("c", "data-0", "Succeeded"),
            finished,
        ];
        let names: Vec<&str> = pods_using(&pods, "data-0")
            .iter()
            .map(|p| s(p, "/metadata/name"))
            .collect();
        assert_eq!(names, ["a", "d"]);
    }

    #[test]
    fn the_volume_dir_is_the_crun_runtime_volume() {
        assert_eq!(
            volume_dir(std::path::Path::new("/var/lib/litek8s/node-agent"), "pvc-1"),
            "/var/lib/litek8s/node-agent/crun/volumes/litek8s-pv-pvc-1"
        );
        assert!(measure_script("/a b").contains("'/a b'"));
    }

    #[test]
    fn verify_bound_rejects_lost_or_mismatched_claim_uid() {
        let bound_pv = pv();
        let bound_pvc = json!({
            "metadata": {
                "name": "data-0", "namespace": "db", "uid": "c",
                "annotations": {"pv.kubernetes.io/bind-completed": "yes"}
            },
            "spec": {"volumeName": "pvc-1"},
            "status": {"phase": "Bound"}
        });
        assert_eq!(
            verify_bound(&bound_pvc, &bound_pv, "db", "data-0", "pvc-1").unwrap(),
            ("c", "u")
        );

        let mut lost = bound_pvc.clone();
        lost["status"]["phase"] = json!("Lost");
        assert!(verify_bound(&lost, &bound_pv, "db", "data-0", "pvc-1").is_err());

        let mut other_uid = bound_pv.clone();
        other_uid["spec"]["claimRef"]["uid"] = json!("other-claim-uid");
        assert!(verify_bound(&bound_pvc, &other_uid, "db", "data-0", "pvc-1").is_err());
    }

    #[test]
    fn move_keeps_managed_backing_and_refuses_a_declared_path() {
        let node_a = json!({
            "metadata": {"name": "n1", "uid": "na", "labels": {"kubernetes.io/hostname": "n1"}}
        });
        let node_b = json!({
            "metadata": {"name": "n2", "uid": "nb", "labels": {"kubernetes.io/hostname": "worker-b"}}
        });
        let nodes = vec![node_a, node_b.clone()];
        let managed = pv();
        assert!(require_managed_move(&managed).is_ok());
        let moved = moved_pv_for_destination(&managed, &node_b, &nodes).unwrap();
        assert_eq!(pv_node(&moved).as_deref(), Some("n2"));
        assert_eq!(s(resolve_source_node(&moved, &nodes).unwrap(), "/metadata/name"), "n2");
        assert_eq!(moved["spec"]["local"]["path"], "/var/lib/litek8s/volumes/pvc-1");

        let mut host_path = pv();
        host_path["spec"]["hostPath"] = json!({"path": "/data/actual"});
        let host_path_error = require_managed_move(&host_path).unwrap_err().to_string();
        assert!(host_path_error.contains("hostPath"), "{host_path_error}");
        assert!(moved_pv_for_destination(&host_path, &node_b, &nodes).is_err());

        let mut declared = pv();
        declared["spec"]["local"]["path"] = json!("/data/actual");
        let declared_error = require_managed_move(&declared).unwrap_err().to_string();
        assert!(declared_error.contains("not a managed"), "{declared_error}");
        assert!(moved_pv_for_destination(&declared, &node_b, &nodes).is_err());
    }
}
