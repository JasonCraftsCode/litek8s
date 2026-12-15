//! The private host-to-guest connection for bundled microVMs.

#[cfg(target_os = "linux")]
mod guest;
#[cfg(any(all(target_os = "linux", target_arch = "x86_64"), test))]
pub(crate) mod assets;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod client;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) mod host;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod process;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod storage;
#[cfg(any(target_os = "linux", test))]
pub(super) mod stream;
#[cfg(any(all(target_os = "linux", target_arch = "x86_64"), test))]
mod state;
#[cfg(any(target_os = "linux", test))]
mod training;
pub(super) mod wire;
pub(super) mod pool;

use wire::{Reply, VERSION};

fn hello(version: u32, boot_id: &str) -> Reply {
    if version == VERSION {
        Reply::Ready { version: VERSION, boot_id: boot_id.to_owned(), release: crate::config::VERSION.to_owned() }
    } else {
        Reply::UnsupportedVersion { version: VERSION }
    }
}

#[cfg(any(all(target_os = "linux", target_arch = "x86_64"), test))]
pub(super) fn budget(spec: &serde_json::Value) -> anyhow::Result<super::runtime::VmBudget> {
    super::runtime::VmBudget::dedicated(spec)
}

#[test]
fn microvm_guest_budget_covers_launch_and_preserves_larger_requests() {
    use serde_json::json;
    for (limit, guest) in [("16Mi", 256), ("192Mi", 256), ("193Mi", 257), ("512Mi", 576)] {
        let spec = json!({"containers": [{"resources": {"limits": {"memory": limit}}}]});
        let vm = budget(&spec).unwrap();
        assert_eq!(vm.memory_mib, guest);
        assert_eq!(vm.host_memory_bytes, (guest as u64 + 64) * 1_048_576);
    }
    assert_eq!(budget(&json!({"containers": [{}]})).unwrap().memory_mib, 256);
}

/// PID 1 of a bundled microVM. The initramfs mounts the guest image and
/// moves the virtual filesystems into it before switching root.
#[cfg(target_os = "linux")]
pub fn guest_main(args: &[String]) -> anyhow::Result<()> {
    guest::main(args)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) fn ipam_owners(node_dir: &std::path::Path) -> anyhow::Result<std::collections::HashSet<String>> {
    state::Journal::ipam_owners(node_dir)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) fn has_shared_vms(node_dir: &std::path::Path) -> anyhow::Result<bool> {
    Ok(!state::Journal::open(node_dir)?.groups()?.is_empty())
}

/// Uninstall runs after cgroup shutdown. The private journal is the only
/// source of generation and attempt IDs, including idle shared guests.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) async fn uninstall(node_dir: &std::path::Path) -> anyhow::Result<()> {
    if !node_dir.join("microvm").try_exists()? {
        return Ok(());
    }
    let journal = state::Journal::open(node_dir)?;
    let _guard = journal.lock()?;
    for (generation, attempts) in journal.uninstall_exports()? {
        let vm = process::Process::new(&generation)?;
        vm.remove_network().await?;
        vm.unmount_attempts(&attempts)?;
        vm.cleanup_run()?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
mod vsock {
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::net::UnixStream;

    const PORT: u32 = 1025;

    pub(super) fn bind() -> io::Result<OwnedFd> {
        // SAFETY: socket returns a new descriptor, or -1 on error.
        let fd = unsafe { libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fd belongs to this function and sockaddr_vm is valid zeroed.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut address: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
        address.svm_family = libc::AF_VSOCK as libc::sa_family_t;
        address.svm_cid = libc::VMADDR_CID_ANY;
        address.svm_port = PORT;
        // SAFETY: the supplied length matches the initialized address.
        let rc = unsafe { libc::bind(fd.as_raw_fd(), (&raw const address).cast(), size_of::<libc::sockaddr_vm>() as libc::socklen_t) };
        if rc < 0 || unsafe { libc::listen(fd.as_raw_fd(), 8) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    }

    pub(super) fn accept(listener: &OwnedFd) -> io::Result<Option<UnixStream>> {
        // SAFETY: accept4 writes at most `len` bytes into the address.
        let mut peer: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
        let mut len = size_of::<libc::sockaddr_vm>() as libc::socklen_t;
        let fd = unsafe { libc::accept4(listener.as_raw_fd(), (&raw mut peer).cast(), &mut len, libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK) };
        if fd < 0 {
            let err = io::Error::last_os_error();
            return if err.kind() == io::ErrorKind::Interrupted { Ok(None) } else { Err(err) };
        }
        // SAFETY: the newly accepted descriptor is owned here. UnixStream is
        // used for byte I/O only, which does not depend on the address family.
        let conn = unsafe { UnixStream::from_raw_fd(fd) };
        Ok((len as usize == size_of::<libc::sockaddr_vm>() && peer.svm_cid == libc::VMADDR_CID_HOST).then_some(conn))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::protocol::{read_control, write_control};
    use super::wire::{MAX_CONTROL_FRAME, Operation, Request};
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn guest_hello_negotiates_protocol_and_reports_boot_identity() -> anyhow::Result<()> {
        for version in [VERSION, VERSION + 1] {
            let (mut host, mut guest) = tokio::io::duplex(1024);
            write_control(&mut host, &Request { version, expected_boot_id: None, operation: Operation::Hello }).await?;
            let request: Request = read_control(&mut guest, MAX_CONTROL_FRAME).await?;
            assert!(matches!(request.operation, Operation::Hello));
            write_control(&mut guest, &hello(request.version, "boot-id")).await?;
            let reply: Reply = read_control(&mut host, MAX_CONTROL_FRAME).await?;
            if version == VERSION {
                assert!(matches!(reply, Reply::Ready { version: VERSION, boot_id, release }
                    if boot_id == "boot-id" && release == crate::config::VERSION));
            } else {
                assert!(matches!(reply, Reply::UnsupportedVersion { version: VERSION }));
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn guest_rejects_oversized_and_non_control_frames() -> anyhow::Result<()> {
        let (mut host, mut guest) = tokio::io::duplex(32);
        host.write_u32(MAX_CONTROL_FRAME as u32 + 1).await?;
        assert!(read_control::<_, Request>(&mut guest, MAX_CONTROL_FRAME).await.unwrap_err().to_string().contains("invalid frame length"));

        let (mut host, mut guest) = tokio::io::duplex(32);
        host.write_all(&[0, 0, 0, 5, 0, 0, 0, 0, 1]).await?;
        assert!(read_control::<_, Request>(&mut guest, MAX_CONTROL_FRAME).await.unwrap_err().to_string().contains("stream 0"));
        Ok(())
    }
}
