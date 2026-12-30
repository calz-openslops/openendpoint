//! Lightweight native OS Endpoint Agent UI (`openendpoint-agent ui`)
//! Built specifically for old/low-resource hardware — zero Electron or WebView overhead.
//! Primary purpose: view agent connection status and check/apply newer agent versions.

use crate::client::ApiClient;
use crate::config::AgentSettings;
use crate::update;
use anyhow::Result;
use std::path::{Path, PathBuf};

/// CLI command: check for or apply an agent update immediately.
pub async fn cli_update(config_path: &PathBuf, check_only: bool, force: bool) -> Result<()> {
    let cfg = AgentSettings::load(config_path)?;
    let client = ApiClient::new(
        &cfg.server_url,
        &cfg.agent_key,
        cfg.insecure_tls,
        cfg.ca_cert_path.as_deref(),
    )?;
    let current = env!("CARGO_PKG_VERSION");

    println!("OpenEndpoint Agent v{current}");
    println!("Checking {} for updates…", cfg.server_url);

    let Some(latest) = client.check_latest().await? else {
        println!("No agent package published on server for {}/{}.", std::env::consts::OS, std::env::consts::ARCH);
        return Ok(());
    };

    let due = update::update_due(current, &latest, force);
    if !due {
        println!("Already up to date (latest: v{}).", latest.version);
        return Ok(());
    }

    println!("New version available: v{} ({})", latest.version, latest.notes);
    if check_only {
        println!("Run `openendpoint-agent update` to install.");
        return Ok(());
    }

    println!("Downloading and verifying v{}…", latest.version);
    update::apply_update(&client, &cfg.state_path(), config_path, &latest).await?;
    println!("Update staged — restarting OpenEndpoint agent service.");
    Ok(())
}

/// Launch the native OS Agent Updater UI (Windows native WinForms / Linux native zenity or kdialog).
pub async fn launch_native_ui(config_path: &PathBuf) -> Result<()> {
    let cfg = AgentSettings::load(config_path).ok();
    let current = env!("CARGO_PKG_VERSION");

    let (server_url, agent_name, latest_info) = if let Some(ref c) = cfg {
        let latest = match ApiClient::new(
            &c.server_url,
            &c.agent_key,
            c.insecure_tls,
            c.ca_cert_path.as_deref(),
        ) {
            Ok(client) => client.check_latest().await.ok().flatten(),
            Err(_) => None,
        };
        let proto_tag = if c.server_url.starts_with("https://") {
            " (HTTPS)"
        } else {
            " (HTTP)"
        };
        (format!("{}{proto_tag}", c.server_url), c.name.clone(), latest)
    } else {
        ("Not enrolled".to_string(), crate::config::hostname(), None)
    };

    let latest_ver = latest_info
        .as_ref()
        .map(|u| u.version.clone())
        .unwrap_or_else(|| current.to_string());
    let has_update = latest_info
        .as_ref()
        .map(|u| update::update_due(current, u, false))
        .unwrap_or(false);

    #[cfg(windows)]
    {
        return run_windows_native_ui(
            config_path,
            &agent_name,
            &server_url,
            current,
            &latest_ver,
            has_update,
        );
    }

    #[cfg(not(windows))]
    {
        return run_linux_native_ui(
            config_path,
            cfg.as_ref(),
            &agent_name,
            &server_url,
            current,
            &latest_ver,
            has_update,
            latest_info.as_ref(),
        )
        .await;
    }
}

#[cfg(windows)]
fn run_windows_native_ui(
    config_path: &Path,
    agent_name: &str,
    server_url: &str,
    current: &str,
    latest_ver: &str,
    has_update: bool,
) -> Result<()> {
    let exe = std::env::current_exe()?;
    let script_path = std::env::temp_dir().join("openendpoint-agent-ui.ps1");
    let status_text = if has_update {
        format!("Update available: v{latest_ver} (installed: v{current})")
    } else {
        format!("Up to date (v{current})")
    };
    let ps = format!(
        r#"Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[System.Windows.Forms.Application]::EnableVisualStyles()

$form = New-Object System.Windows.Forms.Form
$form.Text = 'openendpoint Agent · v{current}'
$form.Size = New-Object System.Drawing.Size(440, 290)
$form.StartPosition = 'CenterScreen'
$form.FormBorderStyle = 'FixedDialog'
$form.MaximizeBox = $false
$form.BackColor = [System.Drawing.Color]::FromArgb(251, 251, 254)

$title = New-Object System.Windows.Forms.Label
$title.Text = 'openendpoint'
$title.Font = New-Object System.Drawing.Font('Segoe UI', 16, [System.Drawing.FontStyle]::Bold)
$title.Location = New-Object System.Drawing.Point(22, 16)
$title.AutoSize = $true
$form.Controls.Add($title)

$sub = New-Object System.Windows.Forms.Label
$sub.Text = 'endpoint cybersecurity · Endpoint Agent'
$sub.ForeColor = [System.Drawing.Color]::Gray
$sub.Font = New-Object System.Drawing.Font('Segoe UI', 9)
$sub.Location = New-Object System.Drawing.Point(24, 46)
$sub.AutoSize = $true
$form.Controls.Add($sub)

$info = New-Object System.Windows.Forms.Label
$info.Text = "Computer: {name}`nServer: {server}`nInstalled: v{current}`nStatus: {status}"
$info.Font = New-Object System.Drawing.Font('Segoe UI', 9.5)
$info.Location = New-Object System.Drawing.Point(24, 78)
$info.Size = New-Object System.Drawing.Size(380, 96)
$form.Controls.Add($info)

$btnUpdate = New-Object System.Windows.Forms.Button
$btnUpdate.Text = if ({has_update}) {{ 'Update to v{latest}' }} else {{ 'Check & Reinstall Update' }}
$btnUpdate.Location = New-Object System.Drawing.Point(24, 190)
$btnUpdate.Size = New-Object System.Drawing.Size(210, 36)
$btnUpdate.BackColor = [System.Drawing.Color]::FromArgb(131, 215, 234)
$btnUpdate.FlatStyle = 'Flat'
$btnUpdate.Font = New-Object System.Drawing.Font('Segoe UI', 9.5, [System.Drawing.FontStyle]::Bold)
$btnUpdate.Add_Click({{
  $btnUpdate.Enabled = $false
  $btnUpdate.Text = 'Updating...'
  Start-Process -FilePath {exe} -ArgumentList @('--config', {cfg}, 'update') -Verb RunAs -Wait
  [System.Windows.Forms.MessageBox]::Show('Update check complete. The OpenEndpoint agent service will restart automatically if a newer version was installed.', 'openendpoint Agent') | Out-Null
  $form.Close()
}})
$form.Controls.Add($btnUpdate)

$btnClose = New-Object System.Windows.Forms.Button
$btnClose.Text = 'Close'
$btnClose.Location = New-Object System.Drawing.Point(248, 190)
$btnClose.Size = New-Object System.Drawing.Size(150, 36)
$btnClose.Add_Click({{ $form.Close() }})
$form.Controls.Add($btnClose)

[void]$form.ShowDialog()
"#,
        current = current,
        name = ps_escape(agent_name),
        server = ps_escape(server_url),
        status = ps_escape(&status_text),
        has_update = if has_update { "$true" } else { "$false" },
        latest = latest_ver,
        exe = ps_quote(&exe.to_string_lossy()),
        cfg = ps_quote(&config_path.to_string_lossy()),
    );
    std::fs::write(&script_path, ps)?;
    let _ = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script_path)
        .status();
    let _ = std::fs::remove_file(&script_path);
    Ok(())
}

#[cfg(windows)]
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(windows)]
fn ps_escape(s: &str) -> String {
    s.replace('"', "`\"").replace('$', "`$")
}

#[cfg(not(windows))]
#[allow(clippy::too_many_arguments)]
async fn run_linux_native_ui(
    config_path: &Path,
    cfg: Option<&AgentSettings>,
    agent_name: &str,
    server_url: &str,
    current: &str,
    latest_ver: &str,
    has_update: bool,
    latest_info: Option<&openendpoint_common::UpdateInfo>,
) -> Result<()> {
    let summary = format!(
        "openendpoint Agent (endpoint cybersecurity)\n\nComputer: {agent_name}\nServer: {server_url}\nInstalled: v{current}\nLatest on Server: v{latest_ver}\nStatus: {}",
        if has_update {
            "Update available!"
        } else {
            "Up to date"
        }
    );

    let has_display = std::env::var("DISPLAY").is_ok() || std::env::var("WAYLAND_DISPLAY").is_ok();
    if has_display {
        if let Ok(status) = std::process::Command::new("zenity")
            .args([
                "--question",
                "--title=openendpoint Agent Updater",
                &format!("--text={summary}"),
                if has_update {
                    "--ok-label=Update Now"
                } else {
                    "--ok-label=Re-check / Update"
                },
                "--cancel-label=Close",
                "--width=420",
            ])
            .status()
        {
            if status.success() {
                run_linux_update_from_ui(config_path, cfg, latest_info).await?;
            }
            return Ok(());
        }
        if let Ok(status) = std::process::Command::new("kdialog")
            .args([
                "--title",
                "openendpoint Agent Updater",
                "--yesno",
                &format!("{summary}\n\nCheck/apply agent update now?"),
            ])
            .status()
        {
            if status.success() {
                run_linux_update_from_ui(config_path, cfg, latest_info).await?;
            }
            return Ok(());
        }
    }

    // Headless Linux terminal fallback
    println!("────────────────────────────────────────");
    println!("{summary}");
    println!("────────────────────────────────────────");
    if has_update {
        print!("Install update v{latest_ver} now? [y/N]: ");
        use std::io::Write;
        let _ = std::io::stdout().flush();
        let mut ans = String::new();
        let _ = std::io::stdin().read_line(&mut ans);
        if matches!(ans.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            run_linux_update_from_ui(config_path, cfg, latest_info).await?;
        }
    }
    Ok(())
}

#[cfg(not(windows))]
async fn run_linux_update_from_ui(
    config_path: &Path,
    cfg: Option<&AgentSettings>,
    latest_info: Option<&openendpoint_common::UpdateInfo>,
) -> Result<()> {
    let Some(c) = cfg else {
        println!("Agent is not enrolled yet.");
        return Ok(());
    };
    let Some(info) = latest_info else {
        println!("No update package published on server.");
        return Ok(());
    };
    let client = ApiClient::new(
        &c.server_url,
        &c.agent_key,
        c.insecure_tls,
        c.ca_cert_path.as_deref(),
    )?;
    update::apply_update(&client, &c.state_path(), config_path, info).await?;
    println!("Update v{} staged and restarting service.", info.version);
    Ok(())
}
