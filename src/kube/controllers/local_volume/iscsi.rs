//! Native in-tree sources. Binding never authorizes a worker login.
use super::{provisioner, s, source_fields, volume_mode};
use serde_json::Value;
use std::net::{Ipv4Addr, SocketAddrV4};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IscsiTarget {
    pub target_portal: SocketAddrV4,
    pub iqn: String,
    // The v1 protobuf representation omits LUN zero.
    #[serde(default)]
    pub lun: u16,
    #[serde(default)]
    pub read_only: bool,
}

impl IscsiTarget {
    pub(crate) fn source(value: &Value, block: bool) -> Option<Self> {
        let mut source = value.as_object()?.clone();
        if source
            .remove("fsType")
            .is_some_and(|v| v != "" && (block || v != "ext4"))
            || source
                .remove("iscsiInterface")
                .is_some_and(|v| v != "" && v != "default")
            || source.remove("chapAuthSession").is_some_and(|v| v != false)
            || source
                .remove("chapAuthDiscovery")
                .is_some_and(|v| v != false)
            || source
                .remove("portals")
                .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        {
            return None;
        }
        let portal = source.get_mut("targetPortal")?;
        if let Ok(ip) = portal.as_str()?.parse::<Ipv4Addr>() {
            *portal = Value::String(SocketAddrV4::new(ip, 3260).to_string());
        }
        // Unknown fields (including secrets and initiator overrides) fail closed.
        let target: Self = serde_json::from_value(Value::Object(source)).ok()?;
        let ip = target.target_portal.ip();
        static IQN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"^iqn\.[0-9]{4}-[0-9]{2}\.[a-zA-Z0-9.-]+:[a-zA-Z0-9.:_-]+$").unwrap()
        });
        (target.iqn.len() <= 223
            && IQN.is_match(&target.iqn)
            && target.lun <= 255
            && target.target_portal.port() != 0
            && !ip.is_unspecified()
            && !ip.is_multicast()
            && !ip.is_broadcast())
        .then_some(target)
    }
}

pub(crate) fn iscsi_target(pv: &Value) -> Option<IscsiTarget> {
    let spec = &pv["spec"];
    let modes = spec["accessModes"].as_array()?;
    let mode = volume_mode(pv);
    if !matches!(mode, "Filesystem" | "Block")
        || source_fields(pv).count() != 1
        || modes.is_empty()
        || !modes.iter().all(|m| match m.as_str() {
            Some("ReadWriteOnce" | "ReadOnlyMany") => true,
            Some("ReadWriteOncePod") => modes.len() == 1 && mode == "Filesystem",
            _ => false,
        })
        || !spec["volumeAttributesClassName"].is_null()
        || !provisioner(pv).is_empty()
        || !matches!(s(pv, "/spec/persistentVolumeReclaimPolicy"), "" | "Retain")
        || !spec["mountOptions"].is_null()
            && !spec["mountOptions"].as_array().is_some_and(Vec::is_empty)
        || pv
            .pointer("/metadata/annotations/volume.beta.kubernetes.io~1mount-options")
            .is_some()
    {
        return None;
    }
    IscsiTarget::source(&spec["iscsi"], mode == "Block")
}

#[test]
fn iscsi_defaults_are_single_path_and_unauthenticated() {
    use serde_json::json;
    let source = json!({"targetPortal":"192.0.2.1", "iqn":"iqn.2026-01.example:data", "readOnly":true,
        "chapAuthSession":false, "chapAuthDiscovery":false, "iscsiInterface":"default"});
    let parsed = IscsiTarget::source(&source, false).unwrap();
    assert_eq!(parsed.target_portal.port(), 3260);
    assert!(parsed.read_only);
    assert_eq!(parsed.lun, 0);
    for (key, value) in [
        ("lun", json!(256)),
        ("iqn", json!("iqn.invalid")),
        ("iscsiInterface", json!("other")),
        ("chapAuthDiscovery", json!(true)),
        ("initiatorName", json!("custom")),
        ("targetPortal", json!("0.0.0.0")),
        ("fsType", json!("ext4")),
    ] {
        let mut bad = source.clone();
        bad[key] = value;
        assert!(IscsiTarget::source(&bad, true).is_none(), "{key}");
    }
}
