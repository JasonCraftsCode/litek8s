//! The resource types the API server serves: the built-in Kubernetes types
//! plus any registered through CustomResourceDefinitions.

use std::collections::HashSet;
use std::sync::RwLock;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrinterColumn {
    pub name: String,
    pub type_: String,
    /// The column's JSONPath, e.g. `.spec.replicas` or
    /// `.status.conditions[?(@.type=="Ready")].status` (`table::json_path`).
    pub json_path: String,
    /// 0: always shown; above 0: only with `kubectl get -o wide`.
    pub priority: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceType {
    pub group: String,
    pub version: String,
    pub kind: String,
    pub plural: String,
    pub singular: String,
    pub namespaced: bool,
    pub short_names: Vec<String>,
    pub categories: Vec<String>,
    /// Served with a `/status` subresource, which also means the main
    /// endpoint ignores status changes.
    pub has_status: bool,
    /// Served with a `/scale` subresource (`kubectl scale`).
    pub has_scale: bool,
    pub printer_columns: Vec<PrinterColumn>,
    /// Defined by a CustomResourceDefinition (no strategic merge patch).
    pub custom: bool,
    /// Kubernetes StorageVersionHash, shared by all served versions of a CRD.
    pub storage_version_hash: Option<[u8; 8]>,
    /// Served by an extension API server behind an APIService; listed in
    /// discovery here, every request proxied (see `aggregator.rs`).
    pub aggregated: bool,
    /// The extension's original APIResource entry, including its own verbs and GVK.
    pub legacy_discovery: Option<Value>,
}

impl ResourceType {
    pub fn api_version(&self) -> String {
        if self.group.is_empty() {
            self.version.clone()
        } else {
            format!("{}/{}", self.group, self.version)
        }
    }

    pub fn list_kind(&self) -> String {
        format!("{}List", self.kind)
    }

    pub fn verbs(&self) -> Vec<&'static str> {
        if matches!(self.group.as_str(), "authentication.k8s.io" | "authorization.k8s.io") {
            return vec!["create"];
        }
        if self.group == "metrics.k8s.io" {
            return vec!["get", "list"];
        }
        vec![
            "create",
            "delete",
            "deletecollection",
            "get",
            "list",
            "patch",
            "update",
            "watch",
        ]
    }
}

/// (group, version, kind, plural, short names, namespaced, has_status, has_scale)
type Builtin = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    bool,
    bool,
    bool,
);

const BUILTINS: &[Builtin] = &[
    ("", "v1", "Namespace", "namespaces", &["ns"], false, true, false),
    ("", "v1", "ConfigMap", "configmaps", &["cm"], true, false, false),
    ("", "v1", "Secret", "secrets", &[], true, false, false),
    ("", "v1", "ServiceAccount", "serviceaccounts", &["sa"], true, false, false),
    ("", "v1", "Pod", "pods", &["po"], true, true, false),
    ("", "v1", "Service", "services", &["svc"], true, true, false),
    ("", "v1", "Endpoints", "endpoints", &["ep"], true, false, false),
    ("", "v1", "Event", "events", &["ev"], true, false, false),
    ("", "v1", "Node", "nodes", &["no"], false, true, false),
    ("", "v1", "PersistentVolume", "persistentvolumes", &["pv"], false, true, false),
    ("", "v1", "PersistentVolumeClaim", "persistentvolumeclaims", &["pvc"], true, true, false),
    ("", "v1", "ReplicationController", "replicationcontrollers", &["rc"], true, true, true),
    ("", "v1", "ResourceQuota", "resourcequotas", &["quota"], true, true, false),
    ("", "v1", "LimitRange", "limitranges", &["limits"], true, false, false),
    ("", "v1", "PodTemplate", "podtemplates", &[], true, false, false),
    ("apps", "v1", "Deployment", "deployments", &["deploy"], true, true, true),
    ("apps", "v1", "ReplicaSet", "replicasets", &["rs"], true, true, true),
    ("apps", "v1", "StatefulSet", "statefulsets", &["sts"], true, true, true),
    ("apps", "v1", "DaemonSet", "daemonsets", &["ds"], true, true, false),
    ("apps", "v1", "ControllerRevision", "controllerrevisions", &[], true, false, false),
    ("batch", "v1", "Job", "jobs", &[], true, true, false),
    ("batch", "v1", "CronJob", "cronjobs", &["cj"], true, true, false),
    ("autoscaling", "v2", "HorizontalPodAutoscaler", "horizontalpodautoscalers", &["hpa"], true, true, false),
    // Same objects, older version (no conversion: served as stored).
    ("autoscaling", "v1", "HorizontalPodAutoscaler", "horizontalpodautoscalers", &["hpa"], true, true, false),
    ("policy", "v1", "PodDisruptionBudget", "poddisruptionbudgets", &["pdb"], true, true, false),
    ("networking.k8s.io", "v1", "Ingress", "ingresses", &["ing"], true, true, false),
    ("networking.k8s.io", "v1", "IngressClass", "ingressclasses", &[], false, false, false),
    ("networking.k8s.io", "v1", "NetworkPolicy", "networkpolicies", &["netpol"], true, false, false),
    ("networking.k8s.io", "v1", "IPAddress", "ipaddresses", &["ip"], false, false, false),
    ("networking.k8s.io", "v1", "ServiceCIDR", "servicecidrs", &[], false, true, false),
    ("discovery.k8s.io", "v1", "EndpointSlice", "endpointslices", &[], true, false, false),
    ("rbac.authorization.k8s.io", "v1", "Role", "roles", &[], true, false, false),
    ("rbac.authorization.k8s.io", "v1", "RoleBinding", "rolebindings", &[], true, false, false),
    ("rbac.authorization.k8s.io", "v1", "ClusterRole", "clusterroles", &[], false, false, false),
    ("rbac.authorization.k8s.io", "v1", "ClusterRoleBinding", "clusterrolebindings", &[], false, false, false),
    ("storage.k8s.io", "v1", "StorageClass", "storageclasses", &["sc"], false, false, false),
    ("storage.k8s.io", "v1", "CSIDriver", "csidrivers", &[], false, false, false),
    ("storage.k8s.io", "v1", "CSINode", "csinodes", &[], false, false, false),
    ("storage.k8s.io", "v1", "CSIStorageCapacity", "csistoragecapacities", &[], true, false, false),
    ("storage.k8s.io", "v1", "VolumeAttachment", "volumeattachments", &[], false, true, false),
    ("storage.k8s.io", "v1", "VolumeAttributesClass", "volumeattributesclasses", &["vac"], false, false, false),
    ("storagemigration.k8s.io", "v1", "StorageVersionMigration", "storageversionmigrations", &[], false, true, false),
    ("coordination.k8s.io", "v1", "Lease", "leases", &[], true, false, false),
    ("scheduling.k8s.io", "v1", "PriorityClass", "priorityclasses", &["pc"], false, false, false),
    ("resource.k8s.io", "v1", "DeviceClass", "deviceclasses", &[], false, false, false),
    ("resource.k8s.io", "v1", "DeviceTaintRule", "devicetaintrules", &[], false, true, false),
    ("resource.k8s.io", "v1", "ResourceClaim", "resourceclaims", &[], true, true, false),
    ("resource.k8s.io", "v1", "ResourceClaimTemplate", "resourceclaimtemplates", &[], true, false, false),
    ("resource.k8s.io", "v1", "ResourceSlice", "resourceslices", &[], false, false, false),
    ("events.k8s.io", "v1", "Event", "events", &["ev"], true, false, false),
    ("apiextensions.k8s.io", "v1", "CustomResourceDefinition", "customresourcedefinitions", &["crd", "crds"], false, true, false),
    ("apiregistration.k8s.io", "v1", "APIService", "apiservices", &[], false, true, false),
    ("admissionregistration.k8s.io", "v1", "MutatingWebhookConfiguration", "mutatingwebhookconfigurations", &[], false, false, false),
    ("admissionregistration.k8s.io", "v1", "ValidatingWebhookConfiguration", "validatingwebhookconfigurations", &[], false, false, false),
    ("admissionregistration.k8s.io", "v1", "MutatingAdmissionPolicy", "mutatingadmissionpolicies", &[], false, false, false),
    ("admissionregistration.k8s.io", "v1", "MutatingAdmissionPolicyBinding", "mutatingadmissionpolicybindings", &[], false, false, false),
    ("admissionregistration.k8s.io", "v1", "ValidatingAdmissionPolicy", "validatingadmissionpolicies", &[], false, true, false),
    ("admissionregistration.k8s.io", "v1", "ValidatingAdmissionPolicyBinding", "validatingadmissionpolicybindings", &[], false, false, false),
    ("flowcontrol.apiserver.k8s.io", "v1", "FlowSchema", "flowschemas", &[], false, true, false),
    ("flowcontrol.apiserver.k8s.io", "v1", "PriorityLevelConfiguration", "prioritylevelconfigurations", &[], false, true, false),
    ("node.k8s.io", "v1", "RuntimeClass", "runtimeclasses", &[], false, false, false),
    ("certificates.k8s.io", "v1", "CertificateSigningRequest", "certificatesigningrequests", &["csr"], false, true, false),
    // One stored object each, served in both versions (`certificates::serve_as`).
    ("certificates.k8s.io", "v1", "ClusterTrustBundle", "clustertrustbundles", &[], false, false, false),
    ("certificates.k8s.io", "v1beta1", "ClusterTrustBundle", "clustertrustbundles", &[], false, false, false),
    ("certificates.k8s.io", "v1", "PodCertificateRequest", "podcertificaterequests", &[], true, true, false),
    ("certificates.k8s.io", "v1beta1", "PodCertificateRequest", "podcertificaterequests", &[], true, true, false),
    ("authentication.k8s.io", "v1", "TokenReview", "tokenreviews", &[], false, false, false),
    ("authentication.k8s.io", "v1", "SelfSubjectReview", "selfsubjectreviews", &[], false, false, false),
    ("authorization.k8s.io", "v1", "SubjectAccessReview", "subjectaccessreviews", &[], false, false, false),
    ("authorization.k8s.io", "v1", "SelfSubjectAccessReview", "selfsubjectaccessreviews", &[], false, false, false),
    ("authorization.k8s.io", "v1", "SelfSubjectRulesReview", "selfsubjectrulesreviews", &[], false, false, false),
    ("authorization.k8s.io", "v1", "LocalSubjectAccessReview", "localsubjectaccessreviews", &[], true, false, false),
];

fn category_for(kind: &str) -> Vec<String> {
    match kind {
        "Pod" | "Service" | "Deployment" | "ReplicaSet" | "StatefulSet" | "DaemonSet" | "Job"
        | "CronJob" | "ReplicationController" | "HorizontalPodAutoscaler" => vec!["all".into()],
        _ => Vec::new(),
    }
}

const DRA: &[Builtin] = &[
    ("resource.k8s.io", "v1beta1", "DeviceClass", "deviceclasses", &[], false, false, false),
    ("resource.k8s.io", "v1beta1", "ResourceClaim", "resourceclaims", &[], true, true, false),
    ("resource.k8s.io", "v1beta1", "ResourceClaimTemplate", "resourceclaimtemplates", &[], true, false, false),
    ("resource.k8s.io", "v1beta1", "ResourceSlice", "resourceslices", &[], false, false, false),
];

fn builtin_type(&(group, version, kind, plural, short, namespaced, has_status, has_scale): &Builtin) -> ResourceType {
    ResourceType {
        group: group.into(),
        version: version.into(),
        kind: kind.into(),
        plural: plural.into(),
        singular: kind.to_lowercase(),
        namespaced,
        short_names: short.iter().map(|s| s.to_string()).collect(),
        categories: category_for(kind),
        has_status,
        has_scale,
        printer_columns: Vec::new(),
        custom: false,
        storage_version_hash: None,
        aggregated: false,
        legacy_discovery: None,
    }
}

pub struct Registry {
    state: RwLock<RegistryState>,
}

struct RegistryState {
    types: Vec<ResourceType>,
    discovered: HashSet<(String, String)>,
}

impl Registry {
    pub fn with_builtins() -> Self {
        let types = BUILTINS
            .iter()
            .map(builtin_type)
            .collect();
        Self {
            state: RwLock::new(RegistryState {
                types,
                discovered: HashSet::new(),
            }),
        }
    }

    pub(crate) fn enable_dra(&self) {
        self.state.write().unwrap().types.extend(DRA.iter().map(builtin_type));
    }

    pub fn find(&self, group: &str, version: &str, plural: &str) -> Option<ResourceType> {
        self.state
            .read()
            .unwrap()
            .types
            .iter()
            .find(|t| t.group == group && t.version == version && t.plural == plural)
            .cloned()
    }

    /// The preferred version of a resource: the server's RESTMapper choice,
    /// the same kube-aware order as legacy and aggregated discovery.
    pub fn find_plural(&self, group: &str, plural: &str) -> Option<ResourceType> {
        self.preferred(|t| t.group == group && t.plural == plural)
    }

    pub fn find_kind(&self, group: &str, kind: &str) -> Option<ResourceType> {
        self.preferred(|t| t.group == group && t.kind == kind && !t.plural.contains('/'))
    }

    fn preferred(&self, pred: impl Fn(&ResourceType) -> bool) -> Option<ResourceType> {
        let state = self.state.read().unwrap();
        let mut matched = state.types.iter().filter(|t| pred(t));
        let mut best = matched.next()?;
        for next in matched {
            // Equal versions keep the earlier registration. `max_by` would
            // keep the later one, while discovery's stable sort keeps the first.
            if cmp_kube_aware(&next.version, &best.version).is_gt() {
                best = next;
            }
        }
        Some(best.clone())
    }

    /// Namespaced local resources with a discoverable Scale endpoint.
    /// Preferred version first, using [`cmp_kube_aware`], so an HPA does not
    /// bind a listed-first beta or a higher-major prerelease.
    pub(crate) fn scale_resources(&self, group: &str, kind: &str) -> Vec<ResourceType> {
        let mut found: Vec<_> = self.state.read().unwrap().types.iter().filter(|rt| {
            rt.group == group && rt.kind == kind && rt.namespaced && rt.has_scale && !rt.aggregated
        }).cloned().collect();
        found.sort_by(|a, b| cmp_kube_aware(&b.version, &a.version));
        found
    }

    /// API groups in registration order. Each group's versions are preferred
    /// first ([`cmp_kube_aware`]): legacy `preferredVersion` is the first
    /// entry, and aggregated discovery lists the same sequence. The core
    /// group is `""`.
    pub fn groups(&self) -> Vec<(String, Vec<String>)> {
        let mut groups: Vec<(String, Vec<String>)> = Vec::new();
        for t in self.state.read().unwrap().types.iter() {
            match groups.iter_mut().find(|(g, _)| *g == t.group) {
                Some((_, versions)) => {
                    if !versions.contains(&t.version) {
                        versions.push(t.version.clone());
                    }
                }
                None => groups.push((t.group.clone(), vec![t.version.clone()])),
            }
        }
        for (_, versions) in &mut groups {
            versions.sort_by(|a, b| cmp_kube_aware(b, a));
        }
        groups
    }

    pub fn resources(&self, group: &str, version: &str) -> Vec<ResourceType> {
        self.state
            .read()
            .unwrap()
            .types
            .iter()
            .filter(|t| t.group == group && t.version == version)
            .cloned()
            .collect()
    }

    pub fn has_group_version(&self, group: &str, version: &str) -> bool {
        self.state
            .read()
            .unwrap()
            .types
            .iter()
            .any(|t| t.group == group && t.version == version)
    }

    /// Register (or re-register) the served versions of a CRD object.
    pub fn register_crd(&self, crd: &Value) -> Result<()> {
        let types = crd_types(crd)?;
        let group = types[0].group.clone();
        let plural = types[0].plural.clone();
        let mut state = self.state.write().unwrap();
        state
            .types
            .retain(|t| !(t.custom && t.group == group && t.plural == plural));
        state.types.extend(types);
        Ok(())
    }

    pub(crate) fn replace_custom(&self, types: Vec<ResourceType>) {
        let mut state = self.state.write().unwrap();
        state.types.retain(|resource| !resource.custom);
        state.types.extend(types);
    }

    /// Publish successful discovery, including a group version with no resources.
    pub fn set_aggregated(&self, group: &str, version: &str, types: Vec<ResourceType>) {
        self.update_aggregated(group, version, Some(types));
    }

    pub(super) fn update_aggregated(
        &self,
        group: &str,
        version: &str,
        types: Option<Vec<ResourceType>>,
    ) {
        let mut state = self.state.write().unwrap();
        state
            .types
            .retain(|t| !(t.aggregated && t.group == group && t.version == version));
        let key = (group.to_owned(), version.to_owned());
        if let Some(types) = types {
            state.types.extend(types);
            state.discovered.insert(key);
        } else {
            state.discovered.remove(&key);
        }
    }

    pub(super) fn discovered_resources(
        &self,
        group: &str,
        version: &str,
    ) -> (Vec<ResourceType>, bool) {
        let state = self.state.read().unwrap();
        let resources = state
            .types
            .iter()
            .filter(|t| t.group == group && t.version == version)
            .cloned()
            .collect();
        let discovered = state
            .discovered
            .iter()
            .any(|(g, v)| g == group && v == version);
        (resources, discovered)
    }

    pub fn unregister_crd(&self, group: &str, plural: &str) {
        self.state
            .write()
            .unwrap()
            .types
            .retain(|t| !(t.custom && t.group == group && t.plural == plural));
    }
}

/// Store records in this group have no public resource type.
pub(super) const INTERNAL_GROUP: &str = "_litek8s";

/// CRD Scale paths use dot-separated object fields.
#[derive(Clone)]
pub(super) struct ScalePaths {
    pub spec: Vec<String>,
    pub status: Vec<String>,
    pub selector: Option<Vec<String>>,
}

impl ScalePaths {
    pub(super) fn of_version(version: &Value) -> Result<Option<Self>> {
        let Some(scale) = version.pointer("/subresources/scale").filter(|s| !s.is_null()) else {
            return Ok(None);
        };
        let parse = |field: &str, roots: &[&str]| {
            let path = scale[field].as_str().unwrap_or_default();
            let fields = path.strip_prefix('.').unwrap_or_default().split('.').collect::<Vec<_>>();
            if fields.len() < 2 || !roots.contains(&fields[0])
                || fields.iter().any(|f| f.is_empty() || f.contains(['[', ']']))
            {
                bail!("subresources.scale.{field} must be a dot-separated path under {}", roots.join(" or "));
            }
            Ok(fields.into_iter().map(str::to_owned).collect::<Vec<_>>())
        };
        Ok(Some(Self {
            spec: parse("specReplicasPath", &["spec"])?,
            status: parse("statusReplicasPath", &["status"])?,
            selector: match scale.get("labelSelectorPath") {
                None | Some(Value::Null) => None,
                Some(value) if value == "" => None,
                Some(_) => Some(parse("labelSelectorPath", &["spec", "status"])?),
            },
        }))
    }
}

/// A new or changed Scale declaration must parse. One already stored may
/// stay; registration then serves that version without a Scale endpoint.
pub(super) fn validate_scale_declarations(crd: &Value, previous: Option<&Value>) -> Result<()> {
    let versions = crd.pointer("/spec/versions").and_then(Value::as_array).context("CRD spec.versions is required")?;
    for version in versions {
        if version.pointer("/subresources/scale").filter(|scale| !scale.is_null()).is_none() {
            continue;
        }
        let name = version.get("name").and_then(Value::as_str).unwrap_or("");
        let unchanged = previous
            .and_then(|stored| stored.pointer("/spec/versions"))
            .and_then(Value::as_array)
            .and_then(|versions| versions.iter().find(|v| v.get("name").and_then(Value::as_str) == Some(name)))
            .is_some_and(|prior| prior.pointer("/subresources/scale") == version.pointer("/subresources/scale"));
        if !unchanged {
            ScalePaths::of_version(version)?;
        }
    }
    Ok(())
}

/// `CompareKubeAwareVersionStrings` at kubernetes `c029d48`. Greater means
/// higher priority (preferred first when sorting with `cmp(b, a)`).
/// Kube-like versions rank GA over beta over alpha, then higher major, then
/// higher minor. Plain names sort after those, in ascending lexical order,
/// so the lexicographically smaller name compares greater here.
pub(crate) fn cmp_kube_aware(a: &str, b: &str) -> std::cmp::Ordering {
    if a == b {
        return std::cmp::Ordering::Equal;
    }
    match (kube_version(a), kube_version(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => std::cmp::Ordering::Greater,
        (None, Some(_)) => std::cmp::Ordering::Less,
        (None, None) => b.cmp(a),
    }
}

/// `(qualifier, major, minor)` with qualifier GA=2, beta=1, alpha=0.
/// Matches `^v([\d]+)(?:(alpha|beta)([\d]+))?$`: the qualifier outranks the
/// major, so v1 is preferred to v2beta1. A number that does not fit in a
/// signed 64-bit integer is a plain name, as Go's `Atoi` overflow is.
fn kube_version(version: &str) -> Option<(u8, i64, i64)> {
    let rest = version.strip_prefix('v')?;
    let (major, rest) = leading_number(rest)?;
    if rest.is_empty() {
        return Some((2, major, 0));
    }
    let (qualifier, rest) = match rest.strip_prefix("beta") {
        Some(rest) => (1, rest),
        None => (0, rest.strip_prefix("alpha")?),
    };
    let (minor, rest) = leading_number(rest)?;
    rest.is_empty().then_some((qualifier, major, minor))
}

fn leading_number(text: &str) -> Option<(i64, &str)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let head = text.get(..digits).filter(|head| !head.is_empty())?;
    let number = head.parse::<i64>().ok()?;
    Some((number, &text[digits..]))
}

/// The resource types a CRD defines, one per served version.
pub fn crd_types(crd: &Value) -> Result<Vec<ResourceType>> {
    let spec = crd.get("spec").context("CRD has no spec")?;
    let s = |v: &Value, path: &str| v.pointer(path).and_then(Value::as_str).map(str::to_string);
    let group = s(spec, "/group").context("CRD spec.group is required")?;
    anyhow::ensure!(group != INTERNAL_GROUP, "CRD spec.group is reserved");
    let plural = s(spec, "/names/plural").context("CRD spec.names.plural is required")?;
    let kind = s(spec, "/names/kind").context("CRD spec.names.kind is required")?;
    let singular = s(spec, "/names/singular").unwrap_or_else(|| kind.to_lowercase());
    let namespaced = s(spec, "/scope").as_deref() != Some("Cluster");
    let strings = |path: &str| -> Vec<String> {
        spec.pointer(path)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default()
    };
    let short_names = strings("/names/shortNames");
    let categories = strings("/names/categories");
    let versions = spec
        .get("versions")
        .and_then(Value::as_array)
        .context("CRD spec.versions is required")?;
    let storage_version_hash = versions.iter()
        .find(|v| v["served"] == true && v["storage"] == true)
        .and_then(|v| v["name"].as_str())
        .map(|name| {
            let digest = Sha256::digest(format!("{group}/{name}/{kind}"));
            digest[..8].try_into().unwrap()
        });
    let mut types = Vec::new();
    for version in versions {
        // A path stored by an older server must not hide the resource or
        // block deleting its instances. Admission rejects a new bad path.
        let scale = ScalePaths::of_version(version).unwrap_or(None);
        if version.get("served").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let Some(name) = s(version, "/name") else {
            bail!("CRD version is missing `name`");
        };
        let printer_columns = version
            .get("additionalPrinterColumns")
            .and_then(Value::as_array)
            .map(|cols| {
                cols.iter()
                    .filter_map(|c| {
                        Some(PrinterColumn {
                            name: s(c, "/name")?,
                            type_: s(c, "/type").unwrap_or_else(|| "string".into()),
                            json_path: s(c, "/jsonPath")?,
                            priority: c.get("priority").and_then(Value::as_i64).unwrap_or(0),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        types.push(ResourceType {
            group: group.clone(),
            version: name,
            kind: kind.clone(),
            plural: plural.clone(),
            singular: singular.clone(),
            namespaced,
            short_names: short_names.clone(),
            categories: categories.clone(),
            has_status: version.pointer("/subresources/status").is_some(),
            has_scale: scale.is_some(),
            printer_columns,
            custom: true,
            storage_version_hash,
            aggregated: false,
            legacy_discovery: None,
        });
    }
    if types.is_empty() {
        bail!("CRD serves no versions");
    }
    Ok(types)
}

#[cfg(test)]
mod tests {
    use super::{cmp_kube_aware, kube_version};
    use std::cmp::Ordering;

    #[test]
    fn stable_versions_sort_ahead_of_beta_and_alpha() {
        let mut versions = ["v1beta1", "v1alpha2", "foo", "v2", "v1", "v10beta1", "v1beta2", "bar", "v2beta1"];
        versions.sort_by(|a, b| cmp_kube_aware(b, a));
        assert_eq!(versions, ["v2", "v1", "v10beta1", "v2beta1", "v1beta2", "v1beta1", "v1alpha2", "bar", "foo"]);
        assert_eq!(cmp_kube_aware("v1", "v1"), Ordering::Equal);
        assert_eq!(cmp_kube_aware("v1", "v01"), Ordering::Equal);
        assert_eq!(cmp_kube_aware("v1", "v2beta1"), Ordering::Greater);
        assert_eq!(cmp_kube_aware("bar", "foo"), Ordering::Greater);
        assert!(cmp_kube_aware("v9223372036854775808", "v1").is_lt());
        assert_eq!(kube_version("v9223372036854775808"), None);
        assert_eq!(kube_version("v9223372036854775807"), Some((2, i64::MAX, 0)));
        assert_eq!(kube_version("v01"), Some((2, 1, 0)));
    }
}
