//! Linux server for the opt-in, single-node actor site. The regular server
//! and the coordinator do not need to load or launch an operator extension.
use anyhow::{Context, Result, ensure};
use litek8s_actors::runner::verifier;
use std::{
    env,
    fs::File,
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

const VERIFIER: &str = "LITEK8S_ACTOR_VERIFIER";

struct Enrollment {
    file: File,
    version: (u64, u64, i64, i64),
}

// Publish the enrollment last by renaming a private file into an
// administrator-owned directory. Replacing it starts a fresh verifier.
// None means bootstrap or withdrawal, not implicit enrollment.
fn enrollment(path: &Path) -> Result<Option<Enrollment>> {
    let file = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let info = file.metadata()?;
    let dir = path
        .parent()
        .context("missing verifier directory")?
        .symlink_metadata()?;
    // SAFETY: geteuid does not access user memory and has no preconditions.
    let uid = unsafe { libc::geteuid() };
    ensure!(
        dir.is_dir()
            && dir.uid() == uid
            && dir.mode() & 0o077 == 0
            && info.is_file()
            && info.uid() == uid
            && info.mode() & 0o077 == 0,
        "verifier enrollment requires a private server-owned file and directory"
    );
    Ok(Some(Enrollment {
        file,
        version: (info.dev(), info.ino(), info.ctime(), info.ctime_nsec()),
    }))
}

fn serve_installed(path: &Path) -> Result<()> {
    while let Some(token) = enrollment(path)? {
        verifier::serve_while(
            &token.file,
            || matches!(enrollment(path), Ok(Some(now)) if now.version == token.version),
        )
        .context("cannot start or maintain the site verifier")?;
    }
    Ok(())
}

fn start(path: PathBuf) -> Result<()> {
    ensure!(
        path.is_absolute() && path.file_name().is_some(),
        "{VERIFIER} must name an absolute file"
    );
    // The site verifier uses blocking Kubernetes clients and a private
    // runtime for the loopback admission webhook. Keep those away from
    // apiserver request threads, including during initial provisioning.
    thread::Builder::new()
        .name("site-verifier".into())
        .spawn(move || {
            loop {
                if let Err(error) = serve_installed(&path) {
                    // The fail-closed webhook and expiring evidence fence actor
                    // Jobs without taking the rest of the cluster down.
                    eprintln!("actor verification unavailable: {error}");
                    thread::sleep(Duration::from_secs(5));
                } else {
                    thread::sleep(Duration::from_secs(1));
                }
            }
        })?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().collect();
    ensure!(
        args.get(1)
            .is_some_and(|arg| arg == "apiserver" || arg == "--version" || arg == "-V"),
        "this server build only supports litek8s apiserver"
    );
    if let Some(path) = env::var_os(VERIFIER)
        && args[1] == "apiserver"
        && !args.iter().any(|v| v == "--help" || v == "-h")
    {
        ensure!(
            cfg!(target_os = "linux"),
            "actor verification requires Linux"
        );
        // The normal CLI also checks this before starting the API. Do not
        // start any verifier activity until that same check succeeds.
        if env::var_os("LITEK8S_HOST_TRUST").is_some() {
            litek8s::trust::verify_host()?;
        }
        start(path.into())?;
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(litek8s::cli::run())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    #[test]
    fn enrollment_is_explicit_private_and_replaceable() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("verifier.json");
        assert!(start("relative.json".into()).is_err());
        assert!(enrollment(&path)?.is_none());
        serve_installed(&path)?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        fs::write(&path, b"{}")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        assert!(enrollment(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let first = enrollment(&path)?.unwrap();
        assert!(serve_installed(&path).is_err(), "malformed enrollment");
        let next = tempfile::NamedTempFile::new_in(dir.path())?;
        next.persist(&path)?;
        assert_ne!(first.version, enrollment(&path)?.unwrap().version);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755))?;
        assert!(enrollment(&path).is_err());
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        fs::remove_file(&path)?;
        assert!(enrollment(&path)?.is_none());
        symlink("untrusted", &path)?;
        assert!(enrollment(&path).is_err());
        Ok(())
    }
}
