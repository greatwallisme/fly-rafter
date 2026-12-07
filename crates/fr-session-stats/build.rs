//! Release-link discipline: every cdylib plugin link pulls dependency
//! plugin rlibs whose member objects may carry the strong
//! `DOUGONG_PLUGIN_EXPORTS` definition alongside this crate's own; lld's
//! first-wins keeps the local table (local objects precede archives on the
//! command line). Scoped to this package's links only.
fn main() {
    println!("cargo:rustc-link-arg=-Wl,--allow-multiple-definition");
}
