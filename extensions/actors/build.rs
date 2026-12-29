// Removing debug symbols or disabling assertions alone does not enable optimization.
use std::env;

pub fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(actors_optimized_release)");
    let flags = env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    // An explicit override can make Cargo's reported opt-level inaccurate.
    if env::var("PROFILE").as_deref() == Ok("release")
        && matches!(
            env::var("OPT_LEVEL").as_deref(),
            Ok("1" | "2" | "3" | "s" | "z")
        )
        && !flags.contains("opt-level")
        && !flags.contains("opt_level")
        // An instrumented release is for collecting counters only.
        && !flags.contains("profile-generate")
        && !flags.contains("profile_generate")
        && !flags.contains("instrument-coverage")
        && !flags.contains("instrument_coverage")
    {
        println!("cargo::rustc-cfg=actors_optimized_release");
    }
}
