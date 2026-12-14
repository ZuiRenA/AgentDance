fn main() {
    #[cfg(target_os = "macos")]
    compile_macos_bridges();
    tauri_build::build();
}

#[cfg(target_os = "macos")]
fn compile_macos_bridges() {
    use std::{env, path::PathBuf, process::Command};

    println!("cargo:rerun-if-changed=src/voice_macos.m");
    println!("cargo:rerun-if-changed=src/open_with_macos.m");
    println!("cargo:rerun-if-changed=src/window_macos.m");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let voice_obj = out_dir.join("voice_macos.o");
    let open_with_obj = out_dir.join("open_with_macos.o");
    let window_obj = out_dir.join("window_macos.o");
    let lib = out_dir.join("libmacos_bridges.a");

    for (src, obj) in [
        ("src/voice_macos.m", &voice_obj),
        ("src/open_with_macos.m", &open_with_obj),
        ("src/window_macos.m", &window_obj),
    ] {
        let cc_status = Command::new("clang")
            .args(["-fobjc-arc", "-O2", "-Wall", "-Wextra", "-c", src, "-o"])
            .arg(obj)
            .status()
            .unwrap_or_else(|e| panic!("failed to invoke clang for {src}: {e}"));
        assert!(cc_status.success(), "clang failed compiling {src}");
    }

    let ar_status = Command::new("ar")
        .args(["rcs"])
        .arg(&lib)
        .arg(&voice_obj)
        .arg(&open_with_obj)
        .arg(&window_obj)
        .status()
        .expect("failed to invoke ar for libmacos_bridges.a");
    assert!(ar_status.success(), "ar failed archiving libmacos_bridges.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=macos_bridges");
    println!("cargo:rustc-link-lib=framework=Speech");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=CoreGraphics");
    println!("cargo:rustc-link-lib=framework=UniformTypeIdentifiers");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
