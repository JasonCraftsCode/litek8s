//! The SDK receives only private stdio, the immutable runtime and an empty
//! attempt directory. Keep gateway credentials in the parent process.
use anyhow::{Result, bail, ensure};
use landlock::{
    ABI, Access, AccessFs, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr,
    RulesetCreatedAttr, RulesetStatus,
};
use seccompiler::{BpfProgram, SeccompAction, SeccompFilter};
use std::{os::unix::process::CommandExt, path::Path, process::Command};

fn isolate(work: &Path, pi: bool) -> Result<()> {
    let abi = ABI::V3;
    let read = AccessFs::ReadFile | AccessFs::ReadDir;
    let mut policy = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(abi))?
        .create()?
        .add_rule(PathBeneath::new(
            PathFd::new("/opt/actors")?,
            AccessFs::from_read(abi),
        ))?;
    if pi {
        // Dynamic Node runtimes need the ELF loader and shared libraries.
        for path in ["/lib", "/lib64", "/usr/lib", "/usr/lib64"] {
            if Path::new(path).try_exists()? {
                policy = policy.add_rule(PathBeneath::new(
                    PathFd::new(path)?,
                    read | AccessFs::Execute,
                ))?;
            }
        }
    }
    let rights = if pi {
        // Pi uses a lock directory for its ephemeral credentials store.
        read | AccessFs::MakeDir
            | AccessFs::RemoveDir
            | AccessFs::WriteFile
            | AccessFs::MakeReg
            | AccessFs::RemoveFile
            | AccessFs::Truncate
    } else {
        read
    };
    let status = policy
        .add_rule(PathBeneath::new(PathFd::new(work)?, rights))?
        .restrict_self()?;
    ensure!(
        status.ruleset == RulesetStatus::FullyEnforced,
        "SDK filesystem isolation unavailable"
    );

    // Deny independent network and process inspection channels on top of
    // the Pod's RuntimeDefault profile.
    let mut denied = std::collections::BTreeMap::new();
    for number in [
        libc::SYS_socket,
        libc::SYS_socketpair,
        libc::SYS_io_uring_setup,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_pidfd_getfd,
    ] {
        denied.insert(number, vec![]);
        #[cfg(target_arch = "x86_64")]
        denied.insert(number | 0x4000_0000, vec![]);
    }
    let filter: BpfProgram = SeccompFilter::new(
        denied,
        SeccompAction::Allow,
        SeccompAction::Errno(libc::EPERM as u32),
        std::env::consts::ARCH.try_into()?,
    )?
    .try_into()?;
    seccompiler::apply_filter(&filter)?;
    Ok(())
}

/// Internal entry point for a fresh, pinned SDK process in a trusted Job.
/// Both workers verify denied loopback access before requesting any input.
pub fn sdk(revision: &str) -> Result<()> {
    let work = std::env::current_dir()?;
    ensure!(
        work.parent() == Some(Path::new("/workspace")),
        "invalid SDK working directory"
    );
    let mut command = match revision {
        "goose-managed@1" => Command::new("/opt/actors/actors-goose-worker"),
        "rig@1" => Command::new("/opt/actors/actors-rig-worker"),
        "pi@1" => Command::new("/opt/actors/node"),
        _ => bail!("unsupported adapter"),
    };
    command.env_clear().env("HOME", &work).env("TMPDIR", &work);
    if revision == "pi@1" {
        // Node normally reads /etc/ssl/openssl.cnf before the SDK starts.
        // This offline runtime has no operator or system TLS configuration.
        let openssl = work.join("openssl.cnf");
        std::fs::File::create_new(&openssl)?;
        command
            .env("OPENSSL_CONF", openssl)
            .env("PI_CODING_AGENT_DIR", &work)
            .env("PI_OFFLINE", "1")
            .env("PI_SKIP_VERSION_CHECK", "1")
            .arg("--permission")
            // Node resolves the parent directory when it stats private files.
            // Landlock restricts actual reads to this fresh subdirectory.
            .arg("--allow-fs-read=/workspace")
            .arg("--allow-fs-read=/opt/actors/sdk")
            .arg(format!("--allow-fs-write={}", work.display()))
            .arg("--max-old-space-size=80")
            .arg(work.join("worker.mjs"))
            .arg("/opt/actors/sdk");
    }
    isolate(&work, revision == "pi@1")?;
    Err(command.exec().into())
}
