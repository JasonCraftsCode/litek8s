// Use the same Cargo release evidence as the actor executable. Forward the
// opt-in server linker ordering switch on this package's final link too.
#[path = "../build.rs"]
mod actors;

fn main() {
    actors::main();
    println!("cargo:rerun-if-changed=../build.rs");
    println!("cargo:rerun-if-env-changed=LITEK8S_ORDER_PROFILE");
    if std::env::var_os("LITEK8S_ORDER_PROFILE").is_some() {
        println!("cargo:rerun-if-env-changed=LITEK8S_PGO_ROLES");
        println!("cargo:rerun-if-changed=../../../dev/pgo/coverage");
        println!("cargo:rerun-if-changed=../../../dev/pgo/order.py");
        println!("cargo:rustc-link-arg-bin=litek8s=--litek8s-order");
    }
}
