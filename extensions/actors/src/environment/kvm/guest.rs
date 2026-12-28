//! Minimal PID 1 for synthetic D3 qualification only. No shell, external
//! credentials, mounted host filesystem, network service or general RPC.
use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
    os::unix::{fs::PermissionsExt, process::CommandExt},
    process::{Command, Stdio},
    thread,
    time::Duration,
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
}

fn filesystems() -> io::Result<()> {
    for (kind, where_, opts) in [
        (c"devtmpfs", c"/dev", c""),
        (c"proc", c"/proc", c""),
        (c"sysfs", c"/sys", c""),
        (c"tmpfs", c"/work", c"size=128m,mode=1777"),
    ] {
        // SAFETY: All arguments are static C strings and the call cannot
        // outlive them. Only the trusted guest supervisor performs mounts.
        if unsafe {
            mount(
                kind.as_ptr(),
                where_.as_ptr(),
                kind.as_ptr(),
                0,
                opts.as_ptr(),
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

// Cargo may report a missing path dependency while loading the manifest
// or during offline resolution. Only the pinned dependency is expected.
fn missing_package(diagnostic: &str) -> bool {
    diagnostic.contains("failed to get `stock-dependency`")
        || diagnostic.contains("no matching package named `stock-dependency` found")
        || (diagnostic.contains("failed to load manifest")
            && diagnostic.contains("/source/vendor/Cargo.toml"))
}

fn run(program: &str, args: &[&str], bytes: &mut u64) -> io::Result<bool> {
    // No caller-supplied arguments. All generated files belong to the
    // anonymous scratch mount. fd 0 and both output pipes are private.
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir("/source")
        .env_clear()
        .env("PATH", "/tool/bin")
        .env("HOME", "/work/home")
        .env("TMPDIR", "/work")
        .env("CARGO_HOME", "/work/cargo")
        .env("CARGO_TARGET_DIR", "/work/target")
        .env("CARGO_BUILD_TARGET", "x86_64-unknown-linux-musl")
        .env(
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER",
            "/tool/bin/rust-lld",
        )
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_BUILD_JOBS", "1")
        .env("RUST_TEST_THREADS", "1")
        .env("LD_LIBRARY_PATH", "/tool/lib:/lib64:/usr/lib64")
        .env("RUSTC", "/tool/bin/rustc")
        .env("RUSTDOC", "/tool/bin/rustdoc")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .gid(65534)
        .uid(65534);
    // SAFETY: the closure only invokes async-signal-safe system calls on
    // stack data before exec. The guest has one unprivileged build UID.
    unsafe {
        command.pre_exec(|| {
            for (resource, limit) in [
                (0, 30),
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
    let mut child = command.spawn()?;
    let take = |input: &mut dyn Read| -> io::Result<Vec<u8>> {
        let mut data = Vec::new();
        input.take(32769).read_to_end(&mut data)?;
        Ok(data)
    };
    let mut stderr = child.stderr.take().unwrap();
    let error = thread::spawn(move || take(&mut stderr));
    let output = take(&mut child.stdout.take().unwrap())?;
    let error = error.join().unwrap()?;
    *bytes += u64::try_from(output.len() + error.len()).unwrap();
    let success = child.wait()?.success();
    if *bytes > 32768 {
        return Err(io::Error::other("output limit"));
    }
    // Only typed status is exported. Never emit raw build or test output.
    if !success {
        let diagnostic = String::from_utf8_lossy(&error);
        if program == "/tool/bin/cargo" && missing_package(&diagnostic) {
            return Err(io::Error::other("missing package"));
        }
        if String::from_utf8_lossy(&output).contains("test result: FAILED") {
            return Ok(false);
        }
        return Err(io::Error::other("recipe rejected"));
    }
    if program == "/tool/bin/cargo"
        && !String::from_utf8_lossy(&output).contains("1 passed; 0 failed; 0 ignored")
    {
        return Err(io::Error::other("missing test"));
    }
    Ok(true)
}

fn supervise() -> io::Result<()> {
    filesystems()?;
    // SAFETY: remove all supplementary groups once, before starting children.
    if unsafe { setgroups(0, std::ptr::null()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if env::vars_os().any(|(k, _)| !matches!(k.to_str(), Some("HOME" | "TERM" | "BOOT_IMAGE"))) {
        return Err(io::Error::other("unexpected guest environment"));
    }
    let devices: Vec<_> = fs::read_dir("/sys/class/net")?.collect::<Result<_, _>>()?;
    if devices.iter().any(|d| d.file_name() != "lo") {
        return Err(io::Error::other("network device"));
    }
    for path in [
        "/source",
        "/source/Cargo.toml",
        "/source/Cargo.lock",
        "/source/src/lib.rs",
        "/tool/bin/rustc",
        "/tool/bin/cargo",
    ] {
        let entry = fs::symlink_metadata(path)?;
        if entry.is_symlink() || entry.permissions().mode() & 0o222 != 0 {
            return Err(io::Error::other("writable input"));
        }
    }
    let nonce = fs::read_to_string("/attempt")?;
    if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("invalid attempt"));
    }
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    println!("ACTORS-READY {nonce} {}", boot.trim());
    io::stdout().flush()?;
    let mut begin = String::new();
    io::stdin().lock().take(64).read_line(&mut begin)?;
    if begin != format!("RUN {nonce}\n") {
        return Err(io::Error::other("unauthorized launch"));
    }
    let mut bytes = 0;
    fs::create_dir("/work/home")?;
    fs::set_permissions("/work/home", fs::Permissions::from_mode(0o777))?;
    // A separately staged, fixed dependency preparation program runs in the
    // same credential-free guest. It cannot mutate the read-only bundle.
    let built = run(
        "/tool/bin/rustc",
        &[
            "--target",
            "x86_64-unknown-linux-musl",
            "-C",
            "linker=/tool/bin/rust-lld",
            "-C",
            "debuginfo=0",
            "-o",
            "/work/prepare",
            "/source/prepare.rs",
        ],
        &mut bytes,
    )?;
    let prepared = built && run("/work/prepare", &[], &mut bytes)?;
    if !prepared || fs::read("/work/prepared")? != b"stock-dependency 1.0.0" {
        return Err(io::Error::other("dependency check failed"));
    }
    let status = match run(
        "/tool/bin/cargo",
        &["test", "--locked", "--offline"],
        &mut bytes,
    ) {
        Ok(true) => "passed",
        Ok(false) => "failed-test",
        Err(e) if e.to_string() == "missing package" => "missing-package",
        Err(e) => return Err(e),
    };
    println!("ACTORS-RESULT {nonce} {} {status} {bytes}", boot.trim());
    io::stdout().flush()?;
    Ok(())
}

fn main() {
    // Refuse any accidental execution outside the dedicated guest.
    if std::process::id() != 1 || !std::path::Path::new("/attempt").is_file() {
        std::process::exit(125)
    }
    if let Err(e) = supervise() {
        let reason = match e.to_string().as_str() {
            "unexpected guest environment" => "environment",
            "writable input" => "input",
            "network device" => "network",
            "output limit" => "output",
            "unauthorized launch" => "approval",
            "recipe rejected" => "recipe",
            "dependency check failed" => "dependency",
            _ => "supervisor",
        };
        println!("ACTORS-ERROR {reason} {}", e.raw_os_error().unwrap_or(0));
    }
    // SAFETY: PID 1 in the disposable VM only. A host deadline independently
    // destroys a machine whose ACPI poweroff fails or stalls.
    unsafe { reboot(0x4321fedc) };
    loop {
        thread::sleep(Duration::from_secs(60))
    }
}

#[cfg(test)]
mod tests {
    use super::missing_package;

    #[test]
    fn cargo_199_offline_and_path_errors_identify_the_pinned_dependency() {
        for message in [
            "error: no matching package named `stock-dependency` found\nlocation searched: /source/vendor",
            "error: failed to get `stock-dependency` as a dependency of package `stock-test`",
            "failed to load manifest at `/source/vendor/Cargo.toml`",
        ] {
            assert!(missing_package(message), "{message}");
        }
        for message in [
            "error: no matching package named `other` found",
            "failed to load manifest at `/source/Cargo.toml`",
            "failed to compile stock-dependency",
            "test result: FAILED",
        ] {
            assert!(!missing_package(message), "{message}");
        }
    }
}
