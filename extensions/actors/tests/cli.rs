//! Exercise the real entry point, including musl's initial stack, without
//! inheriting the repository test wrapper's stack override.
use anyhow::{Result, ensure};
use serde_json::Value;
use std::process::Command;

#[test]
fn standalone_rehearsal_completes_both_catalogs() -> Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_litek8s-actors"))
        .env_remove("RUST_MIN_STACK")
        .arg("rehearse")
        .output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout)?;
    let results = report["actors"]["results"].as_array().unwrap();
    for engine in ["cel", "cedar"] {
        assert_eq!(
            results.iter().filter(|row| row["engine"] == engine).count(),
            52
        );
    }
    assert_eq!(report["harness"]["results"].as_array().unwrap().len(), 22);
    assert_eq!(report["pilot"]["liveExecution"], false);
    Ok(())
}
