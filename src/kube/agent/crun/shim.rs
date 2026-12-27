//! The per-container shim (`litek8s crun-shim`), what conmon is to podman.
//!
//! The agent starts one per container. It forks: the parent stays until the
//! container started (or failed to) and exits with that result, which is all
//! the agent waits for; the child detaches (own session, own cgroup outside
//! the agent's service) and becomes the subreaper of the container's init,
//! so it
//!
//! - creates and starts the container with `crun`,
//! - owns the container's stdout/stderr (pipes, or the pty for `tty: true`)
//!   and writes them to the CRI-format log file,
//! - collects the exit status, checks the cgroup for an OOM kill, deletes
//!   the container from crun, unmounts its root filesystem and writes
//!   `exit.json`, then exits.
//!
//! So containers keep running, and their exit codes are kept, while the
//! agent restarts (or is upgraded). It uses a single poll loop and starts a short-lived
//! worker only when syncing dirty logs on exit.

#[cfg(target_os = "linux")]
use super::logs::MAX_PAYLOAD;

/// `litek8s crun-pause`: the PID 1 of a pod's shared PID namespace
/// (`shareProcessNamespace`), what the pause container is in that mode in
/// Kubernetes. A PID namespace cannot outlive its first process, and the
/// pod's containers come and go, so a process that does nothing but reap
/// orphans holds it. Only pods that share their PID namespace get one.
///
/// It unshares a PID namespace and forks; the child (PID 1 there) detaches
/// and stays; the child reports its node PID before detaching stdio.
pub fn pause_main(args: &[String]) -> ! {
    #[cfg(target_os = "linux")]
    linux::pause(args);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        eprintln!("crun-pause needs Linux");
        std::process::exit(1)
    }
}

/// Entry point, before any async runtime exists. `args` follow `crun-shim`.
pub fn main(args: &[String]) -> ! {
    #[cfg(target_os = "linux")]
    linux::main(args);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        eprintln!("crun-shim needs Linux");
        std::process::exit(1)
    }
}

/// Publish the startup result and close the pipe before monitoring the container.
#[cfg(any(target_os = "linux", test))]
fn report_startup(ready: &mut Option<std::fs::File>, message: &str) {
    use std::io::Write;
    if let Some(mut pipe) = ready.take() {
        let _ = writeln!(pipe, "{message}");
    }
}

#[test]
fn startup_report_closes_the_pipe_after_success_or_failure() {
    use std::io::Read;
    use std::os::fd::OwnedFd;

    for message in ["ok", "crun failed"] {
        let (mut reader, writer) = std::io::pipe().unwrap();
        let mut ready = Some(std::fs::File::from(OwnedFd::from(writer)));
        report_startup(&mut ready, message);
        assert!(ready.is_none());
        let mut result = String::new();
        reader.read_to_string(&mut result).unwrap();
        assert_eq!(result, format!("{message}\n"));
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{BufRead, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    use super::super::log_writer::{self as logs, LineSplitter};

    use std::time::{Duration, Instant};
    use super::super::log_policy::Policy;
    use super::super::shim_io::{LogFile, OomWatch, Reopen, report};

    use super::super::monitor_state::{Launch, Monitor, Owner, Process};

    struct Opts {
        launch: Option<String>,
        policy: Option<String>,
        id: String,
        bundle: PathBuf,
        crun: String,
        root: String,
        tty: bool,
        stdin: bool,
        console: Option<PathBuf>,
        /// Cgroup directory the shim moves itself into.
        shim_cgroup: Option<PathBuf>,
        /// The container's cgroup directory (for `memory.events`).
        cgroup: Option<PathBuf>,
        /// Keep the container's writable layer after it exits (Docker's
        /// containers are started again with their files).
        keep_rootfs: bool,
        /// A Unix socket clients attach to: they get the container's output
        /// as it comes and may write its stdin (see [`super::attach`]).
        attach: Option<PathBuf>,
        /// Start the container only once this many clients attached
        /// (`docker run -it` attaches before the container starts).
        attach_wait: usize,
        /// Close the container's stdin when the first client that wrote to
        /// it detaches (Docker's `StdinOnce`).
        stdin_once: bool,
    }

    fn parse(args: &[String]) -> Opts {
        let mut o = Opts {
            launch: None,
            policy: None,
            id: String::new(),
            bundle: PathBuf::new(),
            crun: "crun".into(),
            root: "/run/litek8s/crun".into(),
            tty: false,
            stdin: false,
            console: None,
            shim_cgroup: None,
            cgroup: None,
            keep_rootfs: false,
            attach: None,
            attach_wait: 0,
            stdin_once: false,
        };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let mut val = || it.next().cloned().unwrap_or_default();
            match a.as_str() {
                "--log-policy" => o.policy = Some(val()),
                "--id" | "--monitor-id" => o.id = val(),
                "--monitor-v1" => o.launch = Some(val()),
                "--bundle" => o.bundle = val().into(),
                "--crun" => o.crun = val(),
                "--root" => o.root = val(),
                "--tty" => o.tty = true,
                "--stdin" => o.stdin = true,
                "--console" => o.console = Some(val().into()),
                "--shim-cgroup" => o.shim_cgroup = Some(val().into()),
                "--cgroup" => o.cgroup = Some(val().into()),
                "--keep-rootfs" => o.keep_rootfs = true,
                "--attach" => o.attach = Some(val().into()),
                "--attach-wait" => o.attach_wait = val().parse().unwrap_or(0),
                "--stdin-once" => o.stdin_once = true,
                _ => {}
            }
        }
        o
    }

    fn pipe() -> (OwnedFd, OwnedFd) {
        let mut fds = [0; 2];
        // SAFETY: fds is a valid 2-element array.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            fail_early("pipe failed");
        }
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    fn fail_early(msg: &str) -> ! {
        eprintln!("crun-shim: {msg}: {}", std::io::Error::last_os_error());
        std::process::exit(1)
    }

    pub fn main(args: &[String]) -> ! {
        let opts = parse(args);
        // Give the monitor a name `ps` and top can show.
        // SAFETY: PR_SET_NAME reads a NUL-terminated string.
        unsafe { libc::prctl(libc::PR_SET_NAME, c"litek8s-shim".as_ptr(), 0, 0, 0) };
        if opts.id.is_empty() || opts.bundle.as_os_str().is_empty() {
            eprintln!("crun-shim: --id and --bundle are required");
            std::process::exit(2);
        }
        let (ready_r, ready_w) = pipe();
        // SAFETY: single-threaded here (no runtime started yet).
        match unsafe { libc::fork() } {
            -1 => fail_early("fork failed"),
            0 => {
                drop(ready_r);
                let mut ready = Some(std::fs::File::from(ready_w));
                let code = match run(&opts, &mut ready) {
                    Ok(()) => 0,
                    Err(e) => {
                        super::report_startup(&mut ready, &e);
                        1
                    }
                };
                std::process::exit(code)
            }
            _ => {
                drop(ready_w);
                // "ok" comes as a line, an error as everything up to EOF.
                let mut reader = std::io::BufReader::new(std::fs::File::from(ready_r));
                let mut msg = String::new();
                let _ = reader.read_line(&mut msg);
                if msg.starts_with("ok") {
                    std::process::exit(0);
                }
                let _ = reader.read_to_string(&mut msg);
                eprint!("{}", if msg.is_empty() { "the shim exited before the container started\n" } else { &msg });
                std::process::exit(1)
            }
        }
    }

    extern "C" fn exit_now(_: libc::c_int) {
        // SAFETY: async-signal-safe.
        unsafe { libc::_exit(0) }
    }

    fn publish(o: &Opts, pause: bool) -> Result<i32, String> {
        // /proc is still mounted in the agent's PID namespace, including
        // for the child that sees itself as PID 1 after unshare.
        let pid = std::fs::read_link("/proc/self").map_err(|e| e.to_string())?
            .to_string_lossy().parse::<i32>().map_err(|e| e.to_string())?;
        if let Some(raw) = &o.launch {
            let launch: Launch = serde_json::from_str(raw).map_err(|e| e.to_string())?;
            match &launch {
                Launch::Container { id, .. } if !pause && id == &o.id => {}
                Launch::Pause { .. } if pause => {}
                _ => return Err("monitor launch identity mismatch".into()),
            }
            let process = Process::read(pid).map_err(|e| e.to_string())?;
            Owner { monitor: Monitor::CURRENT, launch, process }
                .publish(&o.bundle).map_err(|e| format!("publish monitor owner: {e}"))?;
        }
        Ok(pid)
    }

    pub fn pause(args: &[String]) -> ! {
        let opts = parse(args);
        // SAFETY: single-threaded process; plain syscalls.
        unsafe {
            libc::prctl(libc::PR_SET_NAME, c"litek8s-pause".as_ptr(), 0, 0, 0);
            if libc::unshare(libc::CLONE_NEWPID) != 0 {
                fail_early("unshare(CLONE_NEWPID) failed");
            }
            match libc::fork() {
                -1 => fail_early("fork failed"),
                0 => {}
                _ => std::process::exit(0),
            }
            libc::setsid();
            libc::signal(libc::SIGTERM, exit_now as *const () as libc::sighandler_t);
            libc::signal(libc::SIGINT, exit_now as *const () as libc::sighandler_t);
            // Block before reaping so a child exiting between waitpid
            // and sigwait cannot be left as a zombie indefinitely.
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGCHLD);
            libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            if let Some(cg) = &opts.shim_cgroup {
                let _ = std::fs::create_dir_all(cg);
                let _ = std::fs::write(cg.join("cgroup.procs"), "0");
            }
            let pid = publish(&opts, true).unwrap_or_else(|e| {
                eprintln!("crun-pause: {e}");
                std::process::exit(1)
            });
            // The agent waits for EOF on the pipes even if the launcher
            // already exited. Losing that agent must not kill PID 1.
            let _ = writeln!(std::io::stdout(), "{pid}");
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
            for fd in 0..3 {
                libc::dup2(null, fd);
            }
            if null > 2 {
                libc::close(null);
            }
            loop {
                while libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) > 0 {}
                let mut signal = 0;
                libc::sigwait(&set, &mut signal);
            }
        }
    }

    fn crun(o: &Opts) -> Command {
        let mut c = Command::new(&o.crun);
        let log = o.bundle.join("crun.log");
        // With NOTIFY_SOCKET set (litek8s started from a systemd notify unit
        // or a shell that inherited one), `crun start` waits for READY=1 from
        // the container, so it returns only when the container exits.
        c.env_remove("NOTIFY_SOCKET");
        c.arg("--root").arg(&o.root).arg("--log").arg(format!("file:{}", log.display()));
        c
    }

    /// The last error crun logged, for the pod's waiting message.
    fn crun_error(o: &Opts) -> String {
        let log = std::fs::read_to_string(o.bundle.join("crun.log")).unwrap_or_default();
        let line = log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("crun failed").to_string();
        // `level=error msg="..."` or plain text.
        match line.split_once("msg=") {
            Some((_, m)) => m.trim_matches('"').to_string(),
            None => line,
        }
    }

    fn run(o: &Opts, ready: &mut Option<std::fs::File>) -> Result<(), String> {
        let policy = match &o.policy {
            Some(raw) => Policy::decode(serde_json::from_str(raw).map_err(|e| e.to_string())?)?,
            None => Policy::node()?,
        };
        // Publish before creating any workload. The launcher holds the
        // agent's inherited directory lock until it reports readiness.
        if o.launch.is_some() {
            let pid = publish(o, false)?;
            std::fs::write(o.bundle.join("shim.pid"), pid.to_string())
                .map_err(|e| format!("write shim.pid: {e}"))?;
        }
        let log_dir = super::super::logs::directory(&o.bundle);
        let _ = std::fs::remove_file(log_dir.join("oom.json"));
        let _ = std::fs::remove_file(o.bundle.join("shim.error"));
        let log = LogFile::open(log_dir, policy).map_err(|e| format!("open CRI log: {e}"))?;
        let reopen = Reopen::bind(&o.bundle).map_err(|e| format!("bind log control: {e}"))?;
        // SAFETY: detaching this process; no memory arguments.
        unsafe {
            libc::setsid();
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
            for fd in 0..3 {
                libc::dup2(null, fd);
            }
            if null > 2 {
                libc::close(null);
            }
        }
        if let Some(cg) = &o.shim_cgroup {
            let _ = std::fs::create_dir_all(cg);
            let _ = std::fs::write(cg.join("cgroup.procs"), "0");
        }
        // SAFETY: plain prctl/sigprocmask calls on this process.
        let sigfd = unsafe {
            libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0);
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGCHLD);
            libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            let fd = libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK);
            if fd < 0 {
                return Err(format!("signalfd: {}", std::io::Error::last_os_error()));
            }
            OwnedFd::from_raw_fd(fd)
        };
        let _ = std::fs::remove_file(o.bundle.join("crun.log"));

        let mut create = crun(o);
        create.arg("create").arg("--bundle").arg(&o.bundle).arg("--pid-file").arg(o.bundle.join("init.pid"));
        let mut outputs: Vec<(OwnedFd, &'static str)> = Vec::new();
        let mut keep_stdin = None;
        let listener = match (&o.console, o.tty) {
            (Some(path), true) => {
                let _ = std::fs::remove_file(path);
                let l = std::os::unix::net::UnixListener::bind(path).map_err(|e| format!("console socket: {e}"))?;
                create.arg("--console-socket").arg(path);
                create.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                Some(l)
            }
            _ => {
                let (out_r, out_w) = pipe();
                let (err_r, err_w) = pipe();
                if o.stdin {
                    let (in_r, in_w) = pipe();
                    create.stdin(Stdio::from(in_r));
                    // SAFETY: fcntl on a pipe we own; writes must not block
                    // the shim when the container does not read.
                    unsafe {
                        let flags = libc::fcntl(in_w.as_raw_fd(), libc::F_GETFL);
                        libc::fcntl(in_w.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
                    }
                    keep_stdin = Some(in_w);
                } else {
                    create.stdin(Stdio::null());
                }
                create.stdout(Stdio::from(out_w)).stderr(Stdio::from(err_w));
                outputs.push((out_r, "stdout"));
                outputs.push((err_r, "stderr"));
                None
            }
        };
        create.arg(&o.id);
        let status = create.status().map_err(|e| format!("failed to run {}: {e}", o.crun))?;
        drop(create);
        if !status.success() {
            return Err(crun_error(o));
        }
        if let Some(l) = listener {
            match super::super::sys::receive_fd(&l, 10_000) {
                Ok(master) => {
                    if o.attach.is_some() {
                        // SAFETY: fcntl on the owned pty. A client must not block the shim's output and exit handling.
                        unsafe {
                            let flags = libc::fcntl(master.as_raw_fd(), libc::F_GETFL);
                            libc::fcntl(master.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
                        }
                    }
                    outputs.push((master, "stdout"));
                }
                Err(e) => {
                    let _ = crun(o).arg("delete").arg("-f").arg(&o.id).status();
                    return Err(format!("no terminal from crun: {e}"));
                }
            }
            if let Some(p) = &o.console {
                let _ = std::fs::remove_file(p);
            }
        }
        let mut attach = match &o.attach {
            Some(path) => Some(Attach::listen(path).map_err(|e| format!("attach socket: {e}"))?),
            None => None,
        };
        if let Some(a) = attach.as_mut() {
            a.wait_for(o.attach_wait, std::time::Duration::from_secs(15));
        }
        let mut oom = OomWatch::start(o.cgroup.as_deref());
        let start = crun(o).arg("start").arg(&o.id).status().map_err(|e| e.to_string())?;
        if !start.success() {
            let err = crun_error(o);
            let _ = crun(o).arg("delete").arg("-f").arg(&o.id).status();
            return Err(err);
        }
        let init: i32 = std::fs::read_to_string(o.bundle.join("init.pid"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .ok_or("crun did not write the container's pid")?;
        if oom.fd() < 0 && o.cgroup.is_some() {
            report(&o.bundle, "watch memory.events", &std::io::Error::other("cgroup counters unavailable"));
        }
        let _ = std::fs::write(o.bundle.join("started"), logs::now());
        if o.launch.is_none() {
            let _ = std::fs::write(o.bundle.join("shim.pid"), std::process::id().to_string());
        }
        super::report_startup(ready, "ok");

        let status = pump(o, &sigfd, init, outputs, keep_stdin, attach.as_mut(), policy, log, reopen, &mut oom);
        let code = finish(o, status, oom.result());
        if let Some(a) = attach.as_mut() {
            a.broadcast(3, code.to_string().as_bytes());
            a.flush_all(std::time::Duration::from_secs(2));
        }
        if let Some(p) = &o.attach {
            let _ = std::fs::remove_file(p);
        }
        Ok(())
    }

    /// Clients attached to the container (`docker attach`, `run -it`).
    ///
    /// Frames both ways are `[kind u8][length u32 BE][payload]`. From the
    /// shim: 1 stdout, 2 stderr, 3 exit code (decimal text, last frame).
    /// From a client: 0 stdin data, 1 close stdin, 2 resize (`rows cols`).
    struct Attach {
        listener: std::os::unix::net::UnixListener,
        clients: Vec<Client>,
        /// Whether some client has written to stdin (for `StdinOnce`).
        stdin_used: bool,
    }

    struct Client {
        activity: Instant,
        blocked: Option<Instant>,
        stream: std::os::unix::net::UnixStream,
        inbuf: Vec<u8>,
        outbuf: Vec<u8>,
        wrote_stdin: bool,
        /// The client closed its side for writing (it still gets output).
        read_closed: bool,
        closed: bool,
    }

    enum Input {
        Data(Vec<u8>),
        Close,
        Resize(u16, u16),
    }

    impl Attach {
        fn listen(path: &std::path::Path) -> std::io::Result<Self> {
            let _ = std::fs::remove_file(path);
            let listener = std::os::unix::net::UnixListener::bind(path)?;
            listener.set_nonblocking(true)?;
            Ok(Self { listener, clients: Vec::new(), stdin_used: false })
        }

        fn wait_for(&mut self, n: usize, timeout: std::time::Duration) {
            let deadline = std::time::Instant::now() + timeout;
            while self.clients.len() < n && std::time::Instant::now() < deadline {
                let mut pfd = libc::pollfd { fd: self.listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
                // SAFETY: one valid pollfd.
                unsafe { libc::poll(&mut pfd, 1, 100) };
                self.accept();
            }
        }

        fn accept(&mut self) {
            for _ in 0..64 {
                let Ok((stream, _)) = self.listener.accept() else { break };
                if self.clients.len() == 64 {
                    continue;
                }
                let _ = stream.set_nonblocking(true);
                self.clients.push(Client { activity: Instant::now(), blocked: None, stream, inbuf: Vec::new(), outbuf: Vec::new(), wrote_stdin: false, read_closed: false, closed: false });
            }
        }

        fn broadcast(&mut self, kind: u8, data: &[u8]) {
            for c in self.clients.iter_mut().filter(|c| !c.closed) {
                if c.outbuf.len() > 4 << 20 {
                    // A client that does not read is dropped, not waited for.
                    c.closed = true;
                    continue;
                }
                if c.outbuf.is_empty() {
                    c.blocked = Some(Instant::now());
                }
                c.outbuf.push(kind);
                c.outbuf.extend_from_slice(&(data.len() as u32).to_be_bytes());
                c.outbuf.extend_from_slice(data);
                c.flush();
            }
        }

        fn flush_all(&mut self, timeout: std::time::Duration) {
            let deadline = std::time::Instant::now() + timeout;
            while std::time::Instant::now() < deadline && self.clients.iter().any(|c| !c.closed && !c.outbuf.is_empty()) {
                for c in self.clients.iter_mut() {
                    c.flush();
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }

        /// Poll entries: the listener, then every client.
        fn pollfds(&self) -> Vec<libc::pollfd> {
            let mut v = vec![libc::pollfd { fd: self.listener.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
            for c in &self.clients {
                let mut events = if c.read_closed { 0 } else { libc::POLLIN };
                if !c.outbuf.is_empty() {
                    events |= libc::POLLOUT;
                }
                v.push(libc::pollfd { fd: if c.closed { -1 } else { c.stream.as_raw_fd() }, events, revents: 0 });
            }
            v
        }

        /// Handle poll results; returns what clients sent.
        fn handle(&mut self, pfds: &[libc::pollfd], stdin_once: bool, idle: Option<Duration>) -> Vec<Input> {
            let mut inputs = Vec::new();
            for (c, p) in self.clients.iter_mut().zip(pfds.iter().skip(1)) {
                c.closed |= c.deadline(idle).is_some_and(|t| t <= Instant::now());
                if c.closed {
                    if c.wrote_stdin && stdin_once {
                        inputs.push(Input::Close);
                    }
                    continue;
                }
                if p.revents == 0 {
                    continue;
                }
                if p.revents & libc::POLLOUT != 0 {
                    c.flush();
                }
                if p.revents & libc::POLLERR != 0 {
                    c.closed = true;
                }
                if !c.read_closed && p.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                    let mut buf = [0u8; 32 * 1024];
                    match c.stream.read(&mut buf) {
                        Ok(0) => c.read_closed = true,
                        Ok(n) => {
                            c.activity = Instant::now();
                            c.inbuf.extend_from_slice(&buf[..n]);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => c.closed = true,
                    }
                    while c.inbuf.len() >= 5 {
                        let len = u32::from_be_bytes([c.inbuf[1], c.inbuf[2], c.inbuf[3], c.inbuf[4]]) as usize;
                        if len > super::MAX_PAYLOAD {
                            c.closed = true;
                            break;
                        }
                        if c.inbuf.len() < 5 + len {
                            break;
                        }
                        let kind = c.inbuf[0];
                        let payload: Vec<u8> = c.inbuf[5..5 + len].to_vec();
                        c.inbuf.drain(..5 + len);
                        match kind {
                            0 => {
                                c.wrote_stdin = true;
                                inputs.push(Input::Data(payload));
                            }
                            1 => inputs.push(Input::Close),
                            2 => {
                                let text = String::from_utf8_lossy(&payload).to_string();
                                let mut it = text.split_whitespace().filter_map(|n| n.parse::<u16>().ok());
                                if let (Some(r), Some(cols)) = (it.next(), it.next()) {
                                    inputs.push(Input::Resize(r, cols));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                // POLLHUP is a full disconnect; a write-half close is read as EOF
                // above and the client can still receive output.
                if p.revents & libc::POLLHUP != 0 {
                    c.closed = true;
                }
                if (c.closed || c.read_closed) && c.wrote_stdin && stdin_once {
                    c.wrote_stdin = false;
                    inputs.push(Input::Close);
                }
            }
            if self.clients.iter().any(|c| c.wrote_stdin) {
                self.stdin_used = true;
            }
            self.clients.retain(|c| !c.closed);
            if pfds.first().is_some_and(|p| p.revents != 0) {
                self.accept();
            }
            inputs
        }
    }

    impl Client {
        fn deadline(&self, idle: Option<Duration>) -> Option<Instant> {
            if self.closed {
                return Some(Instant::now());
            }
            idle.map(|d| self.activity + d).into_iter()
                .chain(self.blocked.map(|t| t + Duration::from_secs(60))).min()
        }

        fn flush(&mut self) {
            while !self.outbuf.is_empty() {
                match self.stream.write(&self.outbuf) {
                    Ok(0) => {
                        self.closed = true;
                        return;
                    }
                    Ok(n) => {
                        self.outbuf.drain(..n);
                        self.activity = Instant::now();
                        self.blocked = (!self.outbuf.is_empty()).then_some(self.activity);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        self.closed = true;
                        return;
                    }
                }
            }
        }
    }

    /// Copy output to the log until the container's init exited and its
    /// streams closed; returns the wait status.
    fn pump(
        o: &Opts,
        sigfd: &OwnedFd,
        init: i32,
        outputs: Vec<(OwnedFd, &'static str)>,
        mut stdin: Option<OwnedFd>,
        mut attach: Option<&mut Attach>,
        policy: Policy,
        mut log: LogFile,
        reopen: Reopen,
        oom: &mut OomWatch,
    ) -> Option<i32> {
        // With a terminal, input goes to the pty master (the only output).
        let pty = if o.tty { outputs.first().map(|(fd, _)| fd.as_raw_fd()) } else { None };
        let mut deadlines = [None::<Instant>; 2];
        let mut failed = false;
        let mut write = |log: &mut LogFile, data: &[u8]| {
            if data.is_empty() { return; }
            match log.write(data) {
                Ok(()) => failed = false,
                Err(e) if !failed => {
                    report(&o.bundle, "write CRI log", &e);
                    failed = true;
                }
                Err(_) => {}
            }
        };
        let mut streams: Vec<(Option<OwnedFd>, &'static str, LineSplitter)> =
            outputs.into_iter().map(|(fd, name)| (Some(fd), name, LineSplitter::default())).collect();
        let mut status: Option<i32> = None;
        let mut exited_at: Option<std::time::Instant> = None;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            if status.is_some() && streams.iter().all(|s| s.0.is_none()) {
                break;
            }
            if exited_at.is_some_and(|t| t.elapsed() > std::time::Duration::from_secs(2)) {
                break;
            }
            let mut pfds: Vec<libc::pollfd> = vec![libc::pollfd { fd: sigfd.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
            for (fd, _, _) in &streams {
                pfds.push(libc::pollfd { fd: fd.as_ref().map_or(-1, |f| f.as_raw_fd()), events: libc::POLLIN, revents: 0 });
            }
            let control = pfds.len();
            pfds.push(libc::pollfd { fd: reopen.fd(), events: libc::POLLIN, revents: 0 });
            pfds.push(libc::pollfd { fd: oom.fd(), events: libc::POLLPRI, revents: 0 });
            let attach_at = pfds.len();
            if let Some(a) = attach.as_ref() {
                pfds.extend(a.pollfds());
            }
            let clients = attach.iter().flat_map(|a| a.clients.iter()).filter_map(|c| c.deadline(policy.idle));
            let next = deadlines.iter().copied().flatten().chain(clients)
                .chain(exited_at.map(|t| t + Duration::from_secs(2))).min();
            let timeout = next.map_or(-1, |t| {
                t.saturating_duration_since(Instant::now()).as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32
            });
            // SAFETY: pfds is a valid array of pollfds.
            let n = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as _, timeout) };
            if n < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if pfds[control].revents != 0 && let Err(e) = reopen.handle(&mut log) {
                report(&o.bundle, "reopen CRI log", &e);
            }
            if pfds[control + 1].revents != 0 {
                oom.sample(&log.dir);
            }
            if pfds[0].revents != 0 {
                let mut info = [0u8; 128];
                // SAFETY: draining the signalfd into a local buffer.
                while unsafe { libc::read(sigfd.as_raw_fd(), info.as_mut_ptr().cast(), info.len()) } > 0 {}
                loop {
                    let mut st = 0;
                    // SAFETY: reaping children of this process.
                    let pid = unsafe { libc::waitpid(-1, &mut st, libc::WNOHANG) };
                    if pid <= 0 {
                        break;
                    }
                    if pid == init {
                        status = Some(st);
                        exited_at = Some(std::time::Instant::now());
                    }
                }
            }
            if let Some(a) = attach.as_mut() {
                for input in a.handle(&pfds[attach_at..], o.stdin_once, policy.idle) {
                    match input {
                        Input::Data(data) => {
                            let target = pty.or(stdin.as_ref().map(|f| f.as_raw_fd()));
                            if let Some(fd) = target {
                                write_all_fd(fd, &data);
                            }
                        }
                        Input::Close => {
                            if pty.is_some() {
                                // End of input on a terminal is ^D.
                                if let Some(fd) = pty {
                                    write_all_fd(fd, &[4]);
                                }
                            } else {
                                stdin = None;
                            }
                        }
                        Input::Resize(rows, cols) => {
                            if let Some(fd) = pty {
                                let ws = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
                                // SAFETY: TIOCSWINSZ reads the winsize we pass.
                                unsafe { libc::ioctl(fd, libc::TIOCSWINSZ as _, &ws) };
                            }
                        }
                    }
                }
            }
            for (i, (fd, name, splitter)) in streams.iter_mut().enumerate() {
                if deadlines[i].is_some_and(|t| t <= Instant::now()) {
                    let mut out = Vec::new();
                    let _ = splitter.finish(name, &logs::now(), &mut out);
                    write(&mut log, &out);
                    deadlines[i] = None;
                }
                let revents = pfds[i + 1].revents;
                if revents == 0 || fd.is_none() {
                    continue;
                }
                let raw = fd.as_ref().unwrap().as_raw_fd();
                // SAFETY: reading into our buffer.
                let r = unsafe { libc::read(raw, buf.as_mut_ptr().cast(), buf.len()) };
                if r > 0 {
                    let mut out = Vec::new();
                    let _ = splitter.feed(&buf[..r as usize], name, &logs::now(), &mut out);
                    write(&mut log, &out);
                    deadlines[i] = policy.partial.filter(|_| splitter.has_pending()).map(|d| Instant::now() + d);
                    if let Some(a) = attach.as_mut() {
                        a.broadcast(if *name == "stderr" { 2 } else { 1 }, &buf[..r as usize]);
                    }
                } else if r == 0 || (r < 0 && !matches!(std::io::Error::last_os_error().kind(), std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock)) {
                    // EOF (or EIO from a pty whose other side closed).
                    let mut out = Vec::new();
                    let _ = splitter.finish(name, &logs::now(), &mut out);
                    write(&mut log, &out);
                    deadlines[i] = None;
                    *fd = None;
                }
            }
        }
        for (fd, name, splitter) in streams.iter_mut() {
            if fd.take().is_some() {
                let mut out = Vec::new();
                let _ = splitter.finish(name, &logs::now(), &mut out);
                write(&mut log, &out);
            }
        }
        oom.sample(&log.dir);
        drop(reopen);
        if let Err(e) = log.sync() {
            report(&o.bundle, "sync CRI log", &e);
        }
        status
    }

    fn write_all_fd(fd: i32, mut data: &[u8]) {
        let mut tries = 0;
        while !data.is_empty() && tries < 1000 {
            // SAFETY: writing from our buffer.
            let n = unsafe { libc::write(fd, data.as_ptr().cast(), data.len()) };
            if n > 0 {
                data = &data[n as usize..];
            } else if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(1));
            } else if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            } else {
                return;
            }
        }
    }

    fn finish(o: &Opts, status: Option<i32>, (oom, oom_local): (bool, bool)) -> i64 {
        let finished_at = logs::now();
        let _ = crun(o).arg("delete").arg("-f").arg(&o.id).stdout(Stdio::null()).stderr(Stdio::null()).status();
        super::super::sys::unmount(&o.bundle.join("rootfs"));
        if !o.keep_rootfs {
            for dir in ["upper", "work"] {
                let _ = std::fs::remove_dir_all(o.bundle.join(dir));
            }
        }
        let exit_code = match status {
            Some(st) if libc::WIFEXITED(st) => libc::WEXITSTATUS(st) as i64,
            Some(st) if libc::WIFSIGNALED(st) => 128 + libc::WTERMSIG(st) as i64,
            _ => 255,
        };
        // A worker can be killed while init survives and later exits normally.
        // Keep that history in oom.json without mislabelling a successful exit.
        let oom = oom && status.is_some_and(|s| libc::WIFSIGNALED(s) && libc::WTERMSIG(s) == libc::SIGKILL);
        let record = serde_json::json!({"exitCode": exit_code, "finishedAt": finished_at, "oomKilled": oom, "oomLocal": oom && oom_local});
        let path = o.bundle.join("exit.json");
        let tmp = o.bundle.join("exit.json.tmp");
        if std::fs::write(&tmp, record.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
        exit_code
    }
}
