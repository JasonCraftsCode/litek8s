//! Native NFS source validation. Binding never grants permission to contact
//! a server. The Linux worker checks its own registration before mounting.
use super::source_fields;
use serde_json::Value;
use std::net::Ipv4Addr;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NfsExport {
    pub server: Ipv4Addr,
    pub path: String,
    /// Empty for inline sources and PVs that leave the version to the node.
    pub version: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
}

impl NfsExport {
    pub(crate) fn source(value: &Value) -> Option<Self> {
        let source = value.as_object()?;
        let server: Ipv4Addr = source.get("server")?.as_str()?.parse().ok()?;
        let path = source.get("path")?.as_str()?;
        if source
            .keys()
            .any(|k| !matches!(k.as_str(), "server" | "path" | "readOnly"))
            || server.is_unspecified()
            || server.is_multicast()
            || server.is_broadcast()
            || path.len() > 1024
            || path != "/"
                && !path.strip_prefix('/')?.split('/').all(|part| {
                    !matches!(part, "" | "." | "..")
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                })
        {
            return None;
        }
        Some(Self {
            server,
            path: path.into(),
            version: String::new(),
            read_only: match source.get("readOnly") {
                Some(v) => v.as_bool()?,
                None => false,
            },
            options: Vec::new(),
        })
    }
}

pub(super) fn nfs_export(pv: &Value) -> Option<NfsExport> {
    let spec = &pv["spec"];
    let mut export = NfsExport::source(&spec["nfs"])?;
    let modes = spec["accessModes"].as_array()?;
    if source_fields(pv).count() != 1
        || !spec["volumeAttributesClassName"].is_null()
        || modes.is_empty()
        || !modes.iter().all(|mode| match mode.as_str() {
            Some("ReadWriteOnce" | "ReadOnlyMany" | "ReadWriteMany") => true,
            Some("ReadWriteOncePod") => modes.len() == 1,
            _ => false,
        })
    {
        return None;
    }
    let legacy = pv.pointer("/metadata/annotations/volume.beta.kubernetes.io~1mount-options");
    let options = match spec.get("mountOptions") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => value
            .as_array()?
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()?,
    };
    let options = if let Some(legacy) = legacy {
        let legacy = legacy.as_str()?;
        if !options.is_empty() && legacy != options.join(",") {
            return None;
        }
        legacy.split(',').collect()
    } else {
        options
    };
    for option in options {
        match option {
            "vers=3" | "nfsvers=3" if export.version.is_empty() => export.version = "3".into(),
            "vers=4.0" | "nfsvers=4.0" if export.version.is_empty() => {
                export.version = "4.0".into()
            }
            "ro" => export.read_only = true,
            "hard" | "proto=tcp" | "nosuid" | "nodev" => {}
            "relatime" | "noexec" | "sync" => export.options.push(option.into()),
            _ => return None,
        }
    }
    export.options.sort();
    export.options.dedup();
    Some(export)
}

#[test]
fn nfs_options_and_root_export() {
    use serde_json::json;
    let mut pv =
        json!({"spec":{"accessModes":["ReadOnlyMany"],"nfs":{"server":"10.0.0.2","path":"/"}}});
    assert!(nfs_export(&pv).unwrap().version.is_empty());
    pv["metadata"]["annotations"]["volume.beta.kubernetes.io/mount-options"] =
        json!("relatime,vers=4.0,ro");
    let export = nfs_export(&pv).unwrap();
    assert_eq!(export.version, "4.0");
    assert_eq!(export.options, ["relatime"]);
    assert!(export.read_only);
    for options in [
        "vers=3,vers=4.0",
        "vers=4.2",
        "addr=10.0.0.1",
        "bg",
        "rw,ro",
        "soft",
        "context=x",
    ] {
        pv["metadata"]["annotations"]["volume.beta.kubernetes.io/mount-options"] = json!(options);
        assert!(nfs_export(&pv).is_none(), "{options}");
    }
}
