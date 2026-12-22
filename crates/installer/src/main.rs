#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

//! One-time Windows installer for the Phoenix telemetry agent.
//! The agent binary is embedded at build time. The installer writes it to
//! `C:\Program Files\Phoenix`, enrolls the machine against the supplied server,
//! and registers the `PhoenixAgent` scheduled task so collection starts at boot.
//!
//! Usage (elevated PowerShell):
//!   Phoenix-Agent-Setup.exe --server https://phoenix.example.com --key phx_enroll_...
//!
//! Double-clicking the installer prompts for the server URL and enrollment key.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const EMBEDDED_AGENT: &[u8] = include_bytes!(env!("PHOENIX_EMBEDDED_AGENT"));
const AGENT_PRESENT: &str = env!("PHOENIX_EMBEDDED_AGENT_PRESENT");
const AGENT_VERSION: &str = env!("PHOENIX_AGENT_VERSION");

const TASK_NAME: &str = "PhoenixAgent";

#[derive(Debug, Default, Clone)]
struct Args {
    server: Option<String>,
    key: Option<String>,
    name: Option<String>,
    tags: Option<String>,
    insecure: bool,
    uninstall: bool,
    purge: bool,
    interactive: bool,
    silent: bool,
    help: bool,
}

fn main() {
    let args = match parse_args() {
        Ok(args) => args,
        Err(err) => {
            eprintln!("error: {err}");
            print_usage();
            std::process::exit(2);
        }
    };

    if args.help {
        print_usage();
        return;
    }

    #[cfg(not(windows))]
    {
        eprintln!(
            "This installer targets Windows. On Linux use the generated install.sh or the .deb/.rpm package."
        );
        std::process::exit(1);
    }

    #[cfg(windows)]
    run_windows(args);
}

fn parse_args() -> anyhow::Result<Args> {
    let mut out = Args::default();
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let mut take = |name: &str| -> anyhow::Result<String> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            iter.next()
                .ok_or_else(|| anyhow::anyhow!("{name} needs a value"))
        };
        match flag.as_str() {
            "--server" | "-s" => out.server = Some(take("--server")?),
            "--key" | "-k" => out.key = Some(take("--key")?),
            "--name" | "-n" => out.name = Some(take("--name")?),
            "--tags" | "-t" => out.tags = Some(take("--tags")?),
            "--insecure" => out.insecure = true,
            "--uninstall" | "--remove" => out.uninstall = true,
            "--purge" => out.purge = true,
            "--interactive" => out.interactive = true,
            "--silent" | "--quiet" => out.silent = true,
            "--help" | "-h" | "/?" => out.help = true,
            other => anyhow::bail!("unknown option {other}"),
        }
    }
    Ok(out)
}

fn print_usage() {
    println!(
        "Phoenix agent installer {AGENT_VERSION}\n\
         \n\
         Usage:\n\
         \x20 Phoenix-Agent-Setup.exe --server <URL> --key <enrollment-key> [options]\n\
         \n\
         Options:\n\
         \x20 --server, -s <URL>       Phoenix server base URL (http:// or https://)\n\
         \x20 --key, -k <KEY>          Enrollment key from Settings → Deployment\n\
         \x20 --name, -n <NAME>        Display name for this machine (default: hostname)\n\
         \x20 --tags, -t <a,b>         Comma separated tags\n\
         \x20 --insecure               Skip TLS verification (lab / self-signed only)\n\
         \x20 --uninstall              Remove the scheduled task and service\n\
         \x20 --purge                  With --uninstall, also delete config and state\n\
         \x20 --silent, --quiet        Never prompt; fail if required values are missing\n\
         \x20 --interactive            Prompt for missing server and key\n\
         \x20 --help, -h               Show this help\n\
         \n\
         Double-click without arguments to use the interactive prompt."
    );
}

#[cfg(not(windows))]
#[allow(dead_code)]
fn _silence_unused(_: &Args) {}

#[cfg(windows)]
fn run_windows(mut args: Args) {
    if args.uninstall {
        if !is_admin() {
            elevate(&args);
        }
        if let Err(err) = uninstall(&args) {
            eprintln!("✗ uninstall failed: {err:#}");
            std::process::exit(1);
        }
        return;
    }

    if AGENT_PRESENT != "1" {
        eprintln!(
            "✗ this installer was built without an embedded agent binary.\n  Build phoenix-agent for x86_64-pc-windows-gnu and rebuild the installer."
        );
        std::process::exit(1);
    }

    // Ask for credentials before elevation so the UAC prompt appears once and
    // the elevated child receives everything it needs on its command line.
    let needs_prompt = args.server.is_none() || args.key.is_none();
    if needs_prompt && args.silent {
        eprintln!("✗ --server and --key are required with --silent");
        std::process::exit(2);
    }
    if needs_prompt {
        args.interactive = true;
    }
    if !is_admin() {
        elevate(&args);
    }

    if let Err(err) = install(&mut args) {
        eprintln!("\n✗ installation failed: {err:#}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn install(args: &mut Args) -> anyhow::Result<()> {
    println!("Phoenix agent installer {AGENT_VERSION}");
    println!("────────────────────────────────────────────");

    if args.interactive {
        if args.server.is_none() {
            args.server = Some(prompt("Phoenix server URL", Some("http://localhost:5555"))?);
        }
        if args.key.is_none() {
            args.key = Some(prompt("Enrollment key", None)?);
        }
    }

    let mut server = args
        .server
        .clone()
        .ok_or_else(|| anyhow::anyhow!("server URL is required"))?;
    let key = args
        .key
        .clone()
        .ok_or_else(|| anyhow::anyhow!("enrollment key is required"))?;
    if !(server.starts_with("http://") || server.starts_with("https://")) {
        anyhow::bail!("server URL must start with http:// or https://");
    }
    while server.ends_with('/') {
        server.pop();
    }

    let install_dir = install_dir();
    let config = config_path();
    let state = state_dir();
    std::fs::create_dir_all(&install_dir)?;
    std::fs::create_dir_all(&state)?;

    println!("→ stopping any existing Phoenix agent");
    stop_agent();

    println!("→ installing agent binary to {}", install_dir.display());
    let agent = write_agent(&install_dir)?;

    // Keep a copy of the installer itself so Add/Remove Programs can uninstall.
    let current = std::env::current_exe()?;
    let setup_copy = install_dir.join("phoenix-setup.exe");
    if current != setup_copy {
        if let Err(err) = std::fs::copy(&current, &setup_copy) {
            println!("  (could not copy installer for uninstall entry: {err})");
        }
    }

    println!("→ enrolling with {server}");
    let mut enroll = vec![
        "enroll".to_string(),
        "--server".into(),
        server.clone(),
        "--key".into(),
        key,
    ];
    if let Some(name) = args.name.as_ref().filter(|s| !s.trim().is_empty()) {
        enroll.push("--name".into());
        enroll.push(name.trim().to_string());
    }
    if let Some(tags) = args.tags.as_ref().filter(|s| !s.trim().is_empty()) {
        enroll.push("--tags".into());
        enroll.push(tags.trim().to_string());
    }
    if args.insecure {
        enroll.push("--insecure".into());
    }
    if let Err(err) = run_agent(&agent, &config, &enroll) {
        eprintln!("\n✗ enrollment failed: {err:#}");
        eprintln!("  Check the server URL and enrollment key, then run the installer again.");
        // If an older configuration exists, bring the old agent back online.
        if config.is_file() {
            let _ = run_agent(
                &agent,
                &config,
                &["install-service".to_string()],
            );
        }
        return Err(err);
    }

    println!("→ registering the PhoenixAgent scheduled task");
    run_agent(&agent, &config, &["install-service".to_string()])?;

    let _ = write_uninstall_entry(&install_dir, &agent);

    println!();
    println!("✅ Phoenix agent installed and running.");
    println!("   binary: {}", agent.display());
    println!("   config: {}", config.display());
    println!("   check:  Get-ScheduledTask -TaskName {TASK_NAME}");
    println!("   logs:   {}", state.join("agent.log").display());
    Ok(())
}

#[cfg(windows)]
fn uninstall(args: &Args) -> anyhow::Result<()> {
    println!("Phoenix agent uninstaller");
    println!("────────────────────────────────────────────");
    let install_dir = install_dir();
    let agent = install_dir.join("phoenix-agent.exe");
    let config = config_path();

    println!("→ stopping the PhoenixAgent task");
    stop_agent();
    if agent.is_file() {
        let _ = run_agent(&agent, &config, &["uninstall-service".to_string()]);
    } else {
        let _ = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Stop-ScheduledTask -TaskName 'PhoenixAgent' -ErrorAction SilentlyContinue; Unregister-ScheduledTask -TaskName 'PhoenixAgent' -Confirm:$false -ErrorAction SilentlyContinue",
            ])
            .status();
    }

    let _ = Command::new("reg.exe")
        .args([
            "delete",
            r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\PhoenixAgent",
            "/f",
        ])
        .status();

    if args.purge {
        println!("→ removing configuration, state and binaries");
        let _ = std::fs::remove_dir_all(state_dir());
        // The running uninstaller may live inside install_dir, so remove it
        // after this process exits.
        schedule_dir_removal(&install_dir);
    } else {
        println!("  configuration and state were kept (use --purge to delete them)");
    }

    println!();
    println!("✅ Phoenix agent uninstalled.");
    Ok(())
}

#[cfg(windows)]
fn install_dir() -> PathBuf {
    std::env::var_os("PHOENIX_INSTALL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\Phoenix"))
}

#[cfg(windows)]
fn state_dir() -> PathBuf {
    std::env::var_os("PHOENIX_STATE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData\Phoenix"))
}

#[cfg(windows)]
fn config_path() -> PathBuf {
    std::env::var_os("PHOENIX_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| state_dir().join("agent.toml"))
}

#[cfg(windows)]
fn write_agent(dir: &Path) -> anyhow::Result<PathBuf> {
    let target = dir.join("phoenix-agent.exe");
    let tmp = dir.join("phoenix-agent.exe.new");
    // Ensure the previous binary is gone so a locked file cannot silently win.
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(&tmp, EMBEDDED_AGENT)?;
    if target.exists() {
        let _ = std::fs::remove_file(&target);
    }
    if std::fs::rename(&tmp, &target).is_err() {
        std::fs::copy(&tmp, &target)?;
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(target)
}

#[cfg(windows)]
fn run_agent(agent: &Path, config: &Path, args: &[String]) -> anyhow::Result<()> {
    let status = Command::new(agent)
        .arg("--config")
        .arg(config)
        .args(args)
        .status()
        .map_err(|e| anyhow::anyhow!("cannot run {}: {e}", agent.display()))?;
    if !status.success() {
        anyhow::bail!("{} {:?} exited with {status}", agent.display(), args);
    }
    Ok(())
}

#[cfg(windows)]
fn stop_agent() {
    let _ = Command::new("schtasks.exe")
        .args(["/End", "/TN", TASK_NAME])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = Command::new("taskkill.exe")
        .args(["/F", "/IM", "phoenix-agent.exe"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    std::thread::sleep(std::time::Duration::from_millis(900));
}

#[cfg(windows)]
fn is_admin() -> bool {
    Command::new("net")
        .arg("session")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(windows)]
fn elevate(args: &Args) -> ! {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800;
    let exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => {
            eprintln!("✗ cannot resolve installer path: {err}");
            std::process::exit(1);
        }
    };

    let mut parts: Vec<String> = std::env::args().skip(1).collect();
    if args.interactive && !parts.iter().any(|p| p == "--interactive") {
        parts.push("--interactive".into());
    }
    let list = parts
        .iter()
        .map(|p| ps_quote(p))
        .collect::<Vec<_>>()
        .join(", ");
    let script = format!(
        "$ErrorActionPreference='Stop'; $p = Start-Process -FilePath {exe} -ArgumentList @({list}) -Verb RunAs -Wait -PassThru; exit $p.ExitCode",
        exe = ps_quote(&exe.to_string_lossy()),
        list = list
    );
    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    match status {
        Ok(s) => std::process::exit(s.code().unwrap_or(1)),
        Err(err) => {
            eprintln!("✗ elevation failed: {err}");
            std::process::exit(1);
        }
    }
}

#[cfg(windows)]
fn prompt(label: &str, default: Option<&str>) -> anyhow::Result<String> {
    loop {
        match default {
            Some(value) => print!("{label} [{value}]: "),
            None => print!("{label}: "),
        }
        io::stdout().flush()?;
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            anyhow::bail!("no input available");
        }
        let value = line.trim().to_string();
        if !value.is_empty() {
            return Ok(value);
        }
        if let Some(default) = default {
            return Ok(default.to_string());
        }
        eprintln!("A value is required.");
    }
}

#[cfg(windows)]
fn write_uninstall_entry(install_dir: &Path, agent: &Path) -> anyhow::Result<()> {
    let setup = install_dir.join("phoenix-setup.exe");
    let uninstall = format!("\"{}\" --uninstall --purge", setup.display());
    let quiet = format!("\"{}\" --uninstall --purge --silent", setup.display());
    let entries: [(&str, &str, &str); 8] = [
        ("DisplayName", "REG_SZ", "Phoenix Agent"),
        ("DisplayVersion", "REG_SZ", AGENT_VERSION),
        ("Publisher", "REG_SZ", "Phoenix"),
        ("InstallLocation", "REG_SZ", &install_dir.to_string_lossy()),
        ("DisplayIcon", "REG_SZ", &agent.to_string_lossy()),
        ("UninstallString", "REG_SZ", &uninstall),
        ("QuietUninstallString", "REG_SZ", &quiet),
        ("NoModify", "REG_DWORD", "1"),
    ];
    let key = r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\PhoenixAgent";
    for (name, ty, value) in entries {
        let _ = Command::new("reg.exe")
            .args(["add", key, "/v", name, "/t", ty, "/d", value, "/f"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = Command::new("reg.exe")
        .args(["add", key, "/v", "NoRepair", "/t", "REG_DWORD", "/d", "1", "/f"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}

#[cfg(windows)]
fn schedule_dir_removal(dir: &Path) {
    let command = format!(
        "timeout /t 2 /nobreak >nul & rmdir /s /q \"{}\"",
        dir.display()
    );
    let _ = Command::new("cmd.exe").args(["/C", &command]).spawn();
}

#[cfg(windows)]
fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}
