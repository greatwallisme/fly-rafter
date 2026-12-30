//! Release-link discipline: a cdylib plugin link pulls dependency plugin
//! rlibs whose member objects may carry the strong `DOUGONG_PLUGIN_EXPORTS`
//! definition next to the local table; lld first-wins keeps the local one
//! (local objects precede archives on the command line). Scoped to the
//! links of this package only.
fn main() {
    println!("cargo:rustc-link-arg=-Wl,--allow-multiple-definition");
}
