use super::*;
use crate::environment::demo_binding;

fn fixture() -> Snapshot {
    Snapshot {
        files: BTreeMap::from([
            ("src/lib.rs".into(), "pub const STOCK: u8 = 2;".into()),
            ("tests/stock.rs".into(), "assert_eq!(STOCK, 3);".into()),
        ]),
        editable: "src/lib.rs".into(),
    }
}

fn all() -> [String; 3] {
    ["read_file", "propose_patch", "request_test"].map(String::from)
}

fn call(name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":arguments}})
}

#[test]
fn snapshot_validation_and_identity_cover_blobs_paths_and_write_scope() -> Result<()> {
    let snapshot = fixture();
    let approved = snapshot.digest()?;
    let mut changed = snapshot.clone();
    changed.editable = "tests/stock.rs".into();
    assert_ne!(approved, changed.digest()?);
    changed.editable = "other".into();
    assert!(changed.digest().is_err());
    for value in ["\0".into(), "x".repeat(4095), "\n".repeat(2048)] {
        let mut invalid = snapshot.clone();
        invalid.files.insert("src/lib.rs".into(), value);
        assert!(invalid.catalog(&demo_binding(), &[]).is_err());
    }
    let mut changed = snapshot;
    changed.files.insert("src/lib.rs".into(), "\n".repeat(2047));
    assert_ne!(approved, changed.digest()?);
    changed.files.remove("tests/stock.rs");
    assert!(changed.digest().is_err());
    changed.files.insert("../secret".into(), "".into());
    assert!(changed.digest().is_err());
    Ok(())
}

#[test]
fn list_and_call_are_closed_over_one_pinned_catalog() -> Result<()> {
    let snapshot = fixture();
    let binding = demo_binding();
    let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}});
    let read = call("read_file", json!({"path":"tests/stock.rs"}));
    let empty = snapshot.catalog(&binding, &[])?;
    assert_eq!(
        snapshot.mcp(&binding, &empty, None, &list)?["response"]["result"]["tools"],
        json!([])
    );
    assert!(snapshot.mcp(&binding, &empty, None, &read).is_err());
    for names in [vec!["push".to_string()], vec!["read_file".into(); 2]] {
        assert!(snapshot.catalog(&binding, &names).is_err());
    }
    let pin = snapshot.catalog(&binding, &all())?;
    let reply = snapshot.mcp(&binding, &pin, None, &list)?;
    assert_eq!(
        reply["response"]["result"]["tools"][1]["inputSchema"]["properties"]["path"]["enum"],
        json!(["src/lib.rs"])
    );
    assert_eq!(
        reply["response"]["result"]["tools"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let mut changed = binding.clone();
    changed.grant_revision += 1;
    assert!(snapshot.mcp(&changed, &pin, None, &read).is_err());
    let mut wider = pin.clone();
    wider.tools[1].input_schema["properties"]["path"]["enum"] =
        json!(["src/lib.rs", "tests/stock.rs"]);
    assert!(snapshot.mcp(&binding, &wider, None, &list).is_err());
    for bad in [
        json!({"jsonrpc":"2.0","id":0,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"cursor":""}}),
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{},"extra":true}),
        call("read_file", json!({"path":"../tests/stock.rs"})),
        call("read_file", json!({"path":"src/lib.rs","unknown":true})),
        call(
            "propose_patch",
            json!({"path":"tests/stock.rs","before":"3","after":"2"}),
        ),
        call("request_test", json!({"recipe":"rust-test@3"})),
        call("push", json!({})),
    ] {
        assert!(snapshot.mcp(&binding, &pin, None, &bad).is_err());
    }
    Ok(())
}

#[test]
fn replay_restores_one_overlay_and_deduplicates_pending_review() -> Result<()> {
    let snapshot = fixture();
    let binding = demo_binding();
    let pin = snapshot.catalog(&binding, &all())?;
    let propose = call(
        "propose_patch",
        json!({"path":"src/lib.rs","before":"2","after":"3"}),
    );
    let proposed = snapshot.mcp(&binding, &pin, None, &propose)?;
    let patch = Some(&proposed["patch"]);
    assert_eq!(proposed["patch"], propose["params"]["arguments"]);
    assert!(proposed["response"].get("patch").is_none());
    assert!(snapshot.mcp(&binding, &pin, patch, &propose).is_err());
    let read = call("read_file", json!({"path":"src/lib.rs"}));
    assert_eq!(
        snapshot.mcp(&binding, &pin, patch, &read)?,
        json!({"response":{"jsonrpc":"2.0","id":2,"result":{"resultType":"complete",
        "content":[{"type":"text","text":"pub const STOCK: u8 = 2;"}]}}})
    );
    let request = call("request_test", json!({"recipe":"rust-test@3"}));
    let pending = snapshot.mcp(&binding, &pin, patch, &request)?;
    assert_eq!(
        pending["testRequest"],
        json!({
            "reference":pending["response"]["result"]["content"][0]["text"],
            "recipe":"rust-test@3","snapshotDigest":snapshot.digest()?,
            "patchDigest":proposed["response"]["result"]["content"][0]["text"],
            "status":"pending"
        })
    );
    assert!(pending["response"].get("testRequest").is_none());
    let restored: Snapshot = serde_json::from_value(json!(snapshot))?;
    assert_eq!(pending, restored.mcp(&binding, &pin, patch, &request)?);
    let invalid = json!({"path":"tests/stock.rs","before":"3","after":"2"});
    assert!(
        restored
            .mcp(&binding, &pin, Some(&invalid), &request)
            .is_err()
    );
    let bad = call("request_test", json!({"recipe":"rust-test@4"}));
    assert!(restored.mcp(&binding, &pin, patch, &bad).is_err());
    Ok(())
}
