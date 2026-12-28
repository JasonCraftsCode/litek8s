// SPDX-License-Identifier: Apache-2.0

use std::collections::BTreeMap;
use std::convert::TryInto;
use std::ffi::{CStr, CString, OsStr};
use std::fs::{self, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::ptr::null;

use anyhow::{ensure, Context, Result};
use seccompiler::{
    SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter, SeccompRule,
    TargetArch,
};

fn syscall(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn c_path(path: impl AsRef<OsStr>) -> Result<CString> {
    Ok(CString::new(path.as_ref().as_bytes())?)
}

fn mount(
    source: Option<&Path>,
    target: &Path,
    filesystem: Option<&CStr>,
    flags: libc::c_ulong,
    data: Option<&CStr>,
) -> Result<()> {
    let source = source.map(c_path).transpose()?;
    let path = c_path(target)?;
    // SAFETY: all supplied addresses are null or reference live NUL-terminated strings.
    syscall(unsafe {
        libc::mount(
            source.as_deref().map_or(null(), CStr::as_ptr),
            path.as_ptr(),
            filesystem.map_or(null(), CStr::as_ptr),
            flags,
            data.map_or(null(), CStr::as_ptr).cast(),
        )
    })
    .with_context(|| format!("mount {}", target.display()))
}

fn bind_file(source: &Path, target: &Path, readonly: bool, device: bool) -> Result<()> {
    fs::File::create_new(target)?;
    mount(Some(source), target, None, libc::MS_BIND, None)?;
    let mut flags = libc::MS_BIND | libc::MS_REMOUNT | libc::MS_NOSUID | libc::MS_NOEXEC;
    if readonly {
        flags |= libc::MS_RDONLY;
    }
    if !device {
        flags |= libc::MS_NODEV;
    }
    mount(None, target, None, flags, None)
}

pub fn enter(run: &Path, assets: &Path) -> Result<()> {
    let export = run.join("export");
    ensure!(
        fs::symlink_metadata(&export)?.is_dir(),
        "VM export must be a directory"
    );
    let mut mount_path = Vec::new();
    for byte in export.as_os_str().as_bytes() {
        mount_path.extend_from_slice(match byte {
            b' ' => b"\\040",
            b'\t' => b"\\011",
            b'\n' => b"\\012",
            b'\\' => b"\\134",
            byte => std::slice::from_ref(byte),
        });
    }
    let mountinfo = fs::read("/proc/self/mountinfo").context("read VMM host mountinfo")?;
    let shared = mountinfo.split(|byte| *byte == b'\n').any(|line| {
        let mut fields = line.split(|byte| *byte == b' ');
        fields.nth(4) == Some(mount_path.as_slice())
            && fields.next().is_some_and(|options| {
                options
                    .split(|byte| *byte == b',')
                    .any(|flag| flag == b"ro")
            })
            && fields
                .take_while(|field| *field != b"-")
                .any(|field| field.starts_with(b"shared:"))
    });
    ensure!(
        shared,
        "VM export must be an administrator-prepared read-only shared mount"
    );
    let jail = run.join("jail");
    fs::create_dir(&jail).context("create VM mount namespace root directory")?;

    // Take host mount updates in one direction. The later pivot detaches all
    // mounts except those that we explicitly bind into the new root.
    // SAFETY: this is single-threaded, and unshare creates a process-local mount namespace.
    syscall(unsafe { libc::unshare(libc::CLONE_NEWNS) }).context("create VM mount namespace")?;
    mount(
        None,
        Path::new("/"),
        None,
        libc::MS_REC | libc::MS_SLAVE,
        None,
    )?;
    mount(
        None,
        &jail,
        Some(CStr::from_bytes_with_nul(b"tmpfs\0")?),
        libc::MS_NOEXEC | libc::MS_NOSUID | libc::MS_NODEV,
        Some(CStr::from_bytes_with_nul(b"mode=0755,size=1m\0")?),
    )?;
    for name in [
        "assets",
        "dev",
        "dev/net",
        "export",
        "old-root",
        "proc",
        "proc/self",
        "proc/self/fd",
        "run",
    ] {
        fs::DirBuilder::new().create(jail.join(name))?;
        // The launcher's socket umask is 077, but FUSE requests run with guest UIDs.
        fs::set_permissions(jail.join(name), fs::Permissions::from_mode(0o755))?;
    }
    for name in ["vmlinux", "initrd.gz", "root.img"] {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(assets.join(name))
            .with_context(|| format!("open verified guest asset {name}"))?;
        ensure!(
            file.metadata()?.is_file(),
            "guest asset {name} must be a regular file"
        );
        let pinned = format!("/proc/self/fd/{}", file.as_raw_fd());
        bind_file(
            Path::new(&pinned),
            &jail.join("assets").join(name),
            true,
            false,
        )?;
    }
    ensure!(
        fs::symlink_metadata("/dev/net/tun")?
            .file_type()
            .is_char_device(),
        "/dev/net/tun must be a character device"
    );
    bind_file(
        Path::new("/dev/net/tun"),
        &jail.join("dev/net/tun"),
        false,
        true,
    )?;

    // fuse-backend-rs reopens O_PATH handles and reads mountinfo. Dragonball's
    // x86 boot and VM address-space layouts read cpuinfo and meminfo.
    mount(
        Some(Path::new("/proc/self/fd")),
        &jail.join("proc/self/fd"),
        None,
        libc::MS_BIND,
        None,
    )?;
    bind_file(
        Path::new("/proc/self/mountinfo"),
        &jail.join("proc/self/mountinfo"),
        true,
        false,
    )?;
    for proc_file in ["proc/cpuinfo", "proc/meminfo"] {
        bind_file(
            &Path::new("/").join(proc_file),
            &jail.join(proc_file),
            true,
            false,
        )?;
    }
    // Bind the directory without child mounts. At the host, export lives below
    // this directory and must be a separate mount to receive future mounts.
    mount(Some(run), &jail.join("run"), None, libc::MS_BIND, None)?;
    mount(None, &jail.join("run"), None, libc::MS_PRIVATE, None)?;
    mount(
        None,
        &jail.join("run"),
        None,
        libc::MS_BIND | libc::MS_REMOUNT | libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
        None,
    )?;
    mount(
        Some(&export),
        &jail.join("export"),
        None,
        libc::MS_BIND | libc::MS_REC,
        None,
    )?;
    mount(
        None,
        &jail.join("export"),
        None,
        libc::MS_SLAVE | libc::MS_REC,
        None,
    )?;
    mount(
        None,
        &jail.join("export"),
        None,
        libc::MS_BIND
            | libc::MS_REMOUNT
            | libc::MS_RDONLY
            | libc::MS_NOSUID
            | libc::MS_NODEV
            | libc::MS_NOEXEC,
        None,
    )?;

    let new_root = c_path(&jail)?;
    let old_root = c_path(jail.join("old-root"))?;
    // SAFETY: the strings outlive pivot_root and refer to mounts owned by this namespace.
    if unsafe { libc::syscall(libc::SYS_pivot_root, new_root.as_ptr(), old_root.as_ptr()) } < 0 {
        return Err(io::Error::last_os_error()).context("pivot into VM mount namespace root");
    }
    std::env::set_current_dir("/")?;
    // SAFETY: the old root belongs to the current, private mount namespace.
    let old_root = c_path("/old-root")?;
    syscall(unsafe { libc::umount2(old_root.as_ptr(), libc::MNT_DETACH) })
        .context("detach host filesystem root")?;
    fs::remove_dir("/old-root")?;
    Ok(())
}

#[repr(C)]
struct CapabilityHeader {
    version: u32,
    pid: i32,
}

#[repr(C)]
struct CapabilityData {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

pub fn restrict() -> Result<()> {
    // Keep the POSIX operations used by the scoped virtio-fs backend. In
    // particular these allow FUSE workers to impersonate guest UIDs and GIDs.
    const CAP_CHOWN: u32 = 1 << 0;
    const CAP_DAC_OVERRIDE: u32 = 1 << 1;
    const CAP_FOWNER: u32 = 1 << 3;
    const CAP_FSETID: u32 = 1 << 4;
    const CAP_SETGID: u32 = 1 << 6;
    const CAP_SETUID: u32 = 1 << 7;
    const CAPS: u32 =
        CAP_CHOWN | CAP_DAC_OVERRIDE | CAP_FOWNER | CAP_FSETID | CAP_SETGID | CAP_SETUID;
    let header = CapabilityHeader {
        version: 0x20080522,
        pid: 0,
    };
    let data = [
        CapabilityData {
            effective: CAPS,
            permitted: CAPS,
            inheritable: 0,
        },
        CapabilityData {
            effective: 0,
            permitted: 0,
            inheritable: 0,
        },
    ];
    // SAFETY: this is single-threaded. capset uses the documented Linux V3
    // header and exactly two data words, and all pointers are valid.
    unsafe {
        syscall(libc::setgroups(0, null())).context("clear VMM supplementary groups")?;
        syscall(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))
            .context("set VMM no-new-privileges")?;
        for cap in 0..64 {
            if let Err(error) = syscall(libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0)) {
                if error.raw_os_error() == Some(libc::EINVAL) {
                    break;
                }
                return Err(error).context("drop VMM capability bounding set");
            }
        }
        if libc::syscall(libc::SYS_capset, &header, data.as_ptr()) < 0 {
            return Err(io::Error::last_os_error()).context("restrict VMM capabilities");
        }
    }
    filter_syscalls()
}

fn filter_syscalls() -> Result<()> {
    use libc::*;
    // Deny host network access and process operations beyond those used by
    // Dragonball. The host-initiated vsock bridge and consoles use AF_UNIX
    // listening sockets. The named TAP uses its pre-authorized TUN device.
    // Disabling io_uring prevents an alternate route to disallowed operations.
    let unconditional = [
        SYS_bpf,
        SYS_clone3,
        SYS_connect,
        SYS_execve,
        SYS_execveat,
        SYS_fork,
        SYS_io_uring_enter,
        SYS_io_uring_register,
        SYS_io_uring_setup,
        SYS_kill,
        SYS_pidfd_getfd,
        SYS_pidfd_send_signal,
        SYS_process_vm_readv,
        SYS_process_vm_writev,
        SYS_ptrace,
        SYS_rt_sigqueueinfo,
        SYS_rt_tgsigqueueinfo,
        SYS_setns,
        SYS_tkill,
        SYS_unshare,
        SYS_vfork,
    ];
    let mut rules: BTreeMap<_, _> = unconditional
        .iter()
        .map(|number| (*number, vec![]))
        .collect();
    for (number, expected) in [
        (SYS_socket, AF_UNIX as u64),
        (SYS_socketpair, AF_UNIX as u64),
        (SYS_tgkill, u64::from(std::process::id())),
    ] {
        rules.insert(
            number,
            vec![SeccompRule::new(vec![SeccompCondition::new(
                0,
                SeccompCmpArgLen::Dword,
                SeccompCmpOp::Ne,
                expected,
            )?])?],
        );
    }
    let mut clone_rules = [
        CLONE_NEWCGROUP,
        CLONE_NEWIPC,
        CLONE_NEWNET,
        CLONE_NEWNS,
        CLONE_NEWPID,
        CLONE_NEWTIME,
        CLONE_NEWUSER,
        CLONE_NEWUTS,
    ]
    .iter()
    .map(|flag| {
        SeccompRule::new(vec![SeccompCondition::new(
            0,
            SeccompCmpArgLen::Dword,
            SeccompCmpOp::MaskedEq(*flag as u64),
            *flag as u64,
        )?])
    })
    .collect::<std::result::Result<Vec<_>, _>>()?;
    clone_rules.push(SeccompRule::new(vec![SeccompCondition::new(
        0,
        SeccompCmpArgLen::Dword,
        SeccompCmpOp::MaskedEq(CLONE_THREAD as u64),
        0,
    )?])?);
    rules.insert(SYS_clone, clone_rules);

    // x32 shares the x86_64 audit architecture but sets a separate bit on
    // its syscall numbers. Keep this filter scoped to the native AMD64 ABI.
    let abi = [
        seccompiler::sock_filter {
            code: (BPF_LD | BPF_W | BPF_ABS) as u16,
            jt: 0,
            jf: 0,
            k: 0,
        },
        seccompiler::sock_filter {
            code: (BPF_JMP | BPF_JSET | BPF_K) as u16,
            jt: 0,
            jf: 1,
            k: 1 << 30,
        },
        seccompiler::sock_filter {
            code: (BPF_RET | BPF_K) as u16,
            jt: 0,
            jf: 0,
            k: SECCOMP_RET_ERRNO | EPERM as u32,
        },
        seccompiler::sock_filter {
            code: (BPF_RET | BPF_K) as u16,
            jt: 0,
            jf: 0,
            k: SECCOMP_RET_ALLOW,
        },
    ];
    seccompiler::apply_filter(&abi).context("restrict the VMM to the native syscall ABI")?;
    let program: seccompiler::BpfProgram = SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::Errno(EPERM as u32),
        TargetArch::x86_64,
    )?
    .try_into()?;
    seccompiler::apply_filter(&program).context("install VMM syscall restrictions")
}
