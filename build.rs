fn main() {
    slint_build::compile_with_config("ui/app.slint", slint_build::CompilerConfiguration::new().with_style("fluent-dark".into())).unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resource();
    }
}

/// Icône et version dans l'exe.
fn windows_resource() {
    use std::process::Command;
    println!("cargo:rerun-if-changed=assets/prisme.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let gnu = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu");
    if gnu {
        let obj = out.join("prisme_rc.o");
        let tool = if cfg!(windows) { "windres" } else { "x86_64-w64-mingw32-windres" };
        let ok = Command::new(tool).args(["-I", "assets", "assets/prisme.rc", "-O", "coff", "-o"]).arg(&obj).status().is_ok_and(|s| s.success());
        if ok {
            println!("cargo:rustc-link-arg-bins={}", obj.display());
            return;
        }
    }
    println!("cargo:warning=icône de l'exe non intégrée (windres absent)");
}
