//! Pod Security admission, and the `untrusted` isolation of a namespace.
//!
//! A Namespace's `pod-security.kubernetes.io/enforce` label (`privileged`,
//! `baseline`, `restricted`) is enforced on its pods as upstream's built-in
//! admission does: the checks of the Pod Security Standards, with upstream's
//! messages. The warn and audit modes use the same policy checks.
//!
//! `litek8s.dev/isolation: untrusted` on a Namespace declares that its pods
//! run code nobody vouches for. The pod's author then has nothing to
//! remember: [`harden`] fills in what `restricted` asks for (and no
//! ServiceAccount token, no service links, resource limits, a PID limit),
//! the result must pass `restricted`, and the pod carries
//! [`ISOLATION`]`: untrusted` for the node agent (PID limit) and the network
//! rules (`crate::kube::netpol`). Everything here is pure.

use serde_json::{Map, Value, json};

/// The Namespace label and, on its pods, the annotation the server sets.
pub const ISOLATION: &str = "litek8s.dev/isolation";
pub const UNTRUSTED: &str = "untrusted";
/// Processes and threads a container may have: an annotation of the
/// Namespace (its pods' default) and of the pod (what the agent applies).
pub const PIDS_LIMIT: &str = "litek8s.dev/pids-limit";
pub const DEFAULT_PIDS_LIMIT: i64 = 256;
const ENFORCE: &str = "pod-security.kubernetes.io/enforce";
const WARN: &str = "pod-security.kubernetes.io/warn";
const AUDIT: &str = "pod-security.kubernetes.io/audit";
const LATEST: u8 = 37;
const APPARMOR_PREFIX: &str = "container.apparmor.security.beta.kubernetes.io/";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Policy {
    level: Level,
    minor: u8,
    latest: bool,
}

impl Policy {
    pub(super) fn check(self, pod: &Value) -> Option<String> {
        let failed = violations_at(self.level, self.minor, pod);
        if failed.is_empty() {
            return None;
        }
        let version = if self.latest { "latest".to_owned() } else { format!("v1.{}", self.minor) };
        Some(format!("violates PodSecurity \"{}:{version}\": {}", self.level.as_str(), failed.join(", ")))
    }
}

fn minor(version: &str) -> Option<u8> {
    if version == "latest" {
        return Some(LATEST);
    }
    version.strip_prefix("v1.")?.parse::<u8>().ok()
}

fn policy(namespace: Option<&Value>, label_key: &str, default: Level) -> Policy {
    let level = label(namespace, label_key).and_then(Level::parse).unwrap_or(default);
    let version_key = format!("{label_key}-version");
    let version = label(namespace, &version_key).unwrap_or("latest");
    Policy { level, minor: minor(version).unwrap_or(LATEST).min(LATEST), latest: version == "latest" }
}

pub(super) fn enforcement(namespace: Option<&Value>, baseline: bool) -> Policy {
    if untrusted(namespace) {
        return Policy { level: Level::Restricted, minor: LATEST, latest: true };
    }
    policy(namespace, ENFORCE, if baseline { Level::Baseline } else { Level::Privileged })
}

pub(super) fn observe(namespace: Option<&Value>, pod: &Value) {
    if let Some(message) = policy(namespace, WARN, Level::Privileged).check(pod) {
        super::server::add_warning(message);
    }
    if let Some(message) = policy(namespace, AUDIT, Level::Privileged).check(pod) {
        super::server::add_audit_annotation("pod-security.kubernetes.io/audit-violations", message);
    }
}

pub(crate) const NODE_GUARD: &str = "litek8s.dev/workload-guard-ready";

pub(crate) fn node_has_guard(node: &Value) -> bool {
    node.pointer("/metadata/annotations/litek8s.dev~1workload-guard-ready").and_then(Value::as_str) == Some("true")
}

pub(crate) fn requires_guard(pod: &Value) -> bool {
    pod.pointer("/metadata/annotations/litek8s.dev~1isolation").and_then(Value::as_str) == Some(UNTRUSTED)
}


/// What a container of an untrusted namespace gets when neither it nor a
/// LimitRange says.
const DEFAULT_LIMITS: [(&str, &str); 2] = [("cpu", "1"), ("memory", "512Mi")];
const DEFAULT_REQUESTS: [(&str, &str); 2] = [("cpu", "50m"), ("memory", "64Mi")];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Privileged,
    Baseline,
    Restricted,
}

impl Level {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "privileged" => Some(Self::Privileged),
            "baseline" => Some(Self::Baseline),
            "restricted" => Some(Self::Restricted),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Privileged => "privileged",
            Self::Baseline => "baseline",
            Self::Restricted => "restricted",
        }
    }
}

fn label<'a>(namespace: Option<&'a Value>, key: &str) -> Option<&'a str> {
    namespace?.get("metadata")?.get("labels")?.get(key)?.as_str()
}

/// Whether the Namespace is declared untrusted.
pub fn untrusted(namespace: Option<&Value>) -> bool {
    matches!(label(namespace, ISOLATION), Some(UNTRUSTED | super::isolation::ISOLATED))
}

/// The level enforced on the Namespace's pods: its label, and at least
/// `restricted` when it is untrusted.
pub fn enforced(namespace: Option<&Value>) -> Level {
    if untrusted(namespace) {
        return Level::Restricted;
    }
    label(namespace, ENFORCE).and_then(Level::parse).unwrap_or(Level::Privileged)
}

/// The PID limit of an untrusted namespace's containers.
pub fn pids_limit(namespace: Option<&Value>) -> i64 {
    namespace
        .and_then(|n| n.pointer("/metadata/annotations"))
        .and_then(|a| a.get(PIDS_LIMIT))
        .and_then(Value::as_str)
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_PIDS_LIMIT)
}

/// A label value an invalid Namespace would carry: `None` when fine.
pub fn invalid_namespace_label(namespace: &Value) -> Option<String> {
    for key in [ENFORCE, WARN, AUDIT] {
        if let Some(v) = label(Some(namespace), key).filter(|v| Level::parse(v).is_none()) {
            return Some(format!("metadata.labels[{key}]: Invalid value: \"{v}\": must be one of privileged, baseline, restricted"));
        }
        let version_key = format!("{key}-version");
        if let Some(value) = label(Some(namespace), &version_key).filter(|value| minor(value).is_none()) {
            return Some(format!("metadata.labels[{version_key}]: Invalid value: \"{value}\": must be latest or v1.<minor>"));
        }
    }
    label(Some(namespace), ISOLATION).filter(|v| !matches!(*v, UNTRUSTED | "trusted" | super::isolation::ISOLATED)).map(|v| format!("metadata.labels[{ISOLATION}]: Invalid value: \"{v}\": must be trusted, {UNTRUSTED} or isolated"))
}

fn entry<'a>(map: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let v = map.entry(key.to_string()).or_insert_with(|| json!({}));
    if !v.is_object() {
        *v = json!({});
    }
    v.as_object_mut().unwrap()
}

fn harden_container(c: &mut Value) {
    let Some(c) = c.as_object_mut() else { return };
    let sc = entry(c, "securityContext");
    sc.entry("allowPrivilegeEscalation").or_insert(json!(false));
    let caps = entry(sc, "capabilities");
    if !caps.get("drop").is_some_and(|d| d.as_array().is_some_and(|d| !d.is_empty())) {
        caps.insert("drop".into(), json!(["ALL"]));
    }
}

fn apparmor_profile(annotation: &str) -> Option<Value> {
    match annotation {
        "runtime/default" => Some(json!({"type": "RuntimeDefault"})),
        "unconfined" => Some(json!({"type": "Unconfined"})),
        "" => Some(Value::Null),
        _ => {
            let name = annotation.strip_prefix("localhost/")?;
            // The upstream Localhost field is limited to PATH_MAX - 1 bytes.
            (!name.is_empty() && name.trim() == name && name.len() <= 4095)
                .then(|| json!({"type": "Localhost", "localhostProfile": name}))
        }
    }
}

/// Mirror the Pod create strategy after mutation. Persist the profile in
/// the immutable spec so later annotation edits cannot change confinement.
pub(super) fn apply_apparmor_annotations(pod: &mut Value) -> Result<(), String> {
    let Some(annotations) = pod.pointer("/metadata/annotations").and_then(Value::as_object) else { return Ok(()) };
    let mut profiles: Map<String, Value> = annotations.iter()
        .filter_map(|(key, value)| Some((key.strip_prefix(APPARMOR_PREFIX)?.to_owned(), value.clone())))
        .collect();
    if profiles.is_empty() || pod.pointer("/spec/os/name").is_some_and(|os| os == "windows") {
        return Ok(());
    }
    let inherited = pod.pointer("/spec/securityContext/appArmorProfile").cloned().unwrap_or_default();
    for field in ["initContainers", "containers", "ephemeralContainers"] {
        let containers = pod.get_mut("spec").and_then(|spec| spec.get_mut(field)).and_then(Value::as_array_mut);
        for (index, container) in containers.into_iter().flatten().enumerate() {
            let Some(name) = container["name"].as_str() else { continue };
            let Some(annotation) = profiles.remove(name) else { continue };
            let profile = annotation.as_str().and_then(apparmor_profile)
                .ok_or_else(|| format!("metadata.annotations[{APPARMOR_PREFIX}{name}]: Invalid value: invalid AppArmor profile"))?;
            let security = &container["securityContext"];
            if !security.is_null() && !security.is_object() {
                return Err(format!("spec.{field}[{index}].securityContext: Invalid value: must be an object"));
            }
            let explicit = &container["securityContext"]["appArmorProfile"];
            if !explicit.is_null() || profile.is_null() {
                let effective = if explicit.is_null() { &inherited } else { explicit };
                if effective != &profile {
                    return Err(format!("spec.{field}[{index}].securityContext.appArmorProfile: Forbidden: AppArmor annotation and field must match"));
                }
            } else if profile != inherited {
                container["securityContext"]["appArmorProfile"] = profile;
            }
        }
    }
    if let Some(name) = profiles.keys().next() {
        return Err(format!("metadata.annotations[{APPARMOR_PREFIX}{name}]: Invalid value: container not found"));
    }
    Ok(())
}

/// A new pod of an untrusted namespace, before the API server's own
/// defaults: what its author left unsaid becomes the safe choice. What they
/// said and is unsafe stays, for [`violations`] to refuse.
pub fn harden(pod: &mut Value, namespace: Option<&Value>) {
    let limit = pids_limit(namespace);
    let Some(root) = pod.as_object_mut() else { return };
    let annotations = entry(entry(root, "metadata"), "annotations");
    annotations.insert(ISOLATION.into(), json!(UNTRUSTED));
    annotations.insert(PIDS_LIMIT.into(), json!(limit.to_string()));
    let spec = entry(root, "spec");
    spec.entry("automountServiceAccountToken").or_insert(json!(false));
    spec.entry("enableServiceLinks").or_insert(json!(false));
    let sc = entry(spec, "securityContext");
    sc.entry("runAsNonRoot").or_insert(json!(true));
    sc.entry("seccompProfile").or_insert(json!({"type": "RuntimeDefault"}));
    sc.entry("appArmorProfile").or_insert(json!({"type": "RuntimeDefault"}));
    for field in ["initContainers", "containers", "ephemeralContainers"] {
        for c in spec.get_mut(field).and_then(Value::as_array_mut).into_iter().flatten() {
            harden_container(c);
        }
    }
}

/// Ephemeral containers added to a pod of an untrusted namespace.
pub fn harden_ephemeral(containers: &mut Value) {
    for c in containers.as_array_mut().into_iter().flatten() {
        harden_container(c);
    }
}

/// Limits and requests for the containers that still have none after the
/// namespace's LimitRanges (untrusted namespaces).
pub fn default_resources(pod: &mut Value) {
    let Some(spec) = pod.get_mut("spec").and_then(Value::as_object_mut) else { return };
    for field in ["initContainers", "containers"] {
        for c in spec.get_mut(field).and_then(Value::as_array_mut).into_iter().flatten() {
            let Some(c) = c.as_object_mut() else { continue };
            let resources = entry(c, "resources");
            let given: Map<String, Value> = resources.get("limits").and_then(Value::as_object).cloned().unwrap_or_default();
            let limits = entry(resources, "limits");
            for (res, value) in DEFAULT_LIMITS {
                limits.entry(res).or_insert(json!(value));
            }
            let requests = entry(resources, "requests");
            for (res, value) in DEFAULT_REQUESTS {
                // As the API server does: a limit the author gave is the request.
                requests.entry(res).or_insert_with(|| given.get(res).cloned().unwrap_or_else(|| json!(value)));
            }
        }
    }
}

/// The annotations the server owns on a pod: an update keeps what the pod
/// was created with.
pub fn keep_annotations(new: &mut Value, old: &Value) {
    let old_annotations = old.pointer("/metadata/annotations");
    let was_untrusted = old_annotations.and_then(|a| a.get(ISOLATION)).and_then(Value::as_str) == Some(UNTRUSTED);
    for key in [ISOLATION, PIDS_LIMIT] {
        let before = old_annotations.and_then(|a| a.get(key)).cloned();
        if !was_untrusted && key == PIDS_LIMIT {
            continue;
        }
        let Some(root) = new.as_object_mut() else { return };
        let annotations = entry(entry(root, "metadata"), "annotations");
        match before {
            Some(v) => {
                annotations.insert(key.into(), v);
            }
            None => {
                annotations.remove(key);
            }
        }
    }
}

const BASELINE_CAPS: &[&str] = &[
    "AUDIT_WRITE",
    "CHOWN",
    "DAC_OVERRIDE",
    "FOWNER",
    "FSETID",
    "KILL",
    "MKNOD",
    "NET_BIND_SERVICE",
    "SETFCAP",
    "SETGID",
    "SETPCAP",
    "SETUID",
    "SYS_CHROOT",
];

const SAFE_SYSCTLS: &[&str] = &[
    "kernel.shm_rmid_forced",
    "net.ipv4.ip_local_port_range",
    "net.ipv4.ip_unprivileged_port_start",
    "net.ipv4.tcp_syncookies",
    "net.ipv4.ping_group_range",
    "net.ipv4.ip_local_reserved_ports",
    "net.ipv4.tcp_keepalive_time",
    "net.ipv4.tcp_fin_timeout",
    "net.ipv4.tcp_keepalive_intvl",
    "net.ipv4.tcp_keepalive_probes",
    "net.ipv4.tcp_rmem",
    "net.ipv4.tcp_wmem",
    "net.ipv4.tcp_slow_start_after_idle",
    "net.ipv4.tcp_notsent_lowat",
];

const RESTRICTED_VOLUMES: &[&str] = &["configMap", "csi", "downwardAPI", "emptyDir", "ephemeral", "image", "persistentVolumeClaim", "projected", "secret"];

const SELINUX_TYPES: &[&str] = &["", "container_t", "container_init_t", "container_kvm_t", "container_engine_t"];

/// `container "a"` / `containers "a", "b"`, as upstream words them.
fn containers_phrase(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
    format!("{} {}", if names.len() == 1 { "container" } else { "containers" }, quoted.join(", "))
}

fn quoted_list(items: &[String]) -> String {
    items.iter().map(|i| format!("\"{i}\"")).collect::<Vec<_>>().join(", ")
}

/// Why `pod` (an object with `metadata` and `spec`) does not meet `level`:
/// one entry per failed check; empty when it does.
pub fn violations(level: Level, pod: &Value) -> Vec<String> {
    violations_at(level, LATEST, pod)
}

fn violations_at(level: Level, minor: u8, pod: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if level == Level::Privileged {
        return out;
    }
    let empty = json!({});
    let spec = pod.get("spec").unwrap_or(&empty);
    let pod_sc = spec.get("securityContext").filter(|s| s.is_object()).unwrap_or(&empty);
    let containers: Vec<&Value> = ["initContainers", "containers", "ephemeralContainers"]
        .iter()
        .flat_map(|f| spec.get(*f).and_then(Value::as_array).into_iter().flatten())
        .collect();
    let name = |c: &Value| c.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
    let sc = |c: &Value| c.get("securityContext").filter(|s| s.is_object()).cloned().unwrap_or_else(|| json!({}));
    // The containers a predicate holds for.
    let failing = |bad: &dyn Fn(&Value, &Value) -> bool| -> Vec<String> { containers.iter().filter(|c| bad(c, &sc(c))).map(|c| name(c)).collect() };

    // These exceptions rely on the runtime honoring the requested isolation.
    // A guarded workload always has to meet the Linux restrictions.
    let windows = minor >= 25 && spec.pointer("/os/name").and_then(Value::as_str) == Some("windows") && !requires_guard(pod);
    let user_namespace = minor >= 35 && spec["hostUsers"] == false && !requires_guard(pod);

    // ---- baseline ----
    let host: Vec<String> = ["hostNetwork", "hostPID", "hostIPC"].iter().filter(|f| spec.get(**f) == Some(&json!(true))).map(|f| format!("{f}=true")).collect();
    if !host.is_empty() {
        out.push(format!("host namespaces ({})", host.join(", ")));
    }
    let privileged = failing(&|_, sc| sc.get("privileged") == Some(&json!(true)));
    if !privileged.is_empty() {
        out.push(format!("privileged ({} must not set securityContext.privileged=true)", containers_phrase(&privileged)));
    }
    let added = |sc: &Value| -> Vec<String> {
        sc.pointer("/capabilities/add").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
    };
    if level == Level::Baseline || minor < 22 {
        for c in &containers {
            let extra: Vec<String> = added(&sc(c)).into_iter().filter(|a| !BASELINE_CAPS.contains(&a.as_str())).collect();
            if !extra.is_empty() {
                out.push(format!("non-default capabilities (container \"{}\" must not include {} in securityContext.capabilities.add)", name(c), quoted_list(&extra)));
            }
        }
    }
    let volumes: Vec<&Value> = spec.get("volumes").and_then(Value::as_array).into_iter().flatten().collect();
    let volume_name = |v: &Value| v.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
    let host_paths: Vec<String> = volumes.iter().filter(|v| v.get("hostPath").is_some_and(|h| !h.is_null())).map(|v| volume_name(v)).collect();
    if !host_paths.is_empty() {
        out.push(format!("hostPath volumes ({} {})", if host_paths.len() == 1 { "volume" } else { "volumes" }, quoted_list(&host_paths)));
    }
    for c in &containers {
        let ports: Vec<String> = c
            .get("ports")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|p| p.get("hostPort").and_then(Value::as_i64))
            .filter(|p| *p != 0)
            .map(|p| p.to_string())
            .collect();
        if !ports.is_empty() {
            out.push(format!("hostPort (container \"{}\" uses hostPort{} {})", name(c), if ports.len() == 1 { "" } else { "s" }, ports.join(", ")));
        }
    }
    if minor >= 34 {
        let hosts = failing(&|c, _| {
            ["/livenessProbe", "/readinessProbe", "/startupProbe", "/lifecycle/postStart", "/lifecycle/preStop"]
                .iter().filter_map(|path| c.pointer(path)).any(|handler| {
                    ["httpGet", "tcpSocket"].iter().any(|kind| handler[*kind]["host"].as_str().is_some_and(|s| !s.is_empty()))
                })
        });
        if !hosts.is_empty() {
            out.push(format!("probe or lifecycle host ({} must not set host)", containers_phrase(&hosts)));
        }
    }
    let unconfined_apparmor = |sc: &Value| sc.pointer("/appArmorProfile/type").and_then(Value::as_str) == Some("Unconfined");
    let apparmor_annotations = pod
        .pointer("/metadata/annotations")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .any(|(k, v)| k.starts_with(APPARMOR_PREFIX) && v.as_str().is_some_and(|v| !v.is_empty() && v != "runtime/default" && !v.starts_with("localhost/")));
    if unconfined_apparmor(pod_sc) || containers.iter().any(|c| unconfined_apparmor(&sc(c))) || apparmor_annotations {
        out.push("forbidden AppArmor profile (pod or containers must not set appArmorProfile.type to \"Unconfined\")".into());
    }
    let selinux_bad = |sc: &Value| {
        let Some(o) = sc.get("seLinuxOptions").filter(|o| o.is_object()) else { return false };
        let s = |f: &str| o.get(f).and_then(Value::as_str).unwrap_or_default();
        (!SELINUX_TYPES.contains(&s("type")) || (s("type") == "container_engine_t" && minor < 31)) || !s("user").is_empty() || !s("role").is_empty()
    };
    if selinux_bad(pod_sc) || containers.iter().any(|c| selinux_bad(&sc(c))) {
        out.push("seLinuxOptions (pod or containers set forbidden securityContext.seLinuxOptions)".into());
    }
    let proc_mount = failing(&|_, sc| sc.get("procMount").and_then(Value::as_str).is_some_and(|p| p != "Default"));
    if !proc_mount.is_empty() && !(level == Level::Baseline && user_namespace) {
        out.push(format!("procMount ({} must not set securityContext.procMount to \"Unmasked\")", containers_phrase(&proc_mount)));
    }
    let seccomp = |sc: &Value| sc.pointer("/seccompProfile/type").and_then(Value::as_str).map(str::to_string);
    let pod_seccomp = seccomp(pod_sc);
    if minor < 19 {
        let annotations = &pod["metadata"]["annotations"];
        let invalid = |v: &Value| v.as_str().is_some_and(|v| {
            !matches!(v, "runtime/default" | "docker/default") && !v.starts_with("localhost/")
        });
        if invalid(&annotations["seccomp.security.alpha.kubernetes.io/pod"])
            || containers.iter().any(|c| invalid(&annotations[format!("container.seccomp.security.alpha.kubernetes.io/{}", name(c))]))
        {
            out.push("seccompProfile (forbidden seccomp annotation)".into());
        }
    } else if level == Level::Baseline {
        let unconfined = failing(&|_, sc| seccomp(sc).as_deref() == Some("Unconfined"));
        if pod_seccomp.as_deref() == Some("Unconfined") || !unconfined.is_empty() {
            let who = if unconfined.is_empty() { "pod".to_string() } else { containers_phrase(&unconfined) };
            out.push(format!("seccompProfile ({who} must not set securityContext.seccompProfile.type to \"Unconfined\")"));
        }
    }
    let sysctls: Vec<String> = pod_sc
        .get("sysctls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| s.get("name").and_then(Value::as_str))
        .filter(|n| {
            let introduced = match *n {
                "net.ipv4.ip_local_reserved_ports" => 27,
                "net.ipv4.tcp_keepalive_time" | "net.ipv4.tcp_fin_timeout" |
                "net.ipv4.tcp_keepalive_intvl" | "net.ipv4.tcp_keepalive_probes" => 29,
                "net.ipv4.tcp_rmem" | "net.ipv4.tcp_wmem" => 32,
                "net.ipv4.tcp_slow_start_after_idle" | "net.ipv4.tcp_notsent_lowat" => 37,
                _ => 0,
            };
            minor < introduced || !SAFE_SYSCTLS.contains(n)
        })
        .map(str::to_string)
        .collect();
    if !sysctls.is_empty() {
        out.push(format!("forbidden sysctls ({})", sysctls.join(", ")));
    }
    let host_process = |sc: &Value| sc.pointer("/windowsOptions/hostProcess") == Some(&json!(true));
    if host_process(pod_sc) || containers.iter().any(|c| host_process(&sc(c))) {
        out.push("hostProcess (pod or containers must not set securityContext.windowsOptions.hostProcess=true)".into());
    }
    if level == Level::Baseline {
        return out;
    }

    // ---- restricted ----
    for v in &volumes {
        let kinds: Vec<&String> = v.as_object().into_iter().flat_map(|m| m.iter()).filter(|(k, val)| *k != "name" && !val.is_null()).map(|(k, _)| k).collect();
        if let Some(kind) = kinds.iter().find(|k| !RESTRICTED_VOLUMES.contains(&k.as_str()) && k.as_str() != "hostPath") {
            out.push(format!("restricted volume types (volume \"{}\" uses restricted volume type \"{kind}\")", volume_name(v)));
        }
    }
    let escalation = failing(&|_, sc| sc.get("allowPrivilegeEscalation") != Some(&json!(false)));
    if minor >= 8 && !windows && !escalation.is_empty() {
        out.push(format!("allowPrivilegeEscalation != false ({} must set securityContext.allowPrivilegeEscalation=false)", containers_phrase(&escalation)));
    }
    if minor >= 22 && !windows {
        let no_drop = failing(&|_, sc| !sc.pointer("/capabilities/drop").and_then(Value::as_array).is_some_and(|d| d.iter().any(|c| c == "ALL")));
        if !no_drop.is_empty() {
            out.push(format!("unrestricted capabilities ({} must set securityContext.capabilities.drop=[\"ALL\"])", containers_phrase(&no_drop)));
        }
        for c in &containers {
            let extra: Vec<String> = added(&sc(c)).into_iter().filter(|a| a != "NET_BIND_SERVICE").collect();
            if !extra.is_empty() {
                out.push(format!("unrestricted capabilities (container \"{}\" must not include {} in securityContext.capabilities.add)", name(c), quoted_list(&extra)));
            }
        }
    }
    if !user_namespace {
        let pod_non_root = pod_sc.get("runAsNonRoot").and_then(Value::as_bool);
        let explicit_root = failing(&|_, sc| sc.get("runAsNonRoot") == Some(&json!(false)));
        let unset_non_root = failing(&|_, sc| sc.get("runAsNonRoot").and_then(Value::as_bool).is_none());
        if pod_non_root == Some(false) {
            out.push("runAsNonRoot != true (pod must not set securityContext.runAsNonRoot=false)".into());
        } else if !explicit_root.is_empty() {
            out.push(format!("runAsNonRoot != true ({} must not set securityContext.runAsNonRoot=false)", containers_phrase(&explicit_root)));
        } else if pod_non_root != Some(true) && !unset_non_root.is_empty() {
            out.push(format!("runAsNonRoot != true (pod or {} must set securityContext.runAsNonRoot=true)", containers_phrase(&unset_non_root)));
        }
        let root_user = failing(&|_, sc| sc.get("runAsUser").and_then(Value::as_i64) == Some(0));
        if minor >= 23 && (pod_sc.get("runAsUser").and_then(Value::as_i64) == Some(0) || !root_user.is_empty()) {
            let who = if root_user.is_empty() { "pod".to_string() } else { containers_phrase(&root_user) };
            out.push(format!("runAsUser=0 ({who} must not set runAsUser=0)"));
        }
    }
    let allowed = |t: Option<&str>| matches!(t, Some("RuntimeDefault" | "Localhost"));
    let bad_seccomp = failing(&|_, sc| match seccomp(sc) {
        Some(t) => !allowed(Some(&t)),
        None => !allowed(pod_seccomp.as_deref()),
    });
    if minor >= 19 && !windows && (!bad_seccomp.is_empty() || (pod_seccomp.is_some() || containers.is_empty()) && !allowed(pod_seccomp.as_deref())) {
        out.push(format!("seccompProfile (pod or {} must set securityContext.seccompProfile.type to \"RuntimeDefault\" or \"Localhost\")", containers_phrase(&bad_seccomp)));
    }
    out
}

/// The admission error of a pod that does not meet `level`.
pub fn message(level: Level, violations: &[String]) -> String {
    format!("violates PodSecurity \"{}:latest\": {}", level.as_str(), violations.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ns(labels: Value) -> Value {
        json!({"metadata": {"name": "runs", "labels": labels}})
    }

    fn bare() -> Value {
        json!({"metadata": {"name": "p"}, "spec": {"containers": [{"name": "c", "image": "busybox"}]}})
    }

    #[test]
    fn apparmor_annotation_overrides_inheritance_but_cannot_replace_an_explicit_profile() {
        let mut pod = bare();
        let key = format!("{APPARMOR_PREFIX}c");
        pod["spec"]["securityContext"]["appArmorProfile"] = json!({"type": "RuntimeDefault"});
        pod["metadata"]["annotations"][&key] = json!("runtime/default");
        apply_apparmor_annotations(&mut pod).unwrap();
        assert!(pod["spec"]["containers"][0].get("securityContext").is_none());

        pod["metadata"]["annotations"][&key] = json!("unconfined");
        apply_apparmor_annotations(&mut pod).unwrap();
        assert_eq!(pod["spec"]["containers"][0]["securityContext"]["appArmorProfile"]["type"], "Unconfined");
        assert!(violations(Level::Baseline, &pod).iter().any(|v| v.contains("AppArmor")));
        apply_apparmor_annotations(&mut pod).unwrap();
        pod["metadata"]["annotations"][&key] = json!("localhost/a");
        assert!(apply_apparmor_annotations(&mut pod).unwrap_err().contains("must match"));
    }

    #[test]
    fn apparmor_annotation_rejects_unknown_containers_and_invalid_profiles() {
        let mut pod = bare();
        let key = format!("{APPARMOR_PREFIX}c");
        for invalid in ["localhost/", "localhost/ padded", "other"] {
            pod["metadata"]["annotations"][&key] = json!(invalid);
            assert!(apply_apparmor_annotations(&mut pod).is_err());
        }
        pod["metadata"]["annotations"] = json!({format!("{APPARMOR_PREFIX}missing"): "localhost/test"});
        assert!(apply_apparmor_annotations(&mut pod).unwrap_err().contains("container not found"));
        pod["spec"]["os"]["name"] = json!("windows");
        apply_apparmor_annotations(&mut pod).unwrap();
    }

    #[test]
    fn policy_versions_cover_host_probes_and_new_safe_sysctls() {
        for field in ["containers", "initContainers", "ephemeralContainers"] {
            for handler in ["/readinessProbe", "/livenessProbe", "/startupProbe", "/lifecycle/preStop", "/lifecycle/postStart"] {
                let mut pod = bare();
                let mut c = json!({"name": "check"});
                let mut target = &mut c;
                for key in handler.split('/').skip(1) {
                    target = &mut target[key];
                }
                target["httpGet"] = json!({"host": "example.test", "port": 80});
                pod["spec"][field] = json!([c]);
                assert!(violations_at(Level::Baseline, 33, &pod).is_empty());
                assert!(violations_at(Level::Baseline, 34, &pod)[0].contains("probe or lifecycle host"));
            }
        }
        for key in ["net.ipv4.tcp_slow_start_after_idle", "net.ipv4.tcp_notsent_lowat"] {
            let mut pod = bare();
            pod["spec"]["securityContext"]["sysctls"] = json!([{"name": key, "value": "1"}]);
            assert!(!violations_at(Level::Baseline, 36, &pod).is_empty());
            assert!(violations(Level::Baseline, &pod).is_empty());
        }
    }

    #[test]
    fn versioned_exceptions_do_not_relax_guarded_pods() {
        let mut pod = bare();
        pod["spec"]["os"]["name"] = json!("windows");
        pod["spec"]["securityContext"]["runAsNonRoot"] = json!(true);
        assert!(!violations_at(Level::Restricted, 24, &pod).is_empty());
        assert!(violations_at(Level::Restricted, 25, &pod).is_empty());
        pod["metadata"]["annotations"][ISOLATION] = json!(UNTRUSTED);
        assert!(!violations(Level::Restricted, &pod).is_empty());

        let mut pod = bare();
        pod["spec"]["hostUsers"] = json!(false);
        pod["spec"]["containers"][0]["securityContext"]["procMount"] = json!("Unmasked");
        assert!(!violations_at(Level::Baseline, 34, &pod).is_empty());
        assert!(violations_at(Level::Baseline, 35, &pod).is_empty());
        harden(&mut pod, None);
        assert!(violations(Level::Restricted, &pod)[0].contains("procMount"));
        pod["spec"]["containers"][0]["securityContext"]["procMount"] = json!("Default");
        pod["spec"]["securityContext"]["runAsUser"] = json!(0);
        assert!(!violations(Level::Restricted, &pod).is_empty());
    }

    #[test]
    fn capability_names_are_literal() {
        let mut pod = bare();
        for cap in ["CAP_CHOWN", "chown"] {
            pod["spec"]["containers"][0]["securityContext"]["capabilities"]["add"] = json!([cap]);
            assert!(!violations(Level::Baseline, &pod).is_empty());
        }
        let mut pod = bare();
        harden(&mut pod, None);
        pod["spec"]["containers"][0]["securityContext"]["capabilities"]["drop"] = json!(["all"]);
        assert!(violations(Level::Restricted, &pod)[0].contains("unrestricted capabilities"));
    }

    #[test]
    fn levels_from_namespace_labels() {
        assert_eq!(enforced(None), Level::Privileged);
        assert_eq!(enforced(Some(&ns(json!({})))), Level::Privileged);
        assert_eq!(enforced(Some(&ns(json!({ENFORCE: "baseline"})))), Level::Baseline);
        assert_eq!(enforced(Some(&ns(json!({ENFORCE: "restricted"})))), Level::Restricted);
        // Untrusted is restricted, whatever the standard label says.
        let n = ns(json!({ISOLATION: "untrusted", ENFORCE: "privileged"}));
        assert!(untrusted(Some(&n)));
        assert_eq!(enforced(Some(&n)), Level::Restricted);
        assert!(invalid_namespace_label(&n).is_none());
        assert!(invalid_namespace_label(&ns(json!({ENFORCE: "strict"}))).unwrap().contains("must be one of"));
        assert!(invalid_namespace_label(&ns(json!({ISOLATION: "yes"}))).is_some());
    }

    #[test]
    fn privileged_and_host_pods_fail_baseline() {
        let pod = json!({"metadata": {"name": "p"}, "spec": {
            "hostNetwork": true, "hostPID": true,
            "volumes": [{"name": "root", "hostPath": {"path": "/"}}],
            "securityContext": {"sysctls": [{"name": "kernel.msgmax", "value": "1"}, {"name": "net.ipv4.ping_group_range", "value": "0 1"}]},
            "containers": [{"name": "c", "securityContext": {"privileged": true, "capabilities": {"add": ["NET_ADMIN", "CHOWN"]}, "procMount": "Unmasked", "seccompProfile": {"type": "Unconfined"}},
                "ports": [{"containerPort": 80, "hostPort": 80}]}],
        }});
        assert!(violations(Level::Privileged, &pod).is_empty());
        let v = violations(Level::Baseline, &pod);
        assert_eq!(
            v,
            [
                "host namespaces (hostNetwork=true, hostPID=true)",
                "privileged (container \"c\" must not set securityContext.privileged=true)",
                "non-default capabilities (container \"c\" must not include \"NET_ADMIN\" in securityContext.capabilities.add)",
                "hostPath volumes (volume \"root\")",
                "hostPort (container \"c\" uses hostPort 80)",
                "procMount (container \"c\" must not set securityContext.procMount to \"Unmasked\")",
                "seccompProfile (container \"c\" must not set securityContext.seccompProfile.type to \"Unconfined\")",
                "forbidden sysctls (kernel.msgmax)",
            ]
        );
        assert_eq!(message(Level::Baseline, &v[..1]), "violates PodSecurity \"baseline:latest\": host namespaces (hostNetwork=true, hostPID=true)");
        // A plain pod is fine at baseline, not at restricted.
        assert!(violations(Level::Baseline, &bare()).is_empty());
    }

    #[test]
    fn restricted_wants_everything_said() {
        assert_eq!(
            violations(Level::Restricted, &bare()),
            [
                "allowPrivilegeEscalation != false (container \"c\" must set securityContext.allowPrivilegeEscalation=false)",
                "unrestricted capabilities (container \"c\" must set securityContext.capabilities.drop=[\"ALL\"])",
                "runAsNonRoot != true (pod or container \"c\" must set securityContext.runAsNonRoot=true)",
                "seccompProfile (pod or container \"c\" must set securityContext.seccompProfile.type to \"RuntimeDefault\" or \"Localhost\")",
            ]
        );
        let ok = json!({"metadata": {"name": "p"}, "spec": {
            "securityContext": {"runAsNonRoot": true, "seccompProfile": {"type": "RuntimeDefault"}},
            "volumes": [{"name": "job", "secret": {"secretName": "s"}}, {"name": "tmp", "emptyDir": {}}],
            "initContainers": [{"name": "i", "securityContext": {"allowPrivilegeEscalation": false, "capabilities": {"drop": ["ALL"]}}}],
            "containers": [{"name": "c", "securityContext": {"allowPrivilegeEscalation": false, "capabilities": {"drop": ["ALL"], "add": ["NET_BIND_SERVICE"]}}}],
        }});
        assert!(violations(Level::Restricted, &ok).is_empty());
        let mut bad = ok.clone();
        bad["spec"]["volumes"][1] = json!({"name": "tmp", "nfs": {"server": "x", "path": "/"}});
        bad["spec"]["containers"][0]["securityContext"]["capabilities"]["add"] = json!(["NET_RAW"]);
        bad["spec"]["containers"][0]["securityContext"]["runAsUser"] = json!(0);
        bad["spec"]["initContainers"][0]["securityContext"]["runAsNonRoot"] = json!(false);
        assert_eq!(
            violations(Level::Restricted, &bad),
            [
                "restricted volume types (volume \"tmp\" uses restricted volume type \"nfs\")",
                "unrestricted capabilities (container \"c\" must not include \"NET_RAW\" in securityContext.capabilities.add)",
                "runAsNonRoot != true (container \"i\" must not set securityContext.runAsNonRoot=false)",
                "runAsUser=0 (container \"c\" must not set runAsUser=0)",
            ]
        );
    }

    #[test]
    fn harden_makes_a_bare_pod_restricted() {
        let n = ns(json!({ISOLATION: "untrusted"}));
        let mut pod = bare();
        pod["spec"]["initContainers"] = json!([{"name": "i", "image": "busybox"}]);
        harden(&mut pod, Some(&n));
        assert!(violations(Level::Restricted, &pod).is_empty(), "{:?}", violations(Level::Restricted, &pod));
        assert_eq!(pod["spec"]["automountServiceAccountToken"], false);
        assert_eq!(pod["spec"]["enableServiceLinks"], false);
        assert_eq!(pod["metadata"]["annotations"][ISOLATION], "untrusted");
        assert_eq!(pod["metadata"]["annotations"][PIDS_LIMIT], "256");
        assert_eq!(pod["spec"]["containers"][0]["securityContext"], json!({"allowPrivilegeEscalation": false, "capabilities": {"drop": ["ALL"]}}));
    }

    #[test]
    fn harden_keeps_what_the_author_said_and_the_check_refuses_it() {
        let mut n = ns(json!({ISOLATION: "untrusted"}));
        n["metadata"]["annotations"] = json!({PIDS_LIMIT: "64"});
        let mut pod = json!({"metadata": {"name": "p", "annotations": {PIDS_LIMIT: "100000", ISOLATION: "none"}}, "spec": {
            "automountServiceAccountToken": true,
            "containers": [{"name": "c", "securityContext": {"privileged": true, "allowPrivilegeEscalation": true}}],
        }});
        harden(&mut pod, Some(&n));
        // The server's annotations are not the author's to choose.
        assert_eq!(pod["metadata"]["annotations"][PIDS_LIMIT], "64");
        assert_eq!(pod["metadata"]["annotations"][ISOLATION], "untrusted");
        assert_eq!(pod["spec"]["automountServiceAccountToken"], true);
        let v = violations(enforced(Some(&n)), &pod);
        assert!(v.iter().any(|m| m.starts_with("privileged (")), "{v:?}");
        assert!(v.iter().any(|m| m.starts_with("allowPrivilegeEscalation != false")), "{v:?}");
    }

    #[test]
    fn resources_default_only_where_missing() {
        let mut pod = json!({"spec": {"containers": [
            {"name": "a"},
            {"name": "b", "resources": {"limits": {"memory": "32Mi"}, "requests": {"cpu": "10m"}}},
        ]}});
        default_resources(&mut pod);
        assert_eq!(pod["spec"]["containers"][0]["resources"], json!({"limits": {"cpu": "1", "memory": "512Mi"}, "requests": {"cpu": "50m", "memory": "64Mi"}}));
        // The author's 32Mi limit: the request is not the 64Mi default.
        assert_eq!(pod["spec"]["containers"][1]["resources"], json!({"limits": {"cpu": "1", "memory": "32Mi"}, "requests": {"cpu": "10m", "memory": "32Mi"}}));
    }

    #[test]
    fn updates_keep_the_servers_annotations() {
        let old = json!({"metadata": {"annotations": {ISOLATION: "untrusted", PIDS_LIMIT: "256", "a": "1"}}});
        let mut new = json!({"metadata": {"annotations": {PIDS_LIMIT: "999999", "a": "2"}}});
        keep_annotations(&mut new, &old);
        assert_eq!(new["metadata"]["annotations"], json!({ISOLATION: "untrusted", PIDS_LIMIT: "256", "a": "2"}));
        // A pod of an ordinary namespace cannot claim to be untrusted later,
        // and its own PID limit stays its own.
        let old = json!({"metadata": {"name": "p"}});
        let mut new = json!({"metadata": {"annotations": {ISOLATION: "untrusted", PIDS_LIMIT: "50"}}});
        keep_annotations(&mut new, &old);
        assert_eq!(new["metadata"]["annotations"], json!({PIDS_LIMIT: "50"}));
    }
}
