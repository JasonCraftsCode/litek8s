//! Launch the installed sibling. Never search PATH or re-exec the agent.
use std::io;
use std::process::Stdio;
use tokio::process::{Child, Command};

pub(crate) fn command() -> io::Result<Command> {
    let shim = std::env::current_exe()?.with_file_name("litek8s-shim");
    if let Some(root) = std::env::var_os("LITEK8S_HOST_TRUST") {
        crate::trust::verify_shim(std::path::Path::new(&root), &shim).map_err(io::Error::other)?;
    }
    let mut cmd = Command::new(shim);
    // Preserve the command line used to identify monitors across upgrades.
    cmd.arg0("litek8s");
    Ok(cmd)
}

pub(crate) fn spawn(cmd: &mut Command) -> io::Result<Child> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
        .map_err(|err| io::Error::new(err.kind(), format!("launch {}: {err}", cmd.as_std().get_program().to_string_lossy())))
}

#[cfg(test)]
#[tokio::test]
async fn monitor_only_executes_the_sibling() {
    let cmd = command().unwrap();
    assert_eq!(cmd.as_std().get_program(), std::env::current_exe().unwrap().with_file_name("litek8s-shim"));
    let mut missing = Command::new("/dev/null/litek8s-shim");
    assert!(spawn(&mut missing).is_err());
    let mut denied = Command::new("/dev/null");
    assert_eq!(spawn(&mut denied).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
}
