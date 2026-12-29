//! `certificates.k8s.io` ClusterTrustBundles and PodCertificateRequests
//! (served in v1 and v1beta1) and the pod's `podCertificate` /
//! `clusterTrustBundle` projected volume sources: validation as upstream
//! 1.37 does it (`pkg/apis/certificates/validation`, `pkg/apis/core/
//! validation`). As upstream, a request's pod, service account and node
//! are only checked when a node makes it: here nodes ask through their
//! agent connection, and the hub fills those in from the store
//! (`agent::hub::create_pcr`). See docs/specs/09-pod-certificates.md.

use std::collections::BTreeMap;

use base64::Engine;
use serde_json::{Value, json};

use super::cel::lib::{is_dns1123_label, is_dns1123_subdomain};
use super::registry::ResourceType;
use super::x509;

pub const GROUP: &str = "certificates.k8s.io";
pub const MIN_MAX_EXPIRATION: i64 = 3600;
pub const MAX_MAX_EXPIRATION: i64 = 91 * 24 * 3600;
pub const KUBERNETES_MAX_MAX_EXPIRATION: i64 = 24 * 3600;
pub const DEFAULT_MAX_EXPIRATION: i64 = 86400;
const MAX_TRUST_BUNDLE: usize = 1024 * 1024;
const MAX_KEY_FIELD: usize = 10 * 1024;
const MAX_CHAIN: usize = 100 * 1024;
const MAX_ANNOTATIONS: usize = 256 * 1024;
pub const KEY_TYPES: &[&str] = &["RSA3072", "RSA4096", "ECDSAP256", "ECDSAP384", "ECDSAP521", "ED25519"];

fn s<'a>(v: &'a Value, ptr: &str) -> &'a str {
    v.pointer(ptr).and_then(Value::as_str).unwrap_or_default()
}

fn required(path: &str) -> String {
    format!("{path}: Required value")
}

fn invalid(path: &str, value: &str, msg: &str) -> String {
    format!("{path}: Invalid value: \"{value}\": {msg}")
}

fn b64(v: &Value, ptr: &str) -> Result<Vec<u8>, String> {
    match v.pointer(ptr).and_then(Value::as_str) {
        None | Some("") => Ok(Vec::new()),
        Some(text) => base64::engine::general_purpose::STANDARD
            .decode(text)
            .map_err(|_| format!("{}: Invalid value: must be base64", ptr.trim_start_matches('/').replace('/', "."))),
    }
}

/// Whether `rt` is one of the types served in two versions here.
pub fn versioned(rt: &ResourceType) -> bool {
    rt.group == GROUP && matches!(rt.plural.as_str(), "clustertrustbundles" | "podcertificaterequests")
}

pub(super) fn is_csr(rt: &ResourceType) -> bool {
    rt.group == GROUP && rt.plural == "certificatesigningrequests"
}

/// Only the authenticated requester can supply identity, even after mutation.
/// Later metadata edits and approval/status writes retain the original request.
pub(super) fn prepare_csr(obj: &mut Value, old: Option<&Value>, user: Option<&super::rbac::UserInfo>) -> Result<(), String> {
    if let Some(old) = old {
        obj["spec"] = old["spec"].clone();
        obj["metadata"]["generation"] = old["metadata"]["generation"].clone();
    } else {
        let spec = obj.get_mut("spec").and_then(Value::as_object_mut).ok_or_else(|| required("spec"))?;
        for field in ["username", "uid", "groups", "extra"] {
            spec.remove(field);
        }
        if let Some(user) = user {
            spec.insert("username".into(), json!(user.username));
            if !user.uid.is_empty() {
                spec.insert("uid".into(), json!(user.uid));
            }
            if !user.groups.is_empty() {
                spec.insert("groups".into(), json!(user.groups));
            }
            if !user.extra.is_empty() {
                spec.insert("extra".into(), json!(user.extra));
            }
        }
        obj["status"] = json!({});
    }
    Ok(())
}

/// The approval endpoint owns decisions, while signers publish certificates
/// through status. Neither endpoint may undo a terminal condition.
pub(super) fn prepare_csr_status(obj: &mut Value, old: &Value, approval: bool) -> Result<(), String> {
    use super::controllers::util;
    if !obj["status"].is_null() && !obj["status"].is_object() {
        return Err("status: expected an object".into());
    }
    let mut conditions = match obj.pointer("/status/conditions") {
        Some(Value::Array(values)) => values.clone(),
        None | Some(Value::Null) => Vec::new(),
        _ => return Err("status.conditions: expected a list".into()),
    };
    if approval {
        obj["status"] = old.get("status").filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({}));
        obj["status"].as_object_mut().unwrap().remove("conditions");
    } else if !s(old, "/status/certificate").is_empty() && obj["status"]["certificate"] != old["status"]["certificate"] {
        return Err("status.certificate: cannot replace an issued certificate".into());
    } else if obj["status"]["certificate"] != old["status"]["certificate"] && !obj["status"]["certificate"].is_null() {
        if !obj["status"]["certificate"].is_string() {
            return Err("status.certificate: expected base64 data".into());
        }
        let bytes = b64(obj, "/status/certificate")?;
        if !bytes.is_empty() {
            let invalid = || "status.certificate: expected a PEM certificate chain".to_string();
            let pem = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
            let blocks = x509::pem_blocks(pem).map_err(|_| invalid())?;
            if blocks.is_empty() || blocks.iter().any(|block| {
                let der = rustls::pki_types::CertificateDer::from(block.der.as_slice());
                block.label != "CERTIFICATE" || block.has_headers || rustls::server::ParsedCertificate::try_from(&der).is_err()
            }) {
                return Err(invalid());
            }
        }
    }
    let now = util::rfc3339(util::now());
    let mut seen = std::collections::BTreeSet::new();
    for condition in &mut conditions {
        let kind = s(condition, "/type").to_owned();
        if kind.is_empty() || !seen.insert(kind.clone()) {
            return Err("status.conditions: condition types must be nonempty and unique".into());
        }
        let prior = util::condition(old, &kind);
        if !approval && matches!(kind.as_str(), "Approved" | "Denied") {
            *condition = prior.ok_or_else(|| format!("status.conditions: {kind} requires approval"))?.clone();
            continue;
        }
        if matches!(kind.as_str(), "Approved" | "Denied" | "Failed") && condition["status"] != "True" {
            return Err(format!("status.conditions: {kind} must have status True"));
        }
        if !matches!(s(condition, "/status"), "True" | "False" | "Unknown") {
            return Err(format!("status.conditions: invalid status for {kind}"));
        }
        if condition["lastUpdateTime"].is_null() {
            condition["lastUpdateTime"] = json!(now);
        }
        if condition["lastTransitionTime"].is_null() {
            condition["lastTransitionTime"] = prior.filter(|p| p["status"] == condition["status"])
                .and_then(|p| p.get("lastTransitionTime")).cloned().unwrap_or_else(|| json!(now));
        }
    }
    if seen.contains("Approved") && seen.contains("Denied") {
        return Err("status.conditions: Approved and Denied are mutually exclusive".into());
    }
    for kind in ["Approved", "Denied", "Failed"] {
        if !seen.contains(kind) && util::condition(old, kind).is_some() {
            return Err(format!("status.conditions: cannot remove {kind}"));
        }
    }
    if !conditions.is_empty() {
        obj["status"]["conditions"] = Value::Array(conditions);
    }
    Ok(())
}

pub(super) const CLIENT_SIGNER: &str = "kubernetes.io/kube-apiserver-client";

/// Directly issue only short-lived client credentials with a verified key.
/// Unsupported profiles remain available to an external signer.
pub(super) fn issue_client(ca: &super::tls::ClientCa, csr: &mut Value) -> anyhow::Result<()> {
    use super::controllers::util;
    if s(csr, "/spec/signerName") != CLIENT_SIGNER || !s(csr, "/status/certificate").is_empty()
        || !util::condition_true(csr, "Approved") || ["Denied", "Failed"].iter().any(|t| util::condition(csr, t).is_some())
    {
        return Ok(());
    }
    let Some(usages) = csr["spec"]["usages"].as_array() else { return Ok(()) };
    if !usages.iter().any(|v| v == "client auth") || !usages.iter().any(|v| v == "digital signature")
        || usages.iter().any(|v| !matches!(v.as_str(), Some("client auth" | "digital signature" | "key encipherment")))
    {
        return Ok(());
    }
    let lifetime = match csr["spec"].get("expirationSeconds") {
        Some(v) => match v.as_i64() {
            Some(seconds @ 600..) => seconds.min(3600),
            _ => return Ok(()),
        },
        None => 3600,
    };
    let Ok(request) = b64(csr, "/spec/request") else { return Ok(()) };
    if request.len() > MAX_KEY_FIELD {
        return Ok(());
    }
    let Ok(pem) = std::str::from_utf8(&request) else { return Ok(()) };
    let Ok(blocks) = x509::pem_blocks(pem) else { return Ok(()) };
    let [block] = blocks.as_slice() else { return Ok(()) };
    if block.label != "CERTIFICATE REQUEST" || block.has_headers
        || !pem.trim().starts_with("-----BEGIN CERTIFICATE REQUEST-----") || !pem.trim().ends_with("-----END CERTIFICATE REQUEST-----")
    {
        return Ok(());
    }
    if let Some(cert) = ca.sign_client_request(&block.der, lifetime, usages.iter().any(|v| v == "key encipherment"))? {
        csr["status"]["certificate"] = json!(base64::engine::general_purpose::STANDARD.encode(cert));
    }
    Ok(())
}

/// Serve the requested apiVersion, the typed PCR status, and the PCR spec
/// fields supported in that version.
pub fn serve_as(rt: &ResourceType, mut obj: Value) -> Value {
    if !versioned(rt) {
        return obj;
    }
    if let Some(m) = obj.as_object_mut() {
        m.insert("apiVersion".into(), json!(rt.api_version()));
        if rt.plural == "podcertificaterequests" && m.get("status").is_none_or(Value::is_null) {
            // The upstream status is a struct, so even a fresh request has
            // a parent object for JSON Patch operations on status fields.
            m.insert("status".into(), json!({}));
        }
    }
    if rt.version == "v1" && rt.plural == "podcertificaterequests" {
        if let Some(spec) = obj.get_mut("spec").and_then(Value::as_object_mut) {
            spec.remove("pkixPublicKey");
            spec.remove("proofOfPossession");
        }
    }
    obj
}

/// Whether `signer` is reserved by the Kubernetes project.
pub fn is_kubernetes_signer(signer: &str) -> bool {
    let host = signer.split('/').next().unwrap_or_default();
    host == "kubernetes.io" || host.ends_with(".kubernetes.io")
}

/// `ValidateSignerName`: `example.com/path`.
pub fn signer_name_errors(path: &str, signer: &str) -> Vec<String> {
    if signer.is_empty() {
        return vec![required(path)];
    }
    let segments: Vec<&str> = signer.split('/').collect();
    if segments.len() != 2 {
        return vec![invalid(path, signer, "must be a fully qualified domain and path of the form 'example.com/signer-name'")];
    }
    let mut errs = Vec::new();
    if segments[0].len() > 253 {
        errs.push(format!("{path}: Too long: may not be more than 253 bytes"));
    }
    let domain: Vec<&str> = segments[0].split('.').collect();
    if let Some((lbl, e)) = domain.iter().find_map(|l| is_dns1123_label(l).into_iter().next().map(|e| (l, e))) {
        errs.push(invalid(path, segments[0], &format!("validating label \"{lbl}\": {e}")));
    }
    if domain.len() < 2 {
        errs.push(invalid(path, segments[0], "should be a domain with at least two segments separated by dots"));
    }
    if let Some((lbl, e)) = segments[1].split('.').find_map(|l| is_dns1123_subdomain(l).into_iter().next().map(|e| (l, e))) {
        errs.push(invalid(path, segments[1], &format!("validating label \"{lbl}\": {e}")));
    }
    let max = 253 + 253 + 63 + 1 + 1;
    if signer.len() > max {
        errs.push(format!("{path}: Too long: may not be more than {max} bytes"));
    }
    errs
}

/// `ValidateClusterTrustBundleName`.
fn ctb_name_errors(name: &str, signer: &str) -> Vec<String> {
    if signer.is_empty() {
        if name.contains(':') {
            return vec!["ClusterTrustBundle without signer name must not have \":\" in its name".into()];
        }
        return is_dns1123_subdomain(name);
    }
    let prefix = format!("{}:", signer.replace('/', ":"));
    match name.strip_prefix(&prefix) {
        Some(rest) => is_dns1123_subdomain(rest),
        None => vec![format!("ClusterTrustBundle for signerName {signer} must be named with prefix {prefix}")],
    }
}

/// `IsDomainPrefixedKey` over the keys, and the annotations size limit.
fn user_annotation_errors(path: &str, annotations: Option<&Value>) -> Vec<String> {
    let Some(map) = annotations.and_then(Value::as_object) else { return Vec::new() };
    let mut errs = Vec::new();
    let mut size = 0;
    for (k, v) in map {
        size += k.len() + v.as_str().map(str::len).unwrap_or_default();
        let key = k.to_lowercase();
        let ok = match key.split_once('/') {
            Some((prefix, name)) => {
                is_dns1123_subdomain(prefix).is_empty()
                    && !name.is_empty()
                    && name.len() <= 63
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    && name.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && name.ends_with(|c: char| c.is_ascii_alphanumeric())
            }
            None => false,
        };
        if !ok {
            errs.push(invalid(&format!("{path}[{k}]"), k, "must be a domain-prefixed key (such as \"acme.io/foo\")"));
        }
    }
    if size > MAX_ANNOTATIONS {
        errs.push(format!("{path}: Too long: may not be more than {MAX_ANNOTATIONS} bytes"));
    }
    errs
}

/// `ValidateLocalNonReservedPath`.
fn local_path_errors(path: &str, target: &str) -> Vec<String> {
    let mut errs = Vec::new();
    if target.starts_with('/') {
        errs.push(invalid(path, target, "must be a relative path"));
    }
    if target.split('/').any(|seg| seg == "..") {
        errs.push(invalid(path, target, "must not contain '..'"));
    } else if target.starts_with("..") {
        errs.push(invalid(path, target, "must not start with '..'"));
    }
    errs
}

/// Field errors for a ClusterTrustBundle or PodCertificateRequest create
/// (`old` is `None`) or update (not `/status`).
pub fn validate(kind: &str, obj: &Value, old: Option<&Value>) -> Vec<String> {
    match kind {
        "ClusterTrustBundle" => validate_ctb(obj, old),
        "PodCertificateRequest" => match old {
            None => validate_pcr_create(obj),
            Some(old) if old.get("spec") != obj.get("spec") => {
                vec!["spec: Invalid value: \"object\": field is immutable".into()]
            }
            Some(_) => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn validate_ctb(obj: &Value, old: Option<&Value>) -> Vec<String> {
    let mut errs = Vec::new();
    let name = s(obj, "/metadata/name");
    let signer = s(obj, "/spec/signerName");
    for msg in ctb_name_errors(name, signer) {
        errs.push(invalid("metadata.name", name, &msg));
    }
    if !signer.is_empty() {
        errs.extend(signer_name_errors("spec.signerName", signer));
    }
    let bundle = s(obj, "/spec/trustBundle");
    let unchanged = old.is_some_and(|o| s(o, "/spec/trustBundle") == bundle);
    if !unchanged {
        errs.extend(trust_bundle_errors("spec.trustBundle", bundle));
    }
    if let Some(old) = old {
        if s(old, "/spec/signerName") != signer {
            errs.push(invalid("spec.signerName", signer, "field is immutable"));
        }
    }
    errs
}

fn trust_bundle_errors(path: &str, bundle: &str) -> Vec<String> {
    if bundle.len() > MAX_TRUST_BUNDLE {
        return vec![format!("{path}: Too long: may not be more than {MAX_TRUST_BUNDLE} bytes")];
    }
    let bad = |msg: String| format!("{path}: Invalid value: \"<value omitted>\": {msg}");
    let blocks = match x509::pem_blocks(bundle) {
        Ok(b) => b,
        Err(e) => return vec![bad(e)],
    };
    let mut errs = Vec::new();
    let mut seen: BTreeMap<Vec<u8>, Vec<usize>> = BTreeMap::new();
    for (i, b) in blocks.iter().enumerate() {
        if b.label != "CERTIFICATE" {
            errs.push(bad(format!("entry {i} has bad block type: {}", b.label)));
        } else if b.has_headers {
            errs.push(bad(format!("entry {i} has PEM block headers")));
        } else {
            match x509::parse_certificate(&b.der) {
                Err(_) => errs.push(bad(format!("entry {i} does not parse as X.509"))),
                Ok(c) if !c.is_ca => errs.push(bad(format!("entry {i} does not have the CA bit set"))),
                Ok(_) => seen.entry(b.der.clone()).or_default().push(i),
            }
        }
    }
    if !errs.is_empty() {
        return errs;
    }
    if seen.is_empty() {
        errs.push(bad("at least one trust anchor must be provided".into()));
    }
    for indices in seen.values().filter(|i| i.len() > 1) {
        errs.push(bad(format!("duplicate trust anchor (indices {indices:?})")));
    }
    errs
}

/// Default `spec.maxExpirationSeconds` (86400) on create.
pub fn default_pcr(obj: &mut Value) {
    if obj.pointer("/spec/maxExpirationSeconds").is_none_or(Value::is_null) {
        if let Some(spec) = obj.get_mut("spec").and_then(Value::as_object_mut) {
            spec.insert("maxExpirationSeconds".into(), json!(DEFAULT_MAX_EXPIRATION));
        }
    }
}

/// The public key a PodCertificateRequest asks a certificate for.
pub fn pcr_public_key(obj: &Value) -> Result<x509::PublicKey, String> {
    let stub = b64(obj, "/spec/stubPKCS10Request")?;
    if !stub.is_empty() {
        return x509::verify_csr(&stub);
    }
    x509::parse_spki(&b64(obj, "/spec/pkixPublicKey")?)
}

fn validate_pcr_create(obj: &Value) -> Vec<String> {
    let mut errs = Vec::new();
    let signer = s(obj, "/spec/signerName");
    errs.extend(signer_name_errors("spec.signerName", signer));
    errs.extend(user_annotation_errors("spec.unverifiedUserAnnotations", obj.pointer("/spec/unverifiedUserAnnotations")));
    for (field, subdomain) in [("podName", true), ("serviceAccountName", true), ("nodeName", true)] {
        let v = s(obj, &format!("/spec/{field}"));
        let msgs = if subdomain { is_dns1123_subdomain(v) } else { Vec::new() };
        for m in msgs {
            errs.push(invalid(&format!("spec.{field}"), v, &m));
        }
    }
    for field in ["podUID", "serviceAccountUID", "nodeUID"] {
        let v = s(obj, &format!("/spec/{field}"));
        if v.is_empty() {
            errs.push(invalid(&format!("spec.{field}"), v, "must not be empty"));
        } else if v.len() > 128 {
            errs.push(format!("spec.{field}: Too long: may not be more than 128 bytes"));
        }
    }
    let Some(max) = obj.pointer("/spec/maxExpirationSeconds").and_then(Value::as_i64) else {
        errs.push("spec.maxExpirationSeconds: Required value: must be set".into());
        return errs;
    };
    let ceiling = if is_kubernetes_signer(signer) { KUBERNETES_MAX_MAX_EXPIRATION } else { MAX_MAX_EXPIRATION };
    if !(MIN_MAX_EXPIRATION..=ceiling).contains(&max) {
        errs.push(format!("spec.maxExpirationSeconds: Invalid value: {max}: must be in the range [{MIN_MAX_EXPIRATION}, {ceiling}]"));
    }
    let (stub, pkix, pop) = match (b64(obj, "/spec/stubPKCS10Request"), b64(obj, "/spec/pkixPublicKey"), b64(obj, "/spec/proofOfPossession")) {
        (Ok(a), Ok(b), Ok(c)) => (a, b, c),
        (a, b, c) => {
            errs.extend([a.err(), b.err(), c.err()].into_iter().flatten());
            return errs;
        }
    };
    let key_ok = |k: &x509::PublicKey, path: &str| -> Option<String> {
        match k.key_type {
            x509::KeyType::Rsa(bits) if bits != 3072 && bits != 4096 => {
                Some(invalid(path, &format!("{bits}-bit modulus"), "RSA keys must have modulus size 3072 or 4096"))
            }
            _ => None,
        }
    };
    match (stub.is_empty(), pkix.is_empty(), pop.is_empty()) {
        (false, true, true) => {
            if stub.len() > MAX_KEY_FIELD {
                errs.push(format!("spec.stubPKCS10Request: Too long: may not be more than {MAX_KEY_FIELD} bytes"));
                return errs;
            }
            match x509::verify_csr(&stub) {
                Ok(k) => errs.extend(key_ok(&k, "spec.stubPKCS10Request")),
                Err(e) => errs.push(format!("spec.stubPKCS10Request: Invalid value: must be a valid PKCS#10 CSR with a valid signature: {e}")),
            }
        }
        (true, false, false) => {
            if pkix.len() > MAX_KEY_FIELD || pop.len() > MAX_KEY_FIELD {
                errs.push(format!("spec.pkixPublicKey: Too long: may not be more than {MAX_KEY_FIELD} bytes"));
                return errs;
            }
            match x509::parse_spki(&pkix) {
                Ok(k) => {
                    errs.extend(key_ok(&k, "spec.pkixPublicKey"));
                    if let Err(e) = x509::verify_proof_of_possession(&k, s(obj, "/spec/podUID"), &pop) {
                        errs.push(format!("spec.proofOfPossession: Invalid value: {e}"));
                    }
                }
                Err(e) => errs.push(format!("spec.pkixPublicKey: Invalid value: must be a valid PKIX-serialized public key: {e}")),
            }
        }
        _ => errs.push("spec: Invalid value: exactly one of (stubPKCS10Request) or (pkixPublicKey, proofOfPossession) must be set".into()),
    }
    errs
}

fn time(v: &Value, ptr: &str) -> Option<i64> {
    v.pointer(ptr).and_then(Value::as_str).and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp())
}

fn terminal(obj: &Value) -> Option<String> {
    obj.pointer("/status/conditions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|c| matches!(s(c, "/type"), "Issued" | "Denied" | "Failed") && s(c, "/status") == "True")
        .map(|c| s(c, "/type").to_string())
}

/// The issued condition of `pcr`, if any: `Ok(Some(chain))`; Denied or
/// Failed: `Err(reason: message)`.
pub fn pcr_outcome(pcr: &Value) -> Result<Option<String>, String> {
    match terminal(pcr).as_deref() {
        Some("Issued") => Ok(Some(s(pcr, "/status/certificateChain").to_string())),
        Some(t) => {
            let c = pcr
                .pointer("/status/conditions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|c| s(c, "/type") == t)
                .cloned()
                .unwrap_or_default();
            Err(format!("{t}: {}: {}", s(&c, "/reason"), s(&c, "/message")))
        }
        None => Ok(None),
    }
}

/// `ValidatePodCertificateRequestStatusUpdate`; `now` in Unix seconds.
pub fn validate_pcr_status(new: &Value, old: &Value, now: i64) -> Vec<String> {
    let mut errs = Vec::new();
    let conds: Vec<&Value> = new.pointer("/status/conditions").and_then(Value::as_array).into_iter().flatten().collect();
    let mut known = 0;
    for (i, c) in conds.iter().enumerate() {
        let t = s(c, "/type");
        if matches!(t, "Issued" | "Denied" | "Failed") {
            known += 1;
            if known > 1 {
                errs.push(invalid(&format!("status.conditions[{i}].type"), t, "There may be at most one condition with type \"Issued\", \"Denied\", or \"Failed\""));
            }
            if s(c, "/status") != "True" {
                errs.push(format!("status.conditions[{i}].status: Unsupported value: \"{}\": supported values: \"True\"", s(c, "/status")));
            }
        } else {
            errs.push(format!("status.conditions[{i}].type: Unsupported value: \"{t}\": supported values: \"Issued\", \"Denied\", \"Failed\""));
        }
        let reason = s(c, "/reason");
        let reason_ok = reason.starts_with(|ch: char| ch.is_ascii_alphabetic())
            && reason.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | ',' | ':'))
            && !reason.ends_with([',', ':']);
        if !reason_ok {
            errs.push(invalid(&format!("status.conditions[{i}].reason"), reason, "a condition reason must start with alphabetic character, optionally followed by a string of alphanumeric characters or '_,:', and must end with an alphanumeric character or '_'"));
        }
        if time(c, "/lastTransitionTime").is_none() {
            errs.push(required(&format!("status.conditions[{i}].lastTransitionTime")));
        }
    }
    if !errs.is_empty() {
        return errs;
    }
    let status = |o: &Value| o.get("status").cloned().filter(|v| !v.is_null()).unwrap_or_else(|| json!({}));
    if terminal(old).is_some() {
        if status(new) != status(old) {
            errs.push("status: Invalid value: immutable after PodCertificateRequest is issued, denied, or failed".into());
        }
        return errs;
    }
    match terminal(new).as_deref() {
        Some("Denied" | "Failed") => {
            if status(new) != json!({"conditions": new.pointer("/status/conditions").cloned().unwrap_or_default()}) {
                errs.push("status: Invalid value: non-condition status fields must be empty when denying or failing the PodCertificateRequest".into());
            }
            errs
        }
        Some(_) => issued_errors(new, old, now),
        None => {
            if status(new) != status(old) {
                errs.push("status: Invalid value: status is immutable unless transitioning to \"Issued\", \"Denied\", or \"Failed\"".into());
            }
            errs
        }
    }
}

fn issued_errors(new: &Value, old: &Value, now: i64) -> Vec<String> {
    let chain_path = "status.certificateChain";
    let chain = s(new, "/status/certificateChain");
    let bad = |msg: &str| vec![format!("{chain_path}: Invalid value: \"<value omitted>\": {msg}")];
    if chain.len() > MAX_CHAIN {
        return vec![format!("{chain_path}: Too long: may not be more than {MAX_CHAIN} bytes")];
    }
    let Ok(blocks) = x509::pem_blocks(chain) else { return bad("issued certificate chain must consist entirely of CERTIFICATE PEM blocks") };
    let Some(leaf_block) = blocks.first() else { return bad("issued certificate chain must contain at least one certificate") };
    if blocks.iter().any(|b| b.label != "CERTIFICATE") {
        return bad("issued certificate chain must consist entirely of CERTIFICATE PEM blocks");
    }
    let Ok(leaf) = x509::parse_certificate(&leaf_block.der) else { return bad("leaf certificate does not parse as valid X.509") };
    match pcr_public_key(old) {
        Ok(k) if k.spki == leaf.public_key.spki => {}
        Ok(_) => return bad("leaf certificate was not issued to the requested public key"),
        Err(e) => return vec![format!("spec: Invalid value: {e}")],
    }
    let mut errs = Vec::new();
    let (nb, na, br) = (time(new, "/status/notBefore"), time(new, "/status/notAfter"), time(new, "/status/beginRefreshAt"));
    if nb.is_none() {
        errs.push("status.notBefore: Required value: must be present and consistent with the issued certificate".into());
    }
    if na.is_none() {
        errs.push("status.notAfter: Required value: must be present and consistent with the issued certificate".into());
    }
    if br.is_none() {
        errs.push("status.beginRefreshAt: Required value: must be present and in the range [notbefore+10min, notafter-10min]".into());
    }
    let (Some(nb), Some(na), Some(br)) = (nb, na, br) else { return errs };
    if nb != leaf.not_before {
        return vec!["status.notBefore: Invalid value: must be set to the NotBefore time encoded in the leaf certificate".into()];
    }
    if (nb - now).abs() > 300 {
        return vec!["status.notBefore: Invalid value: must be set to within 5 minutes of kube-apiserver's current time".into()];
    }
    if na != leaf.not_after {
        return vec!["status.notAfter: Invalid value: must be set to the NotAfter time encoded in the leaf certificate".into()];
    }
    let lifetime = leaf.not_after - leaf.not_before;
    let max = new.pointer("/spec/maxExpirationSeconds").and_then(Value::as_i64).unwrap_or(DEFAULT_MAX_EXPIRATION);
    if lifetime < 3600 {
        return bad("leaf certificate lifetime must be >= 1 hour");
    }
    if lifetime > max {
        return bad(&format!("leaf certificate lifetime must be <= spec.maxExpirationSeconds ({max})"));
    }
    if br < nb + 600 {
        return vec!["status.beginRefreshAt: Invalid value: must be at least 10 minutes after status.notBefore".into()];
    }
    if br > na - 600 {
        return vec!["status.beginRefreshAt: Invalid value: must be at least 10 minutes before status.notAfter".into()];
    }
    if blocks[1..].iter().any(|b| x509::parse_certificate(&b.der).is_err()) {
        return bad("intermediate certificate does not parse as valid X.509");
    }
    errs
}

/// Errors in the pod's `podCertificate` and `clusterTrustBundle` projected
/// volume sources (`validateProjectionSources`), and duplicate paths among
/// all of a projected volume's sources.
pub fn projection_errors(pod: &Value) -> Vec<String> {
    let mut errs = Vec::new();
    for (vi, vol) in pod.pointer("/spec/volumes").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let Some(sources) = vol.pointer("/projected/sources").and_then(Value::as_array) else { continue };
        let vpath = format!("spec.volumes[{vi}].projected");
        let mut paths: Vec<String> = Vec::new();
        let mut add_path = |errs: &mut Vec<String>, p: &str| {
            if paths.iter().any(|x| x == p) {
                errs.push(invalid(&vpath, p, "conflicting duplicate paths"));
            } else {
                paths.push(p.to_string());
            }
        };
        for (i, src) in sources.iter().enumerate() {
            let spath = format!("{vpath}.sources[{i}]");
            let kinds = ["secret", "downwardAPI", "configMap", "serviceAccountToken", "clusterTrustBundle", "podCertificate"];
            if kinds.iter().filter(|k| src.get(**k).is_some_and(|v| !v.is_null())).count() > 1 {
                errs.push(format!("{spath}: Forbidden: may not specify more than 1 volume type per source"));
            }
            if let Some(ctb) = src.get("clusterTrustBundle").filter(|v| !v.is_null()) {
                let p = format!("{spath}.clusterTrustBundle");
                let name = ctb.get("name").and_then(Value::as_str);
                let signer = ctb.get("signerName").and_then(Value::as_str);
                match (name, signer) {
                    (Some(_), Some(_)) => errs.push(invalid(&p, "", "only one of name and signerName may be used")),
                    (Some(name), None) => {
                        if name.is_empty() {
                            errs.push(format!("{p}.name: Required value: must be a valid object name"));
                        }
                        let signer = name.rfind(':').map(|at| name[..at].replace(':', "/")).unwrap_or_default();
                        for m in ctb_name_errors(name, &signer) {
                            errs.push(invalid(&format!("{p}.name"), name, &format!("not a valid clustertrustbundlename: {m}")));
                        }
                        if ctb.get("labelSelector").is_some_and(|v| !v.is_null()) {
                            errs.push(invalid(&format!("{p}.labelSelector"), "", "labelSelector must be unset if name is specified"));
                        }
                    }
                    (None, Some(signer)) => {
                        errs.extend(signer_name_errors(&format!("{p}.signerName"), signer));
                        if let Some(selector) = ctb.get("labelSelector").filter(|value| !value.is_null()) {
                            super::validation::validate_label_selector(selector, &format!("{p}.labelSelector"), &mut errs);
                        }
                    }
                    (None, None) => errs.push(format!("{p}: Required value: either name or signerName must be specified")),
                }
                let path = s(ctb, "/path");
                if path.is_empty() {
                    errs.push(required(&format!("{p}.path")));
                }
                errs.extend(local_path_errors(&format!("{p}.path"), path));
                add_path(&mut errs, path);
            }
            if let Some(pc) = src.get("podCertificate").filter(|v| !v.is_null()) {
                let p = format!("{spath}.podCertificate");
                let signer = s(pc, "/signerName");
                errs.extend(signer_name_errors(&format!("{p}.signerName"), signer));
                errs.extend(user_annotation_errors(&format!("{p}.userAnnotations"), pc.get("userAnnotations")));
                let kt = s(pc, "/keyType");
                if !KEY_TYPES.contains(&kt) {
                    let supported = KEY_TYPES.iter().map(|k| format!("\"{k}\"")).collect::<Vec<_>>().join(", ");
                    errs.push(format!("{p}.keyType: Unsupported value: \"{kt}\": supported values: {supported}"));
                }
                if let Some(max) = pc.get("maxExpirationSeconds").and_then(Value::as_i64) {
                    if max < MIN_MAX_EXPIRATION {
                        errs.push(format!("{p}.maxExpirationSeconds: Invalid value: {max}: if provided, maxExpirationSeconds must be >= 3600"));
                    }
                    let ceiling = if is_kubernetes_signer(signer) { KUBERNETES_MAX_MAX_EXPIRATION } else { MAX_MAX_EXPIRATION };
                    if max > ceiling {
                        errs.push(format!("{p}.maxExpirationSeconds: Invalid value: {max}: if provided, maxExpirationSeconds must be <= {ceiling}"));
                    }
                }
                let mut n = 0;
                for field in ["credentialBundlePath", "keyPath", "certificateChainPath"] {
                    let path = s(pc, &format!("/{field}"));
                    if path.is_empty() {
                        continue;
                    }
                    n += 1;
                    errs.extend(local_path_errors(&format!("{p}.{field}"), path));
                    add_path(&mut errs, path);
                }
                if n == 0 {
                    errs.push(format!("{p}: Required value: specify at least one of credentialBundlePath, keyPath, and certificateChainPath"));
                }
            }
            for (kind, field) in [("secret", "items"), ("configMap", "items"), ("downwardAPI", "items")] {
                for item in src.pointer(&format!("/{kind}/{field}")).and_then(Value::as_array).into_iter().flatten() {
                    add_path(&mut errs, s(item, "/path"));
                }
            }
            if let Some(tok) = src.get("serviceAccountToken").filter(|v| !v.is_null()) {
                add_path(&mut errs, s(tok, "/path"));
            }
        }
    }
    errs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ca_pem(alg: &'static rcgen::SignatureAlgorithm) -> (String, rcgen::Certificate, rcgen::KeyPair) {
        let key = rcgen::KeyPair::generate_for(alg).unwrap();
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let c = p.self_signed(&key).unwrap();
        (c.pem(), c, key)
    }

    #[test]
    fn csr_local_signer_rejects_privileged_or_unverified_requests() -> anyhow::Result<()> {
        use base64::engine::general_purpose::STANDARD;
        let ca = super::super::tls::ClientCa::derive([7; 32])?;
        let key = rcgen::KeyPair::generate()?;
        let mut params = rcgen::CertificateParams::default();
        params.distinguished_name.push(rcgen::DnType::CommonName, "alice");
        let valid = params.serialize_request(&key)?;
        let profile = json!({
            "spec":{"signerName":CLIENT_SIGNER,"request":STANDARD.encode(valid.pem()?),"usages":["client auth","digital signature"]},
            "status":{"conditions":[{"type":"Approved","status":"True"}]}
        });
        let unsigned = |mut obj: Value| {
            issue_client(&ca, &mut obj).unwrap();
            assert!(obj["status"]["certificate"].is_null());
        };
        for condition in ["Denied", "Failed"] {
            let mut obj = profile.clone();
            obj["status"]["conditions"].as_array_mut().unwrap().push(json!({"type":condition,"status":"True"}));
            unsigned(obj);
        }
        for (field, value) in [
            ("usages", json!(["digital signature","client auth","server auth"])),
            ("signerName", json!("example.org/custom")), ("expirationSeconds", json!(599)),
        ] {
            let mut obj = profile.clone();
            obj["spec"][field] = value;
            unsigned(obj);
        }
        let mut corrupted = valid.der().to_vec();
        *corrupted.last_mut().unwrap() ^= 1;
        let mut group = params.clone();
        group.distinguished_name.push(rcgen::DnType::OrganizationName, "system:masters");
        let mut system = params.clone();
        system.distinguished_name.push(rcgen::DnType::CommonName, "system:node:worker");
        let mut extension = params;
        extension.subject_alt_names.push(rcgen::SanType::DnsName("worker".try_into()?));
        for request in [
            x509::pem_encode("CERTIFICATE REQUEST", &corrupted), group.serialize_request(&key)?.pem()?,
            system.serialize_request(&key)?.pem()?, extension.serialize_request(&key)?.pem()?,
        ] {
            let mut obj = profile.clone();
            obj["spec"]["request"] = json!(STANDARD.encode(request));
            unsigned(obj);
        }
        let mut control = profile;
        issue_client(&ca, &mut control)?;
        assert!(!s(&control, "/status/certificate").is_empty());
        Ok(())
    }

    #[test]
    fn csr_status_requires_certificate_pem_and_valid_conditions() {
        use base64::engine::general_purpose::STANDARD;
        let old = json!({"status":{"conditions":[{"type":"Reviewing","status":"Unknown"}]}});
        for status in [
            json!({"conditions":[{"type":"Reviewing","status":"Maybe"}]}),
            json!({"certificate":123}),
            json!({"certificate":"not base64"}),
            json!({"certificate":STANDARD.encode("unparseable")}),
            json!({"certificate":STANDARD.encode(x509::pem_encode("CERTIFICATE", b"invalid"))}),
        ] {
            assert!(prepare_csr_status(&mut json!({"status":status}), &old, false).is_err(), "{status}");
        }
        let mut clear = json!({"status":{"conditions":[]}});
        prepare_csr_status(&mut clear, &old, true).unwrap();
        assert!(clear["status"]["conditions"].as_array().is_none_or(Vec::is_empty));
        let (pem, _, _) = ca_pem(&rcgen::PKCS_ECDSA_P256_SHA256);
        let mut issued = json!({"status":{"certificate":STANDARD.encode(pem)}});
        prepare_csr_status(&mut issued, &old, false).unwrap();
        assert!(prepare_csr_status(&mut old.clone(), &issued, false).is_err());
    }

    #[test]
    fn signer_names() {
        assert!(signer_name_errors("p", "example.com/foo").is_empty());
        assert!(signer_name_errors("p", "podidentity.podcert.ate.dev/identity").is_empty());
        assert!(!signer_name_errors("p", "").is_empty());
        assert!(!signer_name_errors("p", "example/foo").is_empty());
        assert!(!signer_name_errors("p", "example.com/foo/bar").is_empty());
        assert!(!signer_name_errors("p", "Example.com/foo").is_empty());
        assert!(is_kubernetes_signer("kubernetes.io/kube-apiserver-client-pod"));
        assert!(is_kubernetes_signer("x.kubernetes.io/a"));
        assert!(!is_kubernetes_signer("example.com/a"));
    }

    #[test]
    fn trust_bundles() {
        let (a, ..) = ca_pem(&rcgen::PKCS_ECDSA_P256_SHA256);
        let (b, ..) = ca_pem(&rcgen::PKCS_ED25519);
        let ctb = |name: &str, signer: &str, bundle: &str| json!({"metadata": {"name": name}, "spec": {"signerName": signer, "trustBundle": bundle}});
        assert_eq!(validate("ClusterTrustBundle", &ctb("example.com:foo:v1", "example.com/foo", &format!("{a}{b}")), None), Vec::<String>::new());
        assert_eq!(validate("ClusterTrustBundle", &ctb("plain", "", &a), None), Vec::<String>::new());
        let errs = validate("ClusterTrustBundle", &ctb("plain", "example.com/foo", &a), None);
        assert!(errs[0].contains("must be named with prefix example.com:foo:"), "{errs:?}");
        assert!(validate("ClusterTrustBundle", &ctb("a:b", "", &a), None)[0].contains("must not have \":\""));
        assert!(validate("ClusterTrustBundle", &ctb("x", "", &format!("{a}{a}")), None)[0].contains("duplicate trust anchor"));
        assert!(validate("ClusterTrustBundle", &ctb("x", "", ""), None)[0].contains("at least one trust anchor"));
        let leaf_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["a".into()]).unwrap().self_signed(&leaf_key).unwrap().pem();
        assert!(validate("ClusterTrustBundle", &ctb("x", "", &leaf), None)[0].contains("CA bit"));
        let key = x509::pem_encode("PRIVATE KEY", b"x");
        assert!(validate("ClusterTrustBundle", &ctb("x", "", &key), None)[0].contains("bad block type"));
        // signerName is immutable.
        let old = ctb("example.com:foo:v1", "example.com/foo", &a);
        let mut new = old.clone();
        new["spec"]["signerName"] = json!("example.com/bar");
        assert!(validate("ClusterTrustBundle", &new, Some(&old)).iter().any(|e| e.contains("immutable")));
    }

    fn pcr(stub: &[u8]) -> Value {
        json!({"metadata": {"name": "p", "namespace": "ns"}, "spec": {
            "signerName": "example.com/foo", "podName": "web", "podUID": "pod-uid",
            "serviceAccountName": "default", "serviceAccountUID": "sa-uid",
            "nodeName": "n1", "nodeUID": "node-uid", "maxExpirationSeconds": 86400,
            "stubPKCS10Request": base64::engine::general_purpose::STANDARD.encode(stub),
        }})
    }

    fn csr(key: &rcgen::KeyPair) -> Vec<u8> {
        let mut p = rcgen::CertificateParams::default();
        p.distinguished_name = rcgen::DistinguishedName::new();
        p.serialize_request(key).unwrap().der().to_vec()
    }

    #[test]
    fn pod_certificate_requests() {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let ok = pcr(&csr(&key));
        assert_eq!(validate("PodCertificateRequest", &ok, None), Vec::<String>::new());
        let mut bad = ok.clone();
        bad["spec"]["maxExpirationSeconds"] = json!(60);
        assert!(validate("PodCertificateRequest", &bad, None)[0].contains("must be in the range [3600, 7862400]"));
        let mut bad = ok.clone();
        bad["spec"]["signerName"] = json!("kubernetes.io/foo");
        bad["spec"]["maxExpirationSeconds"] = json!(7 * 86400);
        assert!(validate("PodCertificateRequest", &bad, None)[0].contains("[3600, 86400]"));
        let mut bad = ok.clone();
        bad["spec"].as_object_mut().unwrap().remove("stubPKCS10Request");
        assert!(validate("PodCertificateRequest", &bad, None)[0].contains("exactly one of"));
        let mut bad = ok.clone();
        bad["spec"]["unverifiedUserAnnotations"] = json!({"nodomain": "x"});
        assert!(validate("PodCertificateRequest", &bad, None)[0].contains("domain-prefixed"));
        // v1beta1's pkixPublicKey + proofOfPossession (the pod UID, signed).
        let ed = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
        let pkcs8 = ed.serialize_der();
        let signer = aws_lc_rs::signature::Ed25519KeyPair::from_pkcs8_maybe_unchecked(&pkcs8).unwrap();
        let mut beta = ok.clone();
        let spec = beta["spec"].as_object_mut().unwrap();
        spec.remove("stubPKCS10Request");
        spec.insert("pkixPublicKey".into(), json!(base64::engine::general_purpose::STANDARD.encode(ed.public_key_der())));
        spec.insert("proofOfPossession".into(), json!(base64::engine::general_purpose::STANDARD.encode(signer.sign(b"pod-uid").as_ref())));
        assert_eq!(validate("PodCertificateRequest", &beta, None), Vec::<String>::new());
        beta["spec"]["podUID"] = json!("other");
        assert!(validate("PodCertificateRequest", &beta, None)[0].contains("proofOfPossession"));
        // The spec is immutable.
        let mut changed = ok.clone();
        changed["spec"]["podName"] = json!("x");
        assert!(validate("PodCertificateRequest", &changed, Some(&ok))[0].contains("immutable"));
        let mut labeled = ok.clone();
        labeled["metadata"]["labels"] = json!({"a": "b"});
        assert!(validate("PodCertificateRequest", &labeled, Some(&ok)).is_empty());
        // v1 drops the v1beta1-only fields.
        let mut rt = crate::kube::registry::Registry::with_builtins().find(GROUP, "v1", "podcertificaterequests").unwrap();
        let mut both = ok.clone();
        both["spec"]["pkixPublicKey"] = json!("AA==");
        let v1 = serve_as(&rt, both.clone());
        assert_eq!(v1["apiVersion"], "certificates.k8s.io/v1");
        assert!(v1.pointer("/spec/pkixPublicKey").is_none());
        rt.version = "v1beta1".into();
        assert!(serve_as(&rt, both).pointer("/spec/pkixPublicKey").is_some());
    }

    fn issue(pcr: &Value, key: &rcgen::KeyPair, lifetime: i64, refresh_after: i64) -> (Value, i64) {
        let (_, ca, ca_key) = ca_pem(&rcgen::PKCS_ED25519);
        let now = chrono::Utc::now().timestamp();
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        p.not_before = time::OffsetDateTime::from_unix_timestamp(now).unwrap();
        p.not_after = time::OffsetDateTime::from_unix_timestamp(now + lifetime).unwrap();
        let leaf = p.signed_by(key, &ca, &ca_key).unwrap();
        let ts = |t: i64| chrono::DateTime::from_timestamp(t, 0).unwrap().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let mut out = pcr.clone();
        out["status"] = json!({
            "conditions": [{"type": "Issued", "status": "True", "reason": "Reason", "message": "", "lastTransitionTime": ts(now)}],
            "certificateChain": format!("{}{}", leaf.pem(), ca.pem()),
            "notBefore": ts(now), "notAfter": ts(now + lifetime), "beginRefreshAt": ts(now + refresh_after),
        });
        (out, now)
    }

    #[test]
    fn status_updates() {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let old = pcr(&csr(&key));
        let (issued, now) = issue(&old, &key, 7200, 3600);
        assert_eq!(validate_pcr_status(&issued, &old, now), Vec::<String>::new());
        // Once issued, the status is frozen.
        let mut again = issued.clone();
        again["status"]["certificateChain"] = json!("");
        assert!(validate_pcr_status(&again, &issued, now)[0].contains("immutable"));
        // Another key's certificate.
        let other = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let (wrong, now) = issue(&old, &other, 7200, 3600);
        assert!(validate_pcr_status(&wrong, &old, now)[0].contains("not issued to the requested public key"));
        let (short, now) = issue(&old, &key, 1800, 900);
        assert!(validate_pcr_status(&short, &old, now)[0].contains(">= 1 hour"));
        let (late, now) = issue(&old, &key, 7200, 7000);
        assert!(validate_pcr_status(&late, &old, now)[0].contains("10 minutes before"));
        // Denied: conditions only.
        let mut denied = old.clone();
        denied["status"] = json!({"conditions": [{"type": "Denied", "status": "True", "reason": "UnsupportedKeyType", "message": "use ED25519", "lastTransitionTime": "2026-01-01T00:00:00Z"}]});
        assert!(validate_pcr_status(&denied, &old, now).is_empty());
        assert_eq!(pcr_outcome(&denied), Err("Denied: UnsupportedKeyType: use ED25519".into()));
        let mut two = denied.clone();
        two["status"]["conditions"].as_array_mut().unwrap().push(json!({"type": "Failed", "status": "True", "reason": "X", "lastTransitionTime": "2026-01-01T00:00:00Z"}));
        assert!(validate_pcr_status(&two, &old, now)[0].contains("at most one"));
        let mut odd = old.clone();
        odd["status"] = json!({"conditions": [{"type": "Pending", "status": "True", "reason": "X", "lastTransitionTime": "2026-01-01T00:00:00Z"}]});
        assert!(validate_pcr_status(&odd, &old, now)[0].contains("Unsupported value"));
    }

    #[test]
    fn pod_projections() {
        let pod = |sources: Value| json!({"spec": {"volumes": [{"name": "v", "projected": {"sources": sources}}]}});
        let ok = pod(json!([
            {"podCertificate": {"signerName": "example.com/foo", "keyType": "ECDSAP256", "credentialBundlePath": "creds.pem", "userAnnotations": {"example.com/a": "b"}}},
            {"podCertificate": {"signerName": "example.com/foo", "keyType": "ED25519", "keyPath": "k.pem", "certificateChainPath": "c.pem", "maxExpirationSeconds": 3600}},
            {"clusterTrustBundle": {"signerName": "example.com/foo", "labelSelector": {}, "path": "ca.pem"}},
            {"clusterTrustBundle": {"name": "example.com:foo:v1", "path": "ca2.pem", "optional": true}},
            {"serviceAccountToken": {"path": "token"}},
        ]));
        assert_eq!(projection_errors(&ok), Vec::<String>::new());
        let errs = projection_errors(&pod(json!([
            {"podCertificate": {"signerName": "foo", "keyType": "DSA", "maxExpirationSeconds": 60}},
            {"clusterTrustBundle": {"path": "/abs"}},
            {"clusterTrustBundle": {"name": "a", "signerName": "example.com/x", "path": "x"}},
            {"podCertificate": {"signerName": "example.com/x", "keyType": "ED25519", "keyPath": "x"}},
        ])));
        let joined = errs.join("\n");
        for want in [
            "sources[0].podCertificate.signerName: Invalid value",
            "sources[0].podCertificate.keyType: Unsupported value: \"DSA\"",
            "sources[0].podCertificate.maxExpirationSeconds: Invalid value: 60",
            "sources[0].podCertificate: Required value: specify at least one of",
            "sources[1].clusterTrustBundle: Required value: either name or signerName",
            "sources[1].clusterTrustBundle.path: Invalid value: \"/abs\": must be a relative path",
            "sources[2].clusterTrustBundle: Invalid value",
            "projected: Invalid value: \"x\": conflicting duplicate paths",
        ] {
            assert!(joined.contains(want), "missing {want:?} in\n{joined}");
        }
    }
}
