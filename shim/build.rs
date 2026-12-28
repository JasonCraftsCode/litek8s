// Keep the companion's runtime version tied to the release package.
fn main() {
    println!("cargo:rerun-if-changed=../Cargo.toml");
    let manifest = std::fs::read_to_string("../Cargo.toml").unwrap();
    let version = manifest.lines().find_map(|line| line.strip_prefix("version = \""))
        .and_then(|v| v.strip_suffix('"')).expect("litek8s package version");
    println!("cargo:rustc-env=LITEK8S_VERSION={version}");
}
