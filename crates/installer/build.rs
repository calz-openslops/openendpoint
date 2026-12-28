use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=OPENENDPOINT_AGENT_EXE");
    println!("cargo:rerun-if-env-changed=OPENENDPOINT_AGENT_VERSION");

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let default = manifest.join("../../agents-dist/openendpoint-agent-windows-x86_64.exe");
    let candidate = std::env::var("OPENENDPOINT_AGENT_EXE")
        .ok()
        .map(PathBuf::from)
        .unwrap_or(default);
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let embedded = out_dir.join("openendpoint-agent-embedded.exe");

    if candidate.is_file() {
        std::fs::copy(&candidate, &embedded).expect("copy embedded agent");
        println!("cargo:rerun-if-changed={}", candidate.display());
        println!("cargo:rustc-env=OPENENDPOINT_EMBEDDED_AGENT={}", embedded.display());
        println!("cargo:rustc-env=OPENENDPOINT_EMBEDDED_AGENT_PRESENT=1");
        println!(
            "cargo:warning=Embedding Windows agent from {}",
            candidate.display()
        );
    } else {
        let stub = "\
OPENENDPOINT_AGENT_STUB
OpenEndpoint installer was built without an embedded agent binary.
Build openendpoint-agent for x86_64-pc-windows-gnu, then place it at
agents-dist/openendpoint-agent-windows-x86_64.exe (or set OPENENDPOINT_AGENT_EXE)
and rebuild openendpoint-installer.
";
        std::fs::write(&embedded, stub).expect("write stub agent");
        println!("cargo:rustc-env=OPENENDPOINT_EMBEDDED_AGENT={}", embedded.display());
        println!("cargo:rustc-env=OPENENDPOINT_EMBEDDED_AGENT_PRESENT=0");
        println!("cargo:warning=No Windows agent binary found; installer contains a stub.");
    }

    let version = std::env::var("OPENENDPOINT_AGENT_VERSION")
        .or_else(|_| std::env::var("CARGO_PKG_VERSION"))
        .unwrap_or_else(|_| "0.4.0".into());
    println!("cargo:rustc-env=OPENENDPOINT_AGENT_VERSION={version}");

    // Embed OpenEndpoint .ico into the Windows Setup executable when windres is available.
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        let icon = manifest.join("../../assets/icons/openendpoint.ico");
        if icon.is_file() {
            println!("cargo:rerun-if-changed={}", icon.display());
            let rc_path = out_dir.join("installer_icon.rc");
            let obj_path = out_dir.join("installer_icon.o");
            let icon_escaped = icon.to_string_lossy().replace('\\', "/");
            if std::fs::write(&rc_path, format!("1 ICON \"{icon_escaped}\"\n")).is_ok() {
                for windres in ["x86_64-w64-mingw32-windres", "windres"] {
                    if let Ok(st) = std::process::Command::new(windres)
                        .arg(&rc_path)
                        .arg("-O")
                        .arg("coff")
                        .arg("-o")
                        .arg(&obj_path)
                        .status()
                    {
                        if st.success() {
                            println!("cargo:rustc-link-arg={}", obj_path.display());
                            break;
                        }
                    }
                }
            }
        }
    }
}
