//! Entry point of the standalone Linux monitor. Preserve argv[1] for adoption,
//! resource accounting and existing shim tooling.
#[allow(dead_code)]
mod logs;
#[allow(dead_code)]
mod log_policy;
mod log_writer;
mod shim_io;
mod shim;
#[cfg(any(target_os = "linux", test))]
#[allow(dead_code)]
mod monitor_state;
#[cfg(target_os = "linux")]
#[path = "shim_sys.rs"]
mod sys;

fn main() {
    let args: Vec<_> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--version") => println!("litek8s-shim {}", env!("LITEK8S_VERSION")),
        Some("crun-shim") => shim::main(&args[2..]),
        Some("crun-pause" | "crun-pause-v1") => shim::pause_main(&args[2..]),
        _ => {
            eprintln!("expected crun-shim or crun-pause");
            std::process::exit(2);
        }
    }
}
