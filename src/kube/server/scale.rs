//! Shared Scale subresource for HTTP clients and the bundled autoscaler.

use std::collections::HashMap;

use super::*;
use crate::kube::store::{CommitFence, RevisionGuard};
use crate::kube::{aggregator, managed, registry::ScalePaths};

#[derive(Clone, Copy)]
enum ScaleWrite<'a> {
    Http { req: &'a Req, epoch: Option<u64> },
    Hpa { hpa: &'a Value, epoch: Option<u64> },
}

/// Custom `/scale` follows the CRD handler: JSON patch, merge patch, and
/// apply YAML. Built-in `/scale` follows the generic route and also accepts
/// strategic merge. Apply CBOR is not served.
const SCALE_JSON_PATCH: &str = "application/json-patch+json";
const SCALE_MERGE_PATCH: &str = "application/merge-patch+json";
const SCALE_STRATEGIC_PATCH: &str = "application/strategic-merge-patch+json";
const SCALE_APPLY_YAML: &str = "application/apply-patch+yaml";

fn scale_patch_supported(custom: bool, media: &str) -> bool {
    let common = matches!(media, SCALE_JSON_PATCH | SCALE_MERGE_PATCH | SCALE_APPLY_YAML);
    if custom { common } else { common || media == SCALE_STRATEGIC_PATCH }
}

#[derive(Clone)]
pub(crate) struct ScaleSnapshot {
    key: ObjectKey,
    object: Value,
    view: Value,
    paths: Option<ScalePaths>,
    definition: Option<(ObjectKey, u64)>,
    /// Declared versions, with a path only for versions with Scale.
    replica_paths: HashMap<String, Option<Vec<String>>>,
}

impl ScaleSnapshot {
    fn scale_fields(&self, rt: &ResourceType) -> managed::ScaleFields<'_> {
        managed::ScaleFields { version_paths: rt.custom.then_some(&self.replica_paths) }
    }

    pub(crate) fn is_deleting(&self) -> bool {
        super::super::controllers::util::is_deleting(&self.object)
    }

    /// The stored object is still the one this snapshot read.
    pub(crate) fn matches_store(&self, store: &crate::kube::store::Store) -> bool {
        let Some(live) = store.get(&self.key) else { return false };
        meta(&live).get("uid") == meta(&self.object).get("uid") && resource_version(&live) == resource_version(&self.object)
    }

    pub(crate) fn view(&self) -> Result<&Value, ApiError> {
        if self.view["spec"]["replicas"].is_null() {
            return Err(scale_data_error(
                "the target has no value at specReplicasPath",
            ));
        }
        Ok(&self.view)
    }
}

impl ApiState {
    /// The registry also supplies discovery for the public API. Use the
    /// discovered plural and served versions of the referenced GroupKind.
    pub(crate) fn hpa_scale_resource(&self, reference: &Value) -> Option<ResourceType> {
        let kind = reference["kind"].as_str().filter(|kind| !kind.is_empty())?;
        // An omitted apiVersion is the core group, as ParseGroupVersion("") is.
        let raw = reference["apiVersion"].as_str().unwrap_or("");
        let group = match raw.split_once('/') {
            Some((group, version)) if !version.is_empty() && !version.contains('/') => group,
            Some(_) => return None,
            None => "",
        };
        self.registry
            .scale_resources(group, kind)
            .into_iter()
            .find(|rt| aggregator::service_for(self, &rt.group, &rt.version).is_none())
    }

    /// True when reading or writing this version must call a conversion webhook.
    pub(crate) fn scale_webhook_required(&self, rt: &ResourceType, stored_version: &str) -> bool {
        rt.custom
            && stored_version != rt.api_version()
            && self.crd(rt).is_some_and(|crd| crd.pointer("/spec/conversion/strategy").and_then(Value::as_str) == Some("Webhook"))
    }

    pub(crate) fn scale_read_needs_webhook(&self, rt: &ResourceType, ns: Option<&str>, name: &str) -> bool {
        let Some(object) = self.store.get(&key_for(rt, ns, name)) else { return false };
        let stored = object.get("apiVersion").and_then(Value::as_str).unwrap_or("");
        self.scale_webhook_required(rt, stored)
    }

    pub(crate) fn scale_write_needs_webhook(&self, rt: &ResourceType) -> bool {
        self.storage_version(rt).is_some_and(|(_, storage)| self.scale_webhook_required(rt, &storage))
    }

    pub(crate) fn scale_definition_guard(&self, rt: &ResourceType) -> Option<RevisionGuard> {
        if !rt.custom {
            return None;
        }
        let crd = self.crd(rt)?;
        Some(RevisionGuard {
            key: ObjectKey::new("apiextensions.k8s.io", "customresourcedefinitions", "", &name_of(&crd)),
            rv: resource_version(&crd)?,
        })
    }

    /// A scale write that calls a conversion or admission webhook. Built-in
    /// and custom targets both leave the shared controller loop for that.
    pub(crate) fn scale_update_is_remote(&self, rt: &ResourceType, namespace: &str, name: &str, old: &Value, new: &Value) -> bool {
        let user = controller_user();
        let attrs = admission::Attributes {
            rt, operation: "UPDATE", namespace, name, sub: Some("scale"),
            old: Some(old), dry_run: false, user: Some(&user),
        };
        self.scale_write_needs_webhook(rt) || admission::scale_update_calls_webhook(self, &attrs, new)
    }

    pub(crate) async fn load_scale(
        &self,
        rt: &ResourceType,
        ns: Option<&str>,
        name: &str,
    ) -> Result<ScaleSnapshot, ApiError> {
        let key = key_for(rt, ns, name);
        let mut paths = None;
        let mut definition = None;
        let mut replica_paths = HashMap::new();
        if rt.custom {
            let crd = self.crd(rt).ok_or_else(ApiError::not_found_path)?;
            let version = crd["spec"]["versions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|v| v["name"] == rt.version && v["served"] == true)
                .ok_or_else(ApiError::not_found_path)?;
            paths = Some(
                ScalePaths::of_version(version)
                    .map_err(|e| scale_data_error(e.to_string()))?
                    .ok_or_else(ApiError::not_found_path)?,
            );
            let crd_key = ObjectKey::new(
                "apiextensions.k8s.io",
                "customresourcedefinitions",
                "",
                &name_of(&crd),
            );
            let rv = resource_version(&crd).ok_or_else(ApiError::not_found_path)?;
            definition = Some((crd_key, rv));
            replica_paths = replica_paths_of(&crd);
        }
        let object = self
            .store
            .get(&key)
            .ok_or_else(|| ApiError::from_store(StoreError::NotFound, rt, name))?;
        let object = self.served_as(rt, vec![object]).await?.remove(0);
        let view = project(rt, &object, paths.as_ref())?;
        Ok(ScaleSnapshot {
            key,
            object,
            view,
            paths,
            definition,
            replica_paths,
        })
    }

    pub(super) async fn scale(
        self: &Arc<Self>,
        rt: &ResourceType,
        ns: Option<&str>,
        name: &str,
        method: &Method,
        req: &Req,
    ) -> Result<Response<Body>, ApiError> {
        if *method == Method::GET {
            let snapshot = self.load_scale(rt, ns, name).await?;
            return Ok(json_response(StatusCode::OK, snapshot.view()?));
        }
        if !matches!(*method, Method::PUT | Method::PATCH) {
            return Err(ApiError::new(
                StatusCode::METHOD_NOT_ALLOWED,
                "MethodNotAllowed",
                "unsupported verb on scale",
            ));
        }
        let media = patch_media_type(&req.content_type);
        if *method == Method::PATCH && !scale_patch_supported(rt.custom, media) {
            let message = if rt.custom && media == SCALE_STRATEGIC_PATCH {
                "strategic merge patch is not supported for custom resources; use --type merge".to_string()
            } else {
                format!("the patch content type `{media}` is not supported on scale")
            };
            return Err(ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "UnsupportedMediaType", message));
        }
        let apply_yaml = *method == Method::PATCH && media == SCALE_APPLY_YAML;
        if apply_yaml && req.q("fieldManager").is_none_or(str::is_empty) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Invalid",
                "PatchOptions.meta.k8s.io \"\" is invalid: fieldManager: Required value: is required for apply patch",
            ));
        }
        let body = if *method == Method::PATCH {
            parse_patch(req, apply_yaml)?
        } else {
            parse_body(req)?
        };
        if apply_yaml {
            if body["apiVersion"] != "autoscaling/v1" || body["kind"] != "Scale" {
                return Err(ApiError::bad_request("apply requires an autoscaling/v1 Scale"));
            }
            if body.get("spec").is_some_and(|spec| !spec.is_null() && !spec.is_object()) {
                return Err(ApiError::bad_request("scale spec must be an object"));
            }
            if body.pointer("/metadata/managedFields").is_some_and(|m| !m.is_null()) {
                return Err(ApiError::bad_request("metadata.managedFields must be nil"));
            }
        } else if *method == Method::PATCH && req.q("force").is_some() {
            return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "Invalid", "force is only supported for apply patch"));
        }
        let force = match req.q("force") {
            None | Some("false") => false,
            Some("true") => true,
            Some(_) => return Err(ApiError::bad_request("invalid force value")),
        };
        let json_patch = *method == Method::PATCH && media == SCALE_JSON_PATCH;
        let strategic_patch = *method == Method::PATCH && media == SCALE_STRATEGIC_PATCH;
        // An unconditional write can retry against a new version of the
        // same object. If it was replaced, stop even without a client UID.
        let mut first_uid = None;
        let epoch = self.leader_epoch();
        for attempt in 0..64 {
            let snapshot = self.load_scale(rt, ns, name).await?;
            let current = &snapshot.view;
            let uid = &current["metadata"]["uid"];
            if first_uid.get_or_insert_with(|| uid.clone()) != uid {
                return Err(ApiError::from_store(StoreError::Conflict, rt, name));
            }
            let mut desired = if *method == Method::PUT {
                body.clone()
            } else {
                let mut desired = current.clone();
                if json_patch {
                    patch::json_patch(&mut desired, &body)
                        .map_err(|e| ApiError::bad_request(e.to_string()))?;
                } else if strategic_patch {
                    patch::strategic_merge_patch(&mut desired, &body);
                } else {
                    patch::merge_patch(&mut desired, &body);
                }
                desired
            };
            let explicit_rv = if json_patch {
                // JSON Patch tests are reapplied on retry. A changed RV in
                // the resulting Scale is also checked as a precondition.
                meta(&desired)
                    .get("resourceVersion")
                    .filter(|rv| Some(*rv) != meta(current).get("resourceVersion"))
            } else {
                meta(&body).get("resourceVersion")
            };
            check_scale_preconditions(rt, &snapshot, &desired, explicit_rv)?;
            let can_retry = explicit_rv.is_none();
            let fields = if apply_yaml {
                let mut entries = managed::decode(&snapshot.object);
                let request = managed::Request {
                    manager: req.q("fieldManager").unwrap(),
                    api_version: &rt.api_version(),
                    scope: managed::Scope { subresource: "scale", has_status: rt.has_status },
                    now: &now_rfc3339(),
                };
                desired["spec"]["replicas"] = snapshot.scale_fields(rt).apply(
                    current, &body, &mut entries, &request, force,
                ).map_err(apply_error)?.ok_or_else(|| {
                    let path = snapshot.paths.as_ref().map(|paths| format!(".{}", paths.spec.join(".")));
                    ApiError::bad_request(format!("the spec replicas field {:?} cannot be empty", path.as_deref().unwrap_or(".spec.replicas")))
                })?;
                Some(entries)
            } else {
                None
            };
            if rt.custom && (!self.leads() || self.leader_epoch() != epoch) {
                return Err(ApiError::from_store(StoreError::Conflict, rt, name));
            }
            match self
                .write_scale(rt, &snapshot, desired, ScaleWrite::Http { req, epoch }, fields)
                .await
            {
                Ok(view) => return Ok(json_response(StatusCode::OK, &view)),
                Err(e)
                    if e.is_conflict()
                        && can_retry
                        && attempt < 63
                        && !definition_moved(&self.store, &snapshot)
                        && self.store.resource_version_of(&snapshot.key)
                            != resource_version(&snapshot.object) =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
        Err(ApiError::from_store(StoreError::Conflict, rt, name))
    }

    pub(crate) async fn update_hpa_scale(
        self: &Arc<Self>,
        rt: &ResourceType,
        snapshot: &ScaleSnapshot,
        hpa: &Value,
        replicas: i64,
        epoch: Option<u64>,
    ) -> Result<(), ApiError> {
        let mut desired = snapshot.view()?.clone();
        desired["spec"]["replicas"] = json!(replicas);
        self.write_scale(rt, snapshot, desired, ScaleWrite::Hpa { hpa, epoch }, None)
            .await
            .map(|_| ())
    }

    async fn write_scale(
        self: &Arc<Self>,
        rt: &ResourceType,
        snapshot: &ScaleSnapshot,
        desired: Value,
        write: ScaleWrite<'_>,
        apply_fields: Option<Vec<managed::Entry>>,
    ) -> Result<Value, ApiError> {
        let key = &snapshot.key;
        let conflict = || ApiError::from_store(StoreError::Conflict, rt, &key.name);
        let expected = resource_version(&snapshot.object).ok_or_else(conflict)?;
        let old = &snapshot.object;
        let current = &snapshot.view;
        let hpa_user = controller_user();
        let (user, dry_run) = match write {
            ScaleWrite::Http { req, .. } => (req.user.as_ref(), req.dry_run()),
            ScaleWrite::Hpa { .. } => {
                if snapshot.is_deleting() {
                    return Err(conflict());
                }
                (Some(&hpa_user), false)
            }
        };
        let attrs = admission::Attributes {
            rt,
            operation: "UPDATE",
            namespace: &key.namespace,
            name: &key.name,
            sub: Some("scale"),
            old: Some(current),
            dry_run,
            user,
        };
        let requested = replicas_of(&desired)?;
        let mut desired = desired;
        let submitted = admission::mutate(self, &attrs, &mut desired).await?.submitted;
        let replicas = replicas_of(&desired)?;
        if matches!(write, ScaleWrite::Hpa { .. }) && replicas != requested {
            return Err(ApiError::bad_request(
                "admission changed the autoscaler's replica decision",
            ));
        }
        let mut new = old.clone();
        if let Some(paths) = &snapshot.paths {
            set_nested(&mut new, &paths.spec, json!(replicas))?;
        } else {
            new["spec"]["replicas"] = json!(replicas);
        }
        let mut new = self.prepare_update(rt, old, new, None, &key.name)?.object;
        if rt.custom && !rt.has_status && current["spec"]["replicas"] != replicas {
            let generation = meta(old)
                .get("generation")
                .and_then(Value::as_i64)
                .unwrap_or(1);
            new["metadata"]["generation"] = json!(generation + 1);
        }
        let mut view = project(rt, &new, snapshot.paths.as_ref())?;
        if view["spec"]["replicas"] != replicas {
            return Err(ApiError::invalid(
                rt,
                &key.name,
                "the schema did not preserve the replica count",
            ));
        }
        view["metadata"]["resourceVersion"] = current["metadata"]["resourceVersion"].clone();
        // Validators see the parent after the replica write, including the
        // live status, which is what v1.33 projects for both native and custom Scale.
        admission::validate(self, &attrs, &mut view).await?;
        if dry_run {
            return Ok(view);
        }

        if let Some(entries) = apply_fields {
            set_managed_fields(&mut new, entries);
        } else if current.pointer("/spec/replicas").and_then(Value::as_i64)
            == Some(if submitted.is_some() { requested } else { replicas })
        {
            // A no-op leaves existing ownership in place, after dropping
            // entries for versions that are no longer declared.
            if rt.custom {
                let mut entries = managed::decode(old);
                snapshot.scale_fields(rt).retain_declared_versions(&mut entries);
                set_managed_fields(&mut new, entries);
            } else if let Some(fields) = old.pointer("/metadata/managedFields") {
                new["metadata"]["managedFields"] = fields.clone();
            }
        } else {
            let manager = match write {
                ScaleWrite::Http { req, .. } => Self::manager_of(req),
                ScaleWrite::Hpa { .. } => "horizontal-pod-autoscaler".into(),
            };
            let mut entries = managed::decode(old);
            snapshot.scale_fields(rt).claim(&mut entries, &managed::Request {
                manager: &manager,
                api_version: &rt.api_version(),
                scope: managed::Scope { subresource: "scale", has_status: rt.has_status },
                now: &now_rfc3339(),
            });
            set_managed_fields(&mut new, entries);
        }
        let new = self.to_storage(rt, new).await?;
        // Admission and conversion may await other writers. The target's
        // revision is checked at commit, and definition or HPA changes
        // observed during the round trip invalidate the decision.
        if matches!(write, ScaleWrite::Http { epoch, .. } if rt.custom && (!self.leads() || self.leader_epoch() != epoch))
            || snapshot
            .definition
            .as_ref()
            .is_some_and(|(key, rv)| self.store.resource_version_of(key) != Some(*rv))
            || aggregator::service_for(self, &rt.group, &rt.version).is_some()
        {
            return Err(conflict());
        }
        let mut hpa_guard = None;
        if let ScaleWrite::Hpa { hpa, epoch } = write {
            use crate::kube::controllers::hpa::{GROUP, PLURAL};
            let hpa_key = ObjectKey::new(GROUP, PLURAL, &key.namespace, &name_of(hpa));
            // Fast reject. The mutation carries the same revision and term,
            // and the state machine checks them again when the entry commits.
            if !self.leads() || self.leader_epoch() != epoch || self.store.resource_version_of(&hpa_key) != resource_version(hpa) {
                return Err(conflict());
            }
            let live_uid = self.store.get(key).as_ref().and_then(|object| meta(object).get("uid").cloned());
            if live_uid != meta(old).get("uid").cloned() {
                return Err(conflict());
            }
            let Some(rv) = resource_version(hpa) else { return Err(conflict()) };
            hpa_guard = Some((hpa_key, rv, epoch));
        }
        let mut fence = CommitFence::default();
        if let ScaleWrite::Http { epoch, .. } = write
            && rt.custom
        {
            fence.term = epoch;
        }
        if let Some((definition, rv)) = &snapshot.definition {
            fence.guard = Some(RevisionGuard { key: definition.clone(), rv: *rv });
        }
        if let Some((hpa_key, rv, epoch)) = hpa_guard {
            fence.guards.push(RevisionGuard { key: hpa_key, rv });
            fence.term = epoch;
        }
        let stored = self
            .commit_http_update_guarded(rt, key.clone(), new, Some(expected), None, fence)
            .await
            .map_err(|e| ApiError::from_store(e, rt, &key.name))?;
        view["metadata"]["resourceVersion"] = stored["metadata"]["resourceVersion"].clone();
        Ok(view)
    }
}

fn definition_moved(store: &Store, snapshot: &ScaleSnapshot) -> bool {
    snapshot.definition.as_ref().is_some_and(|(key, rv)| store.resource_version_of(key) != Some(*rv))
}

fn replica_paths_of(crd: &Value) -> HashMap<String, Option<Vec<String>>> {
    let group = crd.pointer("/spec/group").and_then(Value::as_str).unwrap_or("");
    let mut paths = HashMap::new();
    for version in crd.pointer("/spec/versions").and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = version.get("name").and_then(Value::as_str) else { continue };
        let api_version = if group.is_empty() { name.to_string() } else { format!("{group}/{name}") };
        paths.insert(api_version, ScalePaths::of_version(version).ok().flatten().map(|scale| scale.spec));
    }
    paths
}

fn check_scale_preconditions(
    rt: &ResourceType,
    snapshot: &ScaleSnapshot,
    desired: &Value,
    explicit_rv: Option<&Value>,
) -> Result<(), ApiError> {
    let metadata = meta(desired);
    let key = &snapshot.key;
    let conflict = || ApiError::from_store(StoreError::Conflict, rt, &key.name);
    for (field, expected) in [
        ("name", key.name.as_str()),
        ("namespace", key.namespace.as_str()),
    ] {
        if metadata
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty() && s != expected)
        {
            return Err(ApiError::bad_request(format!(
                "scale metadata.{field} does not match the target"
            )));
        }
    }
    if let Some(uid) = metadata.get("uid").filter(|v| !v.is_null() && *v != "")
        && Some(uid) != meta(&snapshot.object).get("uid")
    {
        return Err(conflict());
    }
    if let Some(rv) = explicit_rv.filter(|v| !v.is_null() && *v != "") {
        let expected = rv
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(|| ApiError::bad_request("invalid resourceVersion"))?;
        if resource_version(&snapshot.object) != Some(expected) {
            return Err(conflict());
        }
    }
    Ok(())
}

fn replicas_of(scale: &Value) -> Result<i64, ApiError> {
    scale
        .pointer("/spec/replicas")
        .and_then(Value::as_i64)
        .filter(|n| (0..=i64::from(i32::MAX)).contains(n))
        .ok_or_else(|| {
            ApiError::bad_request("scale spec.replicas must be a non-negative 32-bit integer")
        })
}

fn scale_data_error(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", message)
}

fn nested<'a>(mut object: &'a Value, path: &[String]) -> Result<Option<&'a Value>, ApiError> {
    for field in path {
        if object.is_null() {
            return Ok(None);
        }
        let fields = object.as_object().ok_or_else(|| {
            scale_data_error(format!(
                "expected an object on scale path .{}",
                path.join(".")
            ))
        })?;
        let Some(value) = fields.get(field) else {
            return Ok(None);
        };
        object = value;
    }
    Ok((!object.is_null()).then_some(object))
}

fn set_nested(mut object: &mut Value, path: &[String], value: Value) -> Result<(), ApiError> {
    for field in path {
        if object.is_null() {
            *object = json!({});
        }
        let fields = object.as_object_mut().ok_or_else(|| {
            scale_data_error(format!(
                "expected an object on scale path .{}",
                path.join(".")
            ))
        })?;
        object = fields.entry(field).or_insert(Value::Null);
    }
    *object = value;
    Ok(())
}

fn custom_replicas(object: &Value, path: &[String]) -> Result<Option<i32>, ApiError> {
    nested(object, path)?
        .map(|replicas| {
            replicas
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(|| {
                    scale_data_error(format!("expected a 32-bit integer at .{}", path.join(".")))
                })
        })
        .transpose()
}

/// The autoscaling/v1 view of a workload or custom resource.
fn project(
    rt: &ResourceType,
    object: &Value,
    paths: Option<&ScalePaths>,
) -> Result<Value, ApiError> {
    let (spec, status, selector) = if let Some(paths) = paths {
        let selector = match &paths.selector {
            Some(path) => nested(object, path)?
                .map(|selector| {
                    selector.as_str().ok_or_else(|| {
                        scale_data_error(format!(
                            "expected a selector string at .{}",
                            path.join(".")
                        ))
                    })
                })
                .transpose()?
                .unwrap_or_default(),
            None => "",
        };
        (
            json!(custom_replicas(object, &paths.spec)?),
            json!(custom_replicas(object, &paths.status)?.unwrap_or_default()),
            selector.to_owned(),
        )
    } else {
        let selector = if rt.group.is_empty() && rt.plural == "replicationcontrollers" {
            object
                .pointer("/spec/selector")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(key, value)| format!("{key}={}", value.as_str().unwrap_or_default()))
                .collect::<Vec<_>>()
                .join(",")
        } else {
            LabelSelector::from_object(object.pointer("/spec/selector"))
                .map(|s| s.to_string())
                .unwrap_or_default()
        };
        let replicas = |path: &str| {
            json!(
                object
                    .pointer(path)
                    .and_then(Value::as_i64)
                    .unwrap_or_default()
            )
        };
        (
            replicas("/spec/replicas"),
            replicas("/status/replicas"),
            selector,
        )
    };
    let metadata = meta(object);
    Ok(json!({
        "kind": "Scale",
        "apiVersion": "autoscaling/v1",
        "metadata": {
            "name": metadata.get("name"),
            "namespace": metadata.get("namespace"),
            "uid": metadata.get("uid"),
            "resourceVersion": metadata.get("resourceVersion"),
            "creationTimestamp": metadata.get("creationTimestamp"),
        },
        "spec": {"replicas": spec},
        "status": {"replicas": status, "selector": selector},
    }))
}
