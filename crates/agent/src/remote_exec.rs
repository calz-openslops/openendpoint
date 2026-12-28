use crate::client::ApiClient;
use openendpoint_common::{
    AgentDeployTask, AgentEmergencyTask, AgentRemoteTask, TaskResultRequest,
};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::Child;
use std::time::Duration;
use tracing::{info, warn};

/// Tracks an active native OS emergency overlay window so it can be closed on All-Clear.
pub struct EmergencyController {
    active_id: Option<String>,
    child: Option<Child>,
}

impl EmergencyController {
    pub fn new() -> Self {
        Self {
            active_id: None,
            child: None,
        }
    }

    pub async fn sync(&mut self, client: &ApiClient, state_dir: &Path, task: Option<AgentEmergencyTask>) {
        // Check if user dismissed/acknowledged the active overlay
        if let Some(ref mut child) = self.child {
            if let Ok(Some(_)) = child.try_wait() {
                if let Some(id) = self.active_id.as_deref() {
                    let _ = client.ack_emergency(id).await;
                }
                self.child = None;
            }
        }

        match task {
            None => {
                // Admin sent All-Clear — release screen immediately
                if let Some(mut child) = self.child.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                    info!("emergency all-clear received; released screen overlay");
                }
                self.active_id = None;
            }
            Some(emerg) => {
                if self.active_id.as_deref() == Some(&emerg.id) {
                    return;
                }
                if let Some(mut old) = self.child.take() {
                    let _ = old.kill();
                    let _ = old.wait();
                }
                info!(id = %emerg.id, title = %emerg.title, "displaying emergency broadcast alert");
                self.active_id = Some(emerg.id.clone());
                self.child = spawn_emergency_overlay(state_dir, &emerg);
            }
        }
    }
}

/// Execute a queued admin remote command (PowerShell / Shell / Lock / Reboot / Display Portal).
pub async fn run_remote_task(client: &ApiClient, task: AgentRemoteTask) {
    info!(id = %task.id, kind = %task.kind, "executing remote admin action");
    let (ok, output) = match task.kind.as_str() {
        "powershell" | "shell" => run_admin_shell(&task.command).await,
        "lock" => run_lock().await,
        "reboot" => run_reboot().await,
        "display_portal" => (
            true,
            format!(
                "Display Portal host ready ({} on {}). Connect via RDP or upcoming relay.",
                crate::config::hostname(),
                std::env::consts::OS
            ),
        ),
        other => (false, format!("unsupported remote action: {other}")),
    };

    let _ = client
        .report_task_result(&TaskResultRequest {
            kind: "remote_action".into(),
            id: task.id,
            status: if ok { "succeeded" } else { "failed" }.into(),
            output,
        })
        .await;
}

/// Execute a queued direct software deployment via the agent (uploaded installer or silent command).
pub async fn run_deploy_task(client: &ApiClient, state_dir: &Path, task: AgentDeployTask) {
    info!(id = %task.id, package = %task.package_name, "starting software deployment");
    let (ok, output) = execute_deploy(client, state_dir, &task).await;
    let _ = client
        .report_task_result(&TaskResultRequest {
            kind: "deployment".into(),
            id: task.id,
            status: if ok { "succeeded" } else { "failed" }.into(),
            output,
        })
        .await;
}

async fn execute_deploy(
    client: &ApiClient,
    state_dir: &Path,
    task: &AgentDeployTask,
) -> (bool, String) {
    if task.source_type == "upload" {
        let Some(ref url) = task.download_url else {
            return (false, "missing package download URL".into());
        };
        let bytes = match client.download(url).await {
            Ok(b) => b,
            Err(e) => return (false, format!("failed to download installer: {e}")),
        };
        if !task.sha256.is_empty() {
            let actual = hex::encode(Sha256::digest(&bytes));
            if !actual.eq_ignore_ascii_case(&task.sha256) {
                return (false, "installer SHA-256 verification failed".into());
            }
        }
        let work_dir = state_dir.join("deploy");
        if let Err(e) = std::fs::create_dir_all(&work_dir) {
            return (false, format!("failed to create deploy dir: {e}"));
        }
        let filename = if task.filename.is_empty() {
            "installer.bin"
        } else {
            &task.filename
        };
        let file_path = work_dir.join(filename);
        if let Err(e) = std::fs::write(&file_path, &bytes) {
            return (false, format!("failed to write installer: {e}"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&file_path, std::fs::Permissions::from_mode(0o755));
        }

        let cmd = if !task.install_cmd.is_empty() {
            task.install_cmd
                .replace(filename, &file_path.to_string_lossy())
        } else {
            format!("\"{}\" {}", file_path.display(), task.silent_args)
        };
        let res = run_admin_shell(&cmd).await;
        let _ = std::fs::remove_file(&file_path);
        return res;
    }

    run_admin_shell(&task.install_cmd).await
}

async fn run_admin_shell(cmd: &str) -> (bool, String) {
    if cmd.trim().is_empty() {
        return (false, "empty command".into());
    }

    #[cfg(windows)]
    let fut = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut c = tokio::process::Command::new("powershell.exe");
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            cmd,
        ])
        .creation_flags(CREATE_NO_WINDOW);
        c.output()
    };

    #[cfg(not(windows))]
    let fut = {
        let mut c = tokio::process::Command::new("/bin/sh");
        c.arg("-c").arg(cmd);
        c.output()
    };

    match tokio::time::timeout(Duration::from_secs(120), fut).await {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = if stderr.trim().is_empty() {
                stdout.trim().to_string()
            } else if stdout.trim().is_empty() {
                stderr.trim().to_string()
            } else {
                format!("{}\n--- stderr ---\n{}", stdout.trim(), stderr.trim())
            };
            let msg = if combined.is_empty() {
                format!("exited with code {}", out.status.code().unwrap_or(-1))
            } else {
                combined.chars().take(7500).collect()
            };
            (out.status.success(), msg)
        }
        Ok(Err(e)) => (false, format!("failed to launch command: {e}")),
        Err(_) => (false, "command timed out after 120 seconds".into()),
    }
}

async fn run_lock() -> (bool, String) {
    #[cfg(windows)]
    {
        run_admin_shell("rundll32.exe user32.dll,LockWorkStation").await
    }
    #[cfg(not(windows))]
    {
        run_admin_shell("loginctl lock-sessions 2>/dev/null || true").await
    }
}

async fn run_reboot() -> (bool, String) {
    #[cfg(windows)]
    {
        run_admin_shell("shutdown /r /t 5 /c \"OpenEndpoint administrator reboot\"").await
    }
    #[cfg(not(windows))]
    {
        run_admin_shell("shutdown -r +0 'OpenEndpoint administrator reboot' 2>/dev/null || systemctl reboot").await
    }
}

#[cfg(windows)]
fn spawn_emergency_overlay(state_dir: &Path, task: &AgentEmergencyTask) -> Option<Child> {
    let _ = std::fs::create_dir_all(state_dir);
    let script_path = state_dir.join("emergency-overlay.ps1");
    let bg = match task.severity.as_str() {
        "warning" => "#B45309",
        "critical" => "#C2410C",
        _ => "#B91C1C",
    };
    let script = format!(
        r#"Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$form = New-Object System.Windows.Forms.Form
$form.Text = 'OPENENDPOINT EMERGENCY ALERT'
$form.BackColor = [System.Drawing.ColorTranslator]::FromHtml('{bg}')
$form.ForeColor = [System.Drawing.Color]::White
$form.TopMost = $true
$form.StartPosition = 'CenterScreen'
if ({fullscreen}) {{
  $form.FormBorderStyle = 'None'
  $form.WindowState = 'Maximized'
}} else {{
  $form.Width = 760; $form.Height = 420
}}
$panel = New-Object System.Windows.Forms.TableLayoutPanel
$panel.Dock = 'Fill'
$panel.RowCount = 4
$panel.ColumnCount = 1
$lblTag = New-Object System.Windows.Forms.Label
$lblTag.Text = 'OPENENDPOINT EMERGENCY BROADCAST'
$lblTag.Font = New-Object System.Drawing.Font('Segoe UI', 14, [System.Drawing.FontStyle]::Bold)
$lblTag.TextAlign = 'MiddleCenter'
$lblTag.Dock = 'Fill'
$lblTitle = New-Object System.Windows.Forms.Label
$lblTitle.Text = {title}
$lblTitle.Font = New-Object System.Drawing.Font('Segoe UI', 28, [System.Drawing.FontStyle]::Bold)
$lblTitle.TextAlign = 'MiddleCenter'
$lblTitle.Dock = 'Fill'
$lblMsg = New-Object System.Windows.Forms.Label
$lblMsg.Text = {msg}
$lblMsg.Font = New-Object System.Drawing.Font('Segoe UI', 16)
$lblMsg.TextAlign = 'MiddleCenter'
$lblMsg.Dock = 'Fill'
$panel.Controls.Add($lblTag, 0, 0)
$panel.Controls.Add($lblTitle, 0, 1)
$panel.Controls.Add($lblMsg, 0, 2)
if ({require_ack}) {{
  $btn = New-Object System.Windows.Forms.Button
  $btn.Text = 'I AM SAFE / ACKNOWLEDGE'
  $btn.Font = New-Object System.Drawing.Font('Segoe UI', 14, [System.Drawing.FontStyle]::Bold)
  $btn.BackColor = [System.Drawing.Color]::White
  $btn.ForeColor = [System.Drawing.ColorTranslator]::FromHtml('{bg}')
  $btn.Width = 320; $btn.Height = 54
  $btn.Anchor = 'None'
  $btn.Add_Click({{ $form.Close() }})
  $panel.Controls.Add($btn, 0, 3)
}}
$form.Controls.Add($panel)
if ({play_sound}) {{
  $timer = New-Object System.Windows.Forms.Timer
  $timer.Interval = 3500
  $timer.Add_Tick({{ [System.Media.SystemSounds]::Exclamation.Play() }})
  $timer.Start()
  [System.Media.SystemSounds]::Exclamation.Play()
}}
[void]$form.ShowDialog()
"#,
        bg = bg,
        fullscreen = if task.fullscreen { "$true" } else { "$false" },
        title = ps_quote(&task.title),
        msg = ps_quote(&task.message),
        require_ack = if task.require_ack { "$true" } else { "$false" },
        play_sound = if task.play_sound { "$true" } else { "$false" },
    );
    if std::fs::write(&script_path, script).is_err() {
        return None;
    }
    std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script_path)
        .spawn()
        .ok()
}

#[cfg(not(windows))]
fn spawn_emergency_overlay(_state_dir: &Path, task: &AgentEmergencyTask) -> Option<Child> {
    let text = format!("{}\n\n{}", task.title, task.message);
    if let Ok(c) = std::process::Command::new("zenity")
        .args([
            "--warning",
            "--title=OPENENDPOINT EMERGENCY ALERT",
            &format!("--text={text}"),
            "--ok-label=I AM SAFE / ACKNOWLEDGE",
            "--width=560",
        ])
        .spawn()
    {
        return Some(c);
    }
    if let Ok(c) = std::process::Command::new("kdialog")
        .args(["--title", "OPENENDPOINT EMERGENCY ALERT", "--sorry", &text])
        .spawn()
    {
        return Some(c);
    }
    let _ = std::process::Command::new("wall")
        .arg(format!("OPENENDPOINT EMERGENCY ALERT: {} — {}", task.title, task.message))
        .status();
    warn!("no GUI dialog (zenity/kdialog) available; broadcast sent via wall");
    None
}

#[cfg(windows)]
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}
