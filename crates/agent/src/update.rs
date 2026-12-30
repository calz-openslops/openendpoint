use anyhow::{Context, Result};
use openendpoint_common::{UpdateInfo, UpdateStatus};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Download, verify and stage an update, then hand off to a detached updater.
pub async fn apply_update(
    client: &crate::client::ApiClient,
    state_dir: &Path,
    config_path: &Path,
    update: &UpdateInfo,
) -> Result<()> {
    let bytes = client.download(&update.url).await?;
    if update.size > 0 && bytes.len() as u64 != update.size {
        anyhow::bail!(
            "update size mismatch (expected {}, got {})",
            update.size,
            bytes.len()
        );
    }
    let sha = hex::encode(Sha256::digest(&bytes));
    if !update.sha256.is_empty() && !sha.eq_ignore_ascii_case(&update.sha256) {
        anyhow::bail!("update checksum mismatch");
    }
    std::fs::create_dir_all(state_dir)?;
    let current = std::env::current_exe().context("resolving current executable")?;

    write_pending(state_dir, update, env!("CARGO_PKG_VERSION"))?;

    #[cfg(unix)]
    {
        let new_path = current.with_extension("new");
        std::fs::write(&new_path, &bytes)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new_path, std::fs::Permissions::from_mode(0o755))?;
        let script = state_dir.join("openendpoint-updater.sh");
        let body = format!(
            "#!/bin/sh\nset -e\nPID=\"$1\"\nNEW={new}\nEXE={exe}\nCFG={cfg}\n\
             while kill -0 \"$PID\" 2>/dev/null; do sleep 1; done\n\
             cp -f \"$NEW\" \"$EXE\"\nchmod 755 \"$EXE\"\nrm -f \"$NEW\"\n\
             if command -v systemctl >/dev/null 2>&1 && systemctl is-enabled openendpoint-agent >/dev/null 2>&1; then\n\
               systemctl restart openendpoint-agent\n\
             else\n  nohup \"$EXE\" run --config \"$CFG\" >/dev/null 2>&1 &\nfi\n\
             rm -f \"$0\"\n",
            new = shell_quote(&new_path.to_string_lossy()),
            exe = shell_quote(&current.to_string_lossy()),
            cfg = shell_quote(&config_path.to_string_lossy()),
        );
        std::fs::write(&script, body)?;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
        let unit = format!("openendpoint-agent-updater-{}", std::process::id());
        let status = std::process::Command::new("systemd-run")
            .args(["--quiet", "--collect", "--unit", &unit, "/bin/sh"])
            .arg(&script)
            .arg(std::process::id().to_string())
            .status();
        if !matches!(status, Ok(s) if s.success()) {
            tracing::warn!("systemd-run unavailable; launching updater directly");
            std::process::Command::new("setsid")
                .arg("sh")
                .arg(&script)
                .arg(std::process::id().to_string())
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .context("spawning updater")?;
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let new_path = state_dir.join("openendpoint-agent.new.exe");
        std::fs::write(&new_path, &bytes)?;
        let script = state_dir.join("openendpoint-updater.ps1");
        let body = format!(
            "$ErrorActionPreference='SilentlyContinue'\n\
             Start-Sleep -Seconds 2\n\
             $new={new}\n$exe={exe}\n$cfg={cfg}\n\
             Stop-ScheduledTask -TaskName 'OpenEndpointAgent'\n\
             Start-Sleep -Seconds 2\n\
             Stop-Process -Name 'openendpoint-agent' -Force\n\
             for ($i = 0; $i -lt 8; $i++) {{\n\
               try {{ Copy-Item -Force -ErrorAction Stop $new $exe; break }} catch {{ Start-Sleep -Milliseconds 800; Stop-Process -Name 'openendpoint-agent' -Force }}\n\
             }}\n\
             $uninst = 'HKLM:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\OpenEndpointAgent'\n\
             if (Test-Path $uninst) {{ Set-ItemProperty -Path $uninst -Name 'DisplayVersion' -Value {ver} }}\n\
             $task = Get-ScheduledTask -TaskName 'OpenEndpointAgent'\n\
             if ($task) {{ Start-ScheduledTask -TaskName 'OpenEndpointAgent' }} else {{ Start-Process -FilePath $exe -ArgumentList @('run','--config',$cfg) -WindowStyle Hidden }}\n\
             Remove-Item -Force $new\nRemove-Item -Force $PSCommandPath\n\
             Unregister-ScheduledTask -TaskName 'OpenEndpointAgentUpdater' -Confirm:$false\n",
            new = ps_quote(&new_path.to_string_lossy()),
            exe = ps_quote(&current.to_string_lossy()),
            cfg = ps_quote(&config_path.to_string_lossy()),
            ver = ps_quote(&update.version),
        );
        std::fs::write(&script, body)?;
        let tr = format!(
            "powershell.exe -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File \"{}\"",
            script.display()
        );
        let status = std::process::Command::new("schtasks.exe")
            .args([
                "/Create", "/TN", "OpenEndpointAgentUpdater", "/TR", &tr,
                "/SC", "ONCE", "/ST", "23:59", "/RU", "SYSTEM", "/RL", "HIGHEST", "/F",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        if !matches!(status, Ok(s) if s.success()) {
            anyhow::bail!("failed to create updater task");
        }
        let _ = std::process::Command::new("schtasks.exe")
            .args(["/Run", "/TN", "OpenEndpointAgentUpdater"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }

    Ok(())
}

fn write_pending(state_dir: &Path, update: &UpdateInfo, from: &str) -> Result<()> {
    let value = serde_json::json!({
        "from_version": from,
        "to_version": update.version,
        "ts": openendpoint_common::now_ms(),
    });
    std::fs::write(state_dir.join("pending_update.json"), serde_json::to_vec(&value)?)?;
    Ok(())
}

/// Called at agent startup: if we just updated, report the outcome once.
pub fn take_startup_update_status(state_dir: &Path) -> Option<UpdateStatus> {
    let path = state_dir.join("pending_update.json");
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let from_version = v.get("from_version")?.as_str()?.to_string();
    let to_version = v.get("to_version")?.as_str()?.to_string();
    let success = env!("CARGO_PKG_VERSION") == to_version;
    Some(UpdateStatus {
        from_version,
        to_version,
        success,
        message: if success {
            "self-update applied".into()
        } else {
            format!("running version {} after update attempt", env!("CARGO_PKG_VERSION"))
        },
    })
}

pub fn update_due(current: &str, update: &UpdateInfo, pending: bool) -> bool {
    if pending {
        return true;
    }
    let cur = semver::Version::parse(current.trim_start_matches('v'));
    let new = semver::Version::parse(update.version.trim_start_matches('v'));
    match (cur, new) {
        (Ok(c), Ok(n)) => n > c,
        _ => true,
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(windows)]
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[allow(dead_code)]
fn _unused(_: PathBuf) {}
