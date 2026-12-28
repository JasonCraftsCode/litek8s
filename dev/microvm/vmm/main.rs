// SPDX-License-Identifier: Apache-2.0

mod jail;

use std::collections::HashMap;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use crossbeam_channel::{unbounded, Receiver, Sender};
use dbs_utils::net::MacAddr;
use dragonball::api::v1::{
    Backend, BlockDeviceConfigInfo, BootSourceConfig, FsDeviceConfigInfo, FsMountConfigInfo,
    InstanceInfo, NetworkInterfaceConfig, VirtioConfig, VmmAction, VmmRequest, VmmResponse,
    VmmService, VsockDeviceConfigInfo,
};
use dragonball::vm::VmConfigInfo;
use dragonball::Vmm;
use slog::{Drain, Logger};
use vmm_sys_util::eventfd::EventFd;

const REVISION: &str = env!("LITEK8S_DRAGONBALL_REVISION");
const CONTROL: &str = "control.sock";
const VSOCK: &str = "vsock.sock";
const SERIAL: &str = "serial.sock";
const FS_TAG: &str = "litek8s";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const CONTROL_TIMEOUT: Duration = Duration::from_millis(500);

struct StderrDrain;

impl Drain for StderrDrain {
    type Ok = ();
    type Err = slog::Never;

    fn log(&self, record: &slog::Record<'_>, _: &slog::OwnedKVList) -> Result<(), slog::Never> {
        eprintln!("{} {}", record.level(), record.msg());
        Ok(())
    }
}

struct Config {
    run: PathBuf,
    assets: PathBuf,
    id: String,
    tap: String,
    mac: MacAddr,
    memory: usize,
    vcpus: u8,
}

impl Config {
    fn parse(args: &[String]) -> Result<Self> {
        let [command, run, assets, tap, mac, memory, vcpus] = args else {
            bail!("usage: litek8s-microvm-vmm run RUN_DIR ASSETS_DIR TAP MAC MEMORY_MIB VCPUS");
        };
        ensure!(command == "run", "expected the run subcommand");
        ensure!(
            Path::new(run).is_absolute() && Path::new(assets).is_absolute(),
            "VM state and assets paths must be absolute"
        );
        let run = fs::canonicalize(run).context("resolve VM state directory")?;
        let meta = run.metadata().context("stat VM state directory")?;
        ensure!(
            meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o077 == 0,
            "VM state directory must be private to root"
        );
        let id = run
            .file_name()
            .and_then(|name| name.to_str())
            .context("missing VM ID")?;
        ensure!(
            id.len() == 32
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
            "VM state directory name must be a 32-character lowercase hexadecimal ID"
        );
        let id = id.to_owned();
        for name in [CONTROL, VSOCK, SERIAL] {
            ensure!(
                run.join(name).as_os_str().len() < 108,
                "runtime socket path is too long"
            );
        }
        ensure!(
            !tap.is_empty()
                && tap.len() < libc::IFNAMSIZ
                && tap
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte)),
            "invalid TAP interface name"
        );
        let mac =
            MacAddr::parse_str(mac).map_err(|_| anyhow::anyhow!("invalid guest MAC address"))?;
        ensure!(
            mac.get_bytes()[0] & 1 == 0 && mac.get_bytes() != [0; 6],
            "guest MAC must be a nonzero unicast address"
        );
        let memory = memory
            .parse::<usize>()
            .context("invalid VM memory in MiB")?;
        let vcpus = vcpus.parse::<u8>().context("invalid VM vCPU count")?;
        ensure!(
            memory >= 128 && memory.checked_mul(1 << 20).is_some(),
            "invalid VM memory size"
        );
        ensure!(vcpus > 0, "the VM must have at least one vCPU");
        Ok(Self {
            run,
            assets: fs::canonicalize(assets).context("resolve guest asset directory")?,
            id,
            tap: tap.clone(),
            mac,
            memory,
            vcpus,
        })
    }
}

struct VmmClient {
    kick: EventFd,
    requests: Sender<VmmRequest>,
    responses: Receiver<VmmResponse>,
}

impl VmmClient {
    fn request(&self, action: VmmAction) -> Result<()> {
        self.requests
            .send(Box::new(action))
            .context("send VMM action")?;
        self.kick.write(1).context("notify VMM")?;
        (*self
            .responses
            .recv_timeout(REQUEST_TIMEOUT)
            .context("wait for VMM action")?)?;
        Ok(())
    }

    fn start(&self, config: Config) -> Result<()> {
        self.request(VmmAction::SetVmConfiguration(VmConfigInfo {
            mem_size_mib: config.memory,
            vcpu_count: config.vcpus,
            max_vcpu_count: config.vcpus,
            serial_path: Some(format!("/run/{SERIAL}")),
            ..VmConfigInfo::default()
        }))
        .context("configure VM")?;
        self.request(VmmAction::ConfigureBootSource(BootSourceConfig {
            kernel_path: "/assets/vmlinux".into(),
            initrd_path: Some("/assets/initrd.gz".into()),
            boot_args: Some(
                "console=ttyS1,115200 reboot=k panic=1 pci=off rdinit=/init nokaslr".into(),
            ),
            firmware_path: None,
        }))
        .context("configure VM boot source")?;
        self.request(VmmAction::InsertBlockDevice(BlockDeviceConfigInfo {
            drive_id: "guest-root".into(),
            path_on_host: "/assets/root.img".into(),
            is_read_only: true,
            is_direct: false,
            ..BlockDeviceConfigInfo::default()
        }))
        .context("configure read-only guest root disk")?;
        self.request(VmmAction::InsertVsockDevice(VsockDeviceConfigInfo {
            id: "guest-vsock".into(),
            guest_cid: 3,
            uds_path: Some(format!("/run/{VSOCK}")),
            ..VsockDeviceConfigInfo::default()
        }))
        .context("configure private guest vsock")?;
        self.request(VmmAction::InsertNetworkDevice(NetworkInterfaceConfig {
            num_queues: Some(2),
            guest_mac: Some(config.mac),
            backend: Backend::Virtio(VirtioConfig {
                iface_id: "guest-net".into(),
                host_dev_name: config.tap,
                ..VirtioConfig::default()
            }),
            ..NetworkInterfaceConfig::default()
        }))
        .context("configure owned VM TAP")?;
        self.request(VmmAction::InsertFsDevice(FsDeviceConfigInfo {
            tag: FS_TAG.into(),
            cache_policy: "never".into(),
            cache_size: 0,
            no_open: false,
            writeback_cache: false,
            xattr: true,
            ..FsDeviceConfigInfo::default()
        }))
        .context("configure scoped virtio-fs")?;
        // Cold boot with no dependency on Kata's guest upcall listener.
        self.request(VmmAction::StartMicroVmForTemplate)
            .context("start Dragonball VM")?;
        self.request(VmmAction::ManipulateFsBackendFs(FsMountConfigInfo {
            tag: FS_TAG.into(),
            ops: "mount".into(),
            fstype: Some("passthroughfs".into()),
            source: Some("/export".into()),
            mountpoint: "/".into(),
            ..FsMountConfigInfo::default()
        }))
        .context("attach scoped VM export")
    }
}

fn signal_fd() -> Result<OwnedFd> {
    // SAFETY: the mask is initialized before use and the file descriptor is owned by this process.
    unsafe {
        let mut mask: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut mask);
        libc::sigaddset(&mut mask, libc::SIGTERM);
        libc::sigaddset(&mut mask, libc::SIGINT);
        let rc = libc::pthread_sigmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut());
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc)).context("block shutdown signals");
        }
        let fd = libc::signalfd(-1, &mask, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK);
        if fd < 0 {
            return Err(io::Error::last_os_error()).context("create shutdown signal fd");
        }
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

fn handle_control(mut stream: UnixStream) -> io::Result<bool> {
    stream.set_read_timeout(Some(CONTROL_TIMEOUT))?;
    stream.set_write_timeout(Some(CONTROL_TIMEOUT))?;
    let mut request = Vec::new();
    BufReader::new(&stream)
        .take(16)
        .read_until(b'\n', &mut request)?;
    let state = match request.as_slice() {
        b"status\n" => "running",
        b"shutdown\n" => "stopping",
        _ => {
            stream.write_all(b"{\"version\":1,\"error\":\"invalid control request\"}\n")?;
            return Ok(false);
        }
    };
    let reply = writeln!(
        stream,
        "{{\"version\":1,\"state\":\"{state}\",\"pid\":{},\"vmm_revision\":\"{REVISION}\"}}",
        std::process::id()
    );
    if state == "stopping" {
        // Honor shutdown once requested even if its caller disconnects before the reply.
        return Ok(true);
    }
    reply.map(|()| false)
}

fn monitor(listener: &UnixListener, signal: &OwnedFd, vm: &thread::JoinHandle<i32>) -> Result<()> {
    let mut events = [
        libc::pollfd {
            fd: signal.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    while !vm.is_finished() {
        // SAFETY: `events` contains the two live file descriptors for the lifetime of this function.
        if unsafe { libc::poll(events.as_mut_ptr(), events.len() as libc::nfds_t, 250) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error).context("monitor VMM control socket");
        }
        if events[0].revents & libc::POLLIN != 0 {
            break;
        }
        if events[1].revents & libc::POLLIN != 0 {
            match listener.accept() {
                Ok((stream, _)) => match handle_control(stream) {
                    Ok(true) => break,
                    Ok(false) => (),
                    Err(error) => eprintln!("VMM control connection: {error}"),
                },
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
                Err(error) => return Err(error).context("accept VMM control connection"),
            }
        }
    }
    Ok(())
}

struct SocketCleanup;

impl Drop for SocketCleanup {
    fn drop(&mut self) {
        for name in [CONTROL, VSOCK, SERIAL] {
            let path = Path::new("/run").join(name);
            if fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_socket()) {
                if let Err(error) = fs::remove_file(&path) {
                    eprintln!("remove VM socket {}: {error}", path.display());
                }
            }
        }
    }
}

fn lock_run_dir(path: &Path) -> Result<File> {
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path.join("vmm.lock"))
        .context("open VM generation lock")?;
    ensure!(
        lock.metadata()?.is_file(),
        "VM generation lock is not a regular file"
    );
    // SAFETY: `lock` remains open until the caller has finished cleanup.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
        return Err(io::Error::last_os_error()).context("lock VM generation");
    }
    for name in [CONTROL, VSOCK, SERIAL] {
        match fs::symlink_metadata(path.join(name)) {
            Ok(_) => bail!("runtime socket path already exists: {name}"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => {
                return Err(error).with_context(|| format!("check runtime socket path {name}"));
            }
        }
    }
    Ok(lock)
}

fn run(config: Config) -> Result<()> {
    // SAFETY: this standalone process has not started worker threads. Runtime
    // resources are opened after closing all extraneous inherited descriptors.
    unsafe {
        libc::umask(0o077);
        if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) < 0 {
            return Err(io::Error::last_os_error()).context("close inherited VMM descriptors");
        }
    }
    let _lock = lock_run_dir(&config.run)?;
    let kvm = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .context("open /dev/kvm")?;
    let signal = signal_fd()?;
    jail::enter(&config.run, &config.assets)?;
    jail::restrict()?;

    let _sockets = SocketCleanup;
    let listener =
        UnixListener::bind(Path::new("/run").join(CONTROL)).context("bind VM control socket")?;
    listener.set_nonblocking(true)?;
    let kick = EventFd::new(libc::EFD_NONBLOCK | libc::EFD_CLOEXEC)?;
    let (requests, requests_from_control) = unbounded();
    let (responses_to_control, responses) = unbounded();
    let info = Arc::new(RwLock::new(InstanceInfo::new(
        config.id.clone(),
        REVISION.into(),
        None,
    )));
    let vmm = Vmm::new(
        Arc::clone(&info),
        kick.try_clone()?,
        HashMap::new(),
        Some(kvm.into_raw_fd()),
    )
    .context("create Dragonball VMM")?;
    let event_loop = thread::Builder::new()
        .name("dragonball".into())
        .spawn(move || {
            // SAFETY: gettid has no arguments and returns this event-loop thread ID.
            info.write().unwrap().master_tid = unsafe { libc::syscall(libc::SYS_gettid) } as u32;
            Vmm::run_vmm_event_loop(
                Arc::new(Mutex::new(vmm)),
                VmmService::new(requests_from_control, responses_to_control),
            )
        })
        .context("start Dragonball event loop")?;
    let client = VmmClient {
        kick,
        requests,
        responses,
    };
    let result = client
        .start(config)
        .and_then(|()| monitor(&listener, &signal, &event_loop));
    let shutdown = if event_loop.is_finished() {
        Ok(())
    } else {
        client
            .request(VmmAction::ShutdownMicroVm)
            .context("stop Dragonball VM")
    };
    let result = result.and(shutdown);
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    while !event_loop.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    if !event_loop.is_finished() {
        result?;
        bail!("Dragonball event loop did not stop within the shutdown deadline");
    }
    let code = event_loop
        .join()
        .map_err(|_| anyhow::anyhow!("Dragonball event loop panicked"))?;
    result?;
    ensure!(code == 0, "Dragonball exited with {code}");
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["--version"] {
        println!("litek8s-microvm-vmm 1 {REVISION}");
        return Ok(());
    }
    let config = Config::parse(&args)?;
    let _logger = slog_scope::set_global_logger(Logger::root(StderrDrain.fuse(), slog::o!()));
    run(config)
}
