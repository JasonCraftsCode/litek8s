#![cfg(all(feature = "ui-launcher", not(feature = "tui")))]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn ui_launches_its_sibling_with_the_original_arguments_and_exit_status() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let cli = dir.path().join("litek8s");
    fs::copy(env!("CARGO_BIN_EXE_litek8s"), &cli)?;
    let ui = dir.path().join("litek8s-ui");
    let run = || {
        Command::new(&cli)
            .env("LITEK8S_HOME", dir.path())
            .args(["ui", "--context", "two words", "-n", "dev", "--mouse"])
            .output()
    };

    let missing = run()?;
    assert!(!missing.status.success());
    assert!(String::from_utf8(missing.stderr)?.contains("install litek8s-ui beside litek8s"));

    fs::write(&ui, "#!/bin/sh\nprintf '%s\\n' \"$@\"\nexit 37\n")?;
    fs::set_permissions(&ui, fs::Permissions::from_mode(0o755))?;
    let output = run()?;
    assert_eq!(output.status.code(), Some(37));
    assert_eq!(output.stdout, b"--context\ntwo words\n-n\ndev\n--mouse\n");
    Ok(())
}
