use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

pub fn install_service(config_path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        install_systemd(config_path)
    }
    #[cfg(windows)]
    {
        install_scheduled_task(config_path)
    }
}

pub fn uninstall_service() -> Result<()> {
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("systemctl")
            .args(["disable", "--now", "phoenix-agent"])
            .status();
        let unit = Path::new("/etc/systemd/system/phoenix-agent.service");
        if unit.exists() {
            std::fs::remove_file(unit).ok();
        }
        let _ = std::process::Command::new("systemctl")
            .arg("daemon-reload")
            .status();
        println!("Phoenix agent service removed. State in /var/lib/phoenix was kept.");
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Stop-ScheduledTask -TaskName 'PhoenixAgent' -ErrorAction SilentlyContinue; Unregister-ScheduledTask -TaskName 'PhoenixAgent' -Confirm:$false -ErrorAction SilentlyContinue",
            ])
            .status();
        println!("Phoenix agent scheduled task removed. State in C:\\ProgramData\\Phoenix was kept.");
        Ok(())
    }
}

#[cfg(unix)]
fn is_root() -> bool {
    extern "C" {
        fn geteuid() -> u32;
    }
    unsafe { geteuid() == 0 }
}

#[cfg(unix)]
fn install_systemd(config_path: &Path) -> Result<()> {
    if !is_root() {
        anyhow::bail!("installing the service requires root (use sudo)");
    }
    let current = std::env::current_exe().context("resolving executable")?;
    let install_dir = PathBuf::from("/opt/phoenix");
    let install_bin = install_dir.join("phoenix-agent");
    std::fs::create_dir_all(&install_dir)?;
    std::fs::create_dir_all("/var/lib/phoenix")?;
    std::fs::create_dir_all("/etc/phoenix")?;
    if current != install_bin {
        std::fs::copy(&current, &install_bin)
            .with_context(|| format!("copying agent to {}", install_bin.display()))?;
    }
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&install_bin, std::fs::Permissions::from_mode(0o755))?;

    let unit = format!(
        "[Unit]\nDescription=Phoenix Telemetry Agent\nDocumentation=https://github.com/phoenix-monitor\n\
         After=network-online.target\nWants=network-online.target\n\n\
         [Service]\nType=simple\nExecStart={} run --config {}\n\
         Restart=on-failure\nRestartSec=10\nNice=10\nIOSchedulingClass=idle\n\
         ProtectSystem=strict\nReadWritePaths=/opt/phoenix /var/lib/phoenix /etc/phoenix\n\
         ProtectHome=true\nPrivateTmp=true\nNoNewPrivileges=true\n\n\
         [Install]\nWantedBy=multi-user.target\n",
        install_bin.display(),
        config_path.display()
    );
    std::fs::write("/etc/systemd/system/phoenix-agent.service", unit)?;
    let daemon = std::process::Command::new("systemctl").arg("daemon-reload").status();
    if !matches!(daemon, Ok(s) if s.success()) {
        anyhow::bail!("systemctl daemon-reload failed");
    }
    let enable = std::process::Command::new("systemctl")
        .args(["enable", "--now", "phoenix-agent"])
        .status();
    if !matches!(enable, Ok(s) if s.success()) {
        anyhow::bail!("systemctl enable --now phoenix-agent failed");
    }
    println!("Phoenix agent installed as a systemd service.");
    println!("  binary: {}", install_bin.display());
    println!("  config: {}", config_path.display());
    println!("  state:  /var/lib/phoenix");
    println!("  check:  systemctl status phoenix-agent");
    Ok(())
}

#[cfg(windows)]
fn install_scheduled_task(config_path: &Path) -> Result<()> {
    let current = std::env::current_exe().context("resolving executable")?;
    let state = PathBuf::from(r"C:\ProgramData\Phoenix");
    std::fs::create_dir_all(&state)?;
    let script = state.join("install-task.ps1");
    let body = format!(
        "$ErrorActionPreference='Stop'\n\
         $action = New-ScheduledTaskAction -Execute {} -Argument {}\n\
         $trigger = New-ScheduledTaskTrigger -AtStartup\n\
         $settings = New-ScheduledTaskSettingsSet -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) -ExecutionTimeLimit (New-TimeSpan -Days 3650) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable\n\
         $principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest\n\
         Register-ScheduledTask -TaskName 'PhoenixAgent' -Action $action -Trigger $trigger -Settings $settings -Principal $principal -Force | Out-Null\n\
         Start-ScheduledTask -TaskName 'PhoenixAgent'\n",
        ps_quote(&current.to_string_lossy()),
        ps_quote(&format!("run --config \"{}\"", config_path.display())),
    );
    std::fs::write(&script, body)?;
    let status = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script)
        .status();
    if !matches!(status, Ok(s) if s.success()) {
        anyhow::bail!("failed to register PhoenixAgent scheduled task");
    }
    let _ = std::fs::remove_file(&script);
    println!("Phoenix agent installed as a Windows scheduled task (runs as SYSTEM at boot).");
    println!("  binary: {}", current.display());
    println!("  config: {}", config_path.display());
    println!("  state:  C:\\ProgramData\\Phoenix");
    Ok(())
}

#[cfg(windows)]
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}
