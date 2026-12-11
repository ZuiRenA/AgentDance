fn main() {
    #[cfg(target_os = "macos")]
    compile_macos_voice();
    tauri_build::build();
}

#[cfg(target_os = "macos")]
fn compile_macos_voice() {
    use std::{env, path::PathBuf, process::Command};

    println!("cargo:rerun-if-changed=src/voice_macos.m");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    let obj = out_dir.join("voice_macos.o");
    let lib = out_dir.join("libvoice_macos.a");

    let cc_status = Command::new("clang")
        .args(["-fobjc-arc", "-O2", "-Wall", "-Wextra", "-c", "src/voice_macos.m", "-o"])
        .arg(&obj)
        .status()
        .expect("failed to invoke clang for voice_macos.m");
    assert!(cc_status.success(), "clang failed compiling src/voice_macos.m");

    let ar_status = Command::new("ar")
        .args(["rcs"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .expect("failed to invoke ar for libvoice_macos.a");
    assert!(ar_status.success(), "ar failed archiving libvoice_macos.a");

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=voice_macos");
    println!("cargo:rustc-link-lib=framework=Speech");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
