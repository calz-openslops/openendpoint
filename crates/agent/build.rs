use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon = manifest.join("../../assets/icons/openendpoint.ico");
    if !icon.is_file() {
        return;
    }
    println!("cargo:rerun-if-changed={}", icon.display());

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc_path = out_dir.join("icon.rc");
    let obj_path = out_dir.join("icon.o");
    let icon_escaped = icon.to_string_lossy().replace('\\', "/");
    let rc_content = format!("1 ICON \"{icon_escaped}\"\n");
    if std::fs::write(&rc_path, rc_content).is_err() {
        return;
    }

    for windres in ["x86_64-w64-mingw32-windres", "windres"] {
        if let Ok(status) = Command::new(windres)
            .arg(&rc_path)
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg(&obj_path)
            .status()
        {
            if status.success() {
                println!("cargo:rustc-link-arg={}", obj_path.display());
                break;
            }
        }
    }
}
