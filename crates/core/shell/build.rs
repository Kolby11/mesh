fn main() {
    println!("cargo:rustc-check-cfg=cfg(mesh_spa_sync_timeline)");
    if std::env::var_os("CARGO_FEATURE_GPU").is_some()
        && pkg_config::Config::new()
            .cargo_metadata(false)
            .atleast_version("1.6.0")
            .probe("libpipewire-0.3")
            .is_ok()
    {
        println!("cargo:rustc-cfg=mesh_spa_sync_timeline");
    }
}
