//! Dedicated Linux PID 1 for non-publishing resource probes. The image
//! contains just this executable, a challenge and one fixed probe name.
use std::{
    fs,
    io::{self, BufRead, Read, Write},
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn mount(
        source: *const i8,
        target: *const i8,
        kind: *const i8,
        flags: u64,
        data: *const i8,
    ) -> i32;
    fn setrlimit(resource: i32, limits: *const [u64; 2]) -> i32;
    fn setgroups(count: usize, groups: *const u32) -> i32;
    fn prctl(option: i32, arg: u64, a: u64, b: u64, c: u64) -> i32;
    fn reboot(command: i32) -> i32;
    fn getuid() -> u32;
}

fn require(ok: bool) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::other("probe failed"))
    }
}

fn setup() -> io::Result<()> {
    for (kind, path, data) in [
        (c"devtmpfs", c"/dev", c""),
        (c"proc", c"/proc", c""),
        (c"sysfs", c"/sys", c""),
        (c"tmpfs", c"/work", c"size=128m,mode=1777"),
    ] {
        // SAFETY: Literal C strings remain valid throughout this call.
        require(
            unsafe {
                mount(
                    kind.as_ptr(),
                    path.as_ptr(),
                    kind.as_ptr(),
                    0,
                    data.as_ptr(),
                )
            } == 0,
        )?;
    }
    // SAFETY: Empty supplementary group list before creating any threads.
    require(unsafe { setgroups(0, std::ptr::null()) } == 0)?;
    for entry in fs::read_dir("/sys/class/net")? {
        require(entry?.file_name() == "lo")?;
    }
    require(fs::read_dir("/work")?.next().is_none())
}

fn process_limit() -> io::Result<()> {
    // The sole build UID already owns this process. Stop at the first
    // rejection and independently cap the number and lifetime of children.
    let mut children = vec![];
    let mut limited = false;
    for _ in 0..48 {
        let child = Command::new("/init")
            .arg("idle")
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match child {
            Ok(child) => children.push(child),
            Err(e) => {
                limited = e.raw_os_error() == Some(11) && children.len() == 47;
                break;
            }
        }
    }
    for mut child in children {
        child.kill()?;
        child.wait()?;
    }
    require(limited)
}

fn disk_limit() -> io::Result<()> {
    let chunk = vec![0u8; 1 << 20];
    for file in ["one", "two"] {
        let mut out = fs::File::create_new(format!("/work/{file}"))?;
        for _ in 0..64 {
            out.write_all(&chunk)?;
        }
    }
    let mut out = fs::File::create_new("/work/three")?;
    require(
        out.write_all(b"x")
            .is_err_and(|e| e.raw_os_error() == Some(28)),
    )
}

fn probe(case: &str, child: &str) -> io::Result<()> {
    // SAFETY: getuid takes no arguments and does not dereference memory.
    require(unsafe { getuid() } == 65534)?;
    require(fs::read_to_string("/proc/self/status")?.contains("NoNewPrivs:\t1"))?;
    if child == "idle" {
        require(case == "processes")?;
        thread::sleep(Duration::from_secs(6));
        return Ok(());
    }
    require(child == "probe")?;
    match case {
        "processes" => process_limit(),
        "memory" => {
            let mut bytes = Vec::<u8>::new();
            bytes.try_reserve_exact(1 << 20).map_err(io::Error::other)?;
            require(bytes.try_reserve_exact(2usize << 30).is_err())
        }
        "disk" => disk_limit(),
        "cpu" => {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(5) {
                std::hint::spin_loop();
            }
            Err(io::Error::other("cpu limit not enforced"))
        }
        "output" => io::stdout().write_all(&[b'x'; 32769]),
        "time" => {
            fs::write("/work/first-tenant", b"private")?;
            io::stdout().write_all(b"armed\n")?;
            io::stdout().flush()?;
            thread::sleep(Duration::from_secs(8));
            Err(io::Error::other("host deadline not enforced"))
        }
        "restart" => {
            require(fs::read_dir("/work")?.next().is_none())?;
            require(
                fs::File::open("/work/first-tenant")
                    .is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
            )?;
            require(
                fs::OpenOptions::new()
                    .write(true)
                    .open("/attempt")
                    .is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied),
            )?;
            fs::write("/work/second-tenant", b"fresh")
        }
        _ => Err(io::Error::other("unknown case")),
    }
}

fn supervise() -> io::Result<()> {
    setup()?;
    let case = fs::read_to_string("/probe")?;
    require(matches!(
        case.as_str(),
        "processes" | "cpu" | "memory" | "disk" | "output" | "time" | "restart"
    ))?;
    let nonce = fs::read_to_string("/attempt")?;
    require(nonce.len() == 32 && nonce.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    let boot = boot.trim();
    println!("ACTORS-READY {nonce} {boot}");
    io::stdout().flush()?;
    let mut grant = String::new();
    io::stdin().lock().take(64).read_line(&mut grant)?;
    require(grant == format!("RUN {nonce}\n"))?;
    let mut command = Command::new("/init");
    command
        .arg("probe")
        .env_clear()
        .current_dir("/work")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .gid(65534)
        .uid(65534);
    let cpu_seconds = if case == "cpu" { 1 } else { 30 };
    // SAFETY: Only system calls with stack data are used between fork and
    // exec. The CPU test intentionally shortens the recipe's 30 s per-process
    // limit to one second. Other limits match the recipe.
    unsafe {
        command.pre_exec(move || {
            for (resource, limit) in [
                (0, cpu_seconds),
                (1, 64 << 20),
                (4, 0),
                (6, 48),
                (7, 128),
                (9, 2u64 << 30),
            ] {
                if setrlimit(resource, &[limit, limit]) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if prctl(38, 1, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let started = Instant::now();
    let mut child = command.spawn()?;
    let mut stdout = child.stdout.take().unwrap();
    if case == "time" {
        let mut marker = [0u8; 6];
        stdout.read_exact(&mut marker)?;
        require(&marker == b"armed\n")?;
        println!("ACTORS-ARMED {nonce} {boot} time");
        io::stdout().flush()?;
        child.wait()?;
        return Err(io::Error::other("host lease exceeded"));
    }
    let count = io::copy(&mut stdout.take(32769), &mut io::sink())?;
    let status = child.wait()?;
    if case == "cpu" {
        require(status.signal() == Some(9) && started.elapsed() >= Duration::from_millis(800))?;
    } else {
        require(status.success())?;
    }
    require(count == if case == "output" { 32769 } else { 0 })?;
    println!("ACTORS-PROBE {nonce} {boot} {case}");
    io::stdout().flush()
}

fn main() {
    if !std::path::Path::new("/attempt").is_file() || !std::path::Path::new("/probe").is_file() {
        std::process::exit(125);
    }
    if std::process::id() != 1 {
        let result = fs::read_to_string("/probe")
            .and_then(|case| probe(&case, &std::env::args().nth(1).unwrap_or_default()));
        std::process::exit(if result.is_ok() { 0 } else { 125 });
    }
    if supervise().is_err() {
        println!("ACTORS-ERROR resource 0");
    }
    // SAFETY: Only PID 1 within this private guest reaches poweroff.
    unsafe { reboot(0x4321fedc) };
}
