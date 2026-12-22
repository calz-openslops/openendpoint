use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=PHOENIX_AGENT_EXE");
    println!("cargo:rerun-if-env-changed=PHOENIX_AGENT_VERSION");

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let default = manifest.join("../../agents-dist/phoenix-agent-windows-x86_64.exe");
    let candidate = std::env::var("PHOENIX_AGENT_EXE")
        .ok()
        .map(PathBuf::from)
        .unwrap_or(default);
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let embedded = out_dir.join("phoenix-agent-embedded.exe");

    if candidate.is_file() {
        std::fs::copy(&candidate, &embedded).expect("copy embedded agent");
        println!("cargo:rerun-if-changed={}", candidate.display());
        println!("cargo:rustc-env=PHOENIX_EMBEDDED_AGENT={}", embedded.display());
        println!("cargo:rustc-env=PHOENIX_EMBEDDED_AGENT_PRESENT=1");
        println!(
            "cargo:warning=Embedding Windows agent from {}",
            candidate.display()
        );
    } else {
        let stub = "\
PHOENIX_AGENT_STUB
Phoenix installer was built without an embedded agent binary.
Build phoenix-agent for x86_64-pc-windows-gnu, then place it at
agents-dist/phoenix-agent-windows-x86_64.exe (or set PHOENIX_AGENT_EXE)
and rebuild phoenix-installer.
";
        std::fs::write(&embedded, stub).expect("write stub agent");
        println!("cargo:rustc-env=PHOENIX_EMBEDDED_AGENT={}", embedded.display());
        println!("cargo:rustc-env=PHOENIX_EMBEDDED_AGENT_PRESENT=0");
        println!("cargo:warning=No Windows agent binary found; installer contains a stub.");
    }

    let version = std::env::var("PHOENIX_AGENT_VERSION")
        .or_else(|_| std::env::var("CARGO_PKG_VERSION"))
        .unwrap_or_else(|_| "0.1.0".into());
    println!("cargo:rustc-env=PHOENIX_AGENT_VERSION={version}");
}
