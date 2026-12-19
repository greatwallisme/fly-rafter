//! Release-link discipline: a test or plugin link pulls dependency plugin
//! rlibs whose member objects may carry their own `DOUGONG_PLUGIN_EXPORTS`
//! definition next to this artifact's table; lld first-wins is safe here
//! because only the final dylib's table is registered with the host.
fn main() {
    println!("cargo:rustc-link-arg=-Wl,--allow-multiple-definition");
}
