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

/// Execute a queued admin remote command. Returns `true` when the agent should immediately
/// send a fresh installed-software scan back to the server (after scan/uninstall).
pub async fn run_remote_task(client: &ApiClient, state_dir: &Path, task: AgentRemoteTask) -> bool {
    info!(id = %task.id, kind = %task.kind, "executing remote admin action");
    let mut trigger_sw_scan = false;
    let (ok, output) = match task.kind.as_str() {
        "powershell" | "shell" => run_admin_shell(&task.command).await,
        "quick_fix" => run_quick_fix(&task.command).await,
        "scan_software" => {
            trigger_sw_scan = true;
            let count = crate::software::scan_installed_software().len();
            (
                true,
                format!("Installed software scan completed ({count} main applications detected; syncing to server)."),
            )
        }
        "uninstall_software" => {
            trigger_sw_scan = true;
            run_silent_uninstall(&task.command).await
        }
        "lock" => run_lock().await,
        "reboot" => run_reboot().await,
        "isolate" => apply_network_isolation(client, state_dir).await,
        "unisolate" => restore_network_isolation(state_dir).await,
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
    trigger_sw_scan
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
        let filename = if task.filename.is_empty() {
            "installer.bin"
        } else {
            &task.filename
        };
        return run_downloaded_installer(state_dir, filename, &bytes, &task.silent_args).await;
    }

    // Direct URL package (e.g. https://.../setup.exe or .msi) — download and run silently!
    if task.source_type == "url"
        || task.install_cmd.starts_with("http://")
        || task.install_cmd.starts_with("https://")
    {
        let url = task.install_cmd.trim();
        let http = match reqwest::Client::builder()
            .timeout(Duration::from_secs(300))
            .user_agent(format!("openendpoint-agent/{}", env!("CARGO_PKG_VERSION")))
            .build()
        {
            Ok(c) => c,
            Err(e) => return (false, format!("http client error: {e}")),
        };
        let resp = match http.get(url).send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => return (false, format!("download failed: HTTP {}", r.status())),
            Err(e) => return (false, format!("download failed: {e}")),
        };
        let bytes = match resp.bytes().await {
            Ok(b) => b.to_vec(),
            Err(e) => return (false, format!("failed reading installer body: {e}")),
        };
        let guessed_name = url
            .split('?')
            .next()
            .unwrap_or(url)
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty() && s.contains('.'))
            .unwrap_or(if cfg!(windows) { "installer.exe" } else { "installer.sh" });
        let safe_name: String = guessed_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .take(96)
            .collect();
        return run_downloaded_installer(state_dir, &safe_name, &bytes, &task.silent_args).await;
    }

    run_admin_shell_with_timeout(&task.install_cmd, 600).await
}

/// Write a downloaded installer to disk, select/auto-detect silent flags, execute directly
/// without shell-quoting bugs, and clean up afterwards.
async fn run_downloaded_installer(
    state_dir: &Path,
    filename: &str,
    bytes: &[u8],
    silent_args: &str,
) -> (bool, String) {
    let work_dir = state_dir.join("deploy");
    if let Err(e) = std::fs::create_dir_all(&work_dir) {
        return (false, format!("failed to create deploy dir: {e}"));
    }
    let file_path = work_dir.join(filename);
    if let Err(e) = std::fs::write(&file_path, bytes) {
        return (false, format!("failed to write installer: {e}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&file_path, std::fs::Permissions::from_mode(0o755));
    }

    let lower = filename.to_ascii_lowercase();
    let res = if cfg!(windows) && lower.ends_with(".exe") {
        let trimmed = silent_args.trim();
        let (detected_kind, args): (&str, Vec<String>) =
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                let (kind, auto_args) = detect_exe_silent_args(bytes);
                (kind, auto_args.into_iter().map(String::from).collect())
            } else {
                ("custom", split_cmdline_args(trimmed))
            };
        info!(
            file = %filename,
            installer_type = detected_kind,
            args = ?args,
            "running Windows .exe installer silently"
        );
        run_direct_installer(&file_path, &args, 600, Some(detected_kind)).await
    } else if cfg!(windows) && lower.ends_with(".msi") {
        let trimmed = silent_args.trim();
        let mut args = vec!["/i".to_string(), file_path.to_string_lossy().to_string()];
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
            args.push("/qn".into());
            args.push("/norestart".into());
        } else {
            args.extend(split_cmdline_args(trimmed));
        }
        run_direct_installer(Path::new("msiexec.exe"), &args, 600, Some("MSI")).await
    } else if cfg!(windows) && lower.ends_with(".ps1") {
        let mut args = vec![
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-File".into(),
            file_path.to_string_lossy().to_string(),
        ];
        if !silent_args.trim().is_empty() {
            args.extend(split_cmdline_args(silent_args.trim()));
        }
        run_direct_installer(Path::new("powershell.exe"), &args, 600, Some("PowerShell")).await
    } else if cfg!(windows) && (lower.ends_with(".bat") || lower.ends_with(".cmd")) {
        let mut args = vec!["/C".into(), file_path.to_string_lossy().to_string()];
        if !silent_args.trim().is_empty() {
            args.extend(split_cmdline_args(silent_args.trim()));
        }
        run_direct_installer(Path::new("cmd.exe"), &args, 600, Some("Batch")).await
    } else if !cfg!(windows) && lower.ends_with(".deb") {
        let cmd = format!(
            "DEBIAN_FRONTEND=noninteractive dpkg -i '{}' && DEBIAN_FRONTEND=noninteractive apt-get -f install -y",
            file_path.display()
        );
        run_admin_shell_with_timeout(&cmd, 600).await
    } else if !cfg!(windows) && lower.ends_with(".rpm") {
        let cmd = format!("rpm -Uvh --replacepkgs '{}'", file_path.display());
        run_admin_shell_with_timeout(&cmd, 600).await
    } else if !cfg!(windows) && lower.ends_with(".sh") {
        let cmd = format!("bash '{}' {}", file_path.display(), silent_args.trim());
        run_admin_shell_with_timeout(&cmd, 600).await
    } else {
        let args = split_cmdline_args(silent_args.trim());
        run_direct_installer(&file_path, &args, 600, None).await
    };

    let _ = std::fs::remove_file(&file_path);
    res
}

/// Inspect a Windows `.exe` binary for well-known installer signatures and choose the matching silent flags.
fn detect_exe_silent_args(bytes: &[u8]) -> (&'static str, Vec<&'static str>) {
    let contains_ascii = |needle: &[u8]| {
        if needle.is_empty() || bytes.len() < needle.len() {
            return false;
        }
        bytes.windows(needle.len()).any(|w| w == needle)
    };
    let contains_utf16le = |s: &str| {
        let pat: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        if pat.is_empty() || bytes.len() < pat.len() {
            return false;
        }
        bytes.windows(pat.len()).any(|w| w == pat.as_slice())
    };

    if contains_ascii(b"Inno Setup") || contains_utf16le("Inno Setup") {
        return (
            "Inno Setup",
            vec!["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"],
        );
    }
    if contains_ascii(b"NullsoftInst")
        || contains_ascii(b"Nullsoft.NSIS")
        || contains_utf16le("Nullsoft")
    {
        return ("NSIS", vec!["/S"]);
    }
    if contains_ascii(b".wixburn")
        || contains_ascii(b"WixBundle")
        || contains_utf16le("WixBundle")
    {
        return ("WiX Burn", vec!["/quiet", "/norestart"]);
    }
    if contains_ascii(b"InstallShield") || contains_utf16le("InstallShield") {
        return ("InstallShield", vec!["/s", "/v/qn /norestart"]);
    }
    if contains_ascii(b"SquirrelTemp") || contains_utf16le("SquirrelTemp") {
        return ("Squirrel", vec!["--silent"]);
    }
    if contains_ascii(b"OpenEndpoint") && contains_ascii(b"openendpoint-agent") {
        return ("OpenEndpoint Installer", vec!["--silent"]);
    }
    ("Generic EXE", vec!["/S"])
}

/// Tokenize command-line arguments respecting double/single quotes.
fn split_cmdline_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}

async fn run_direct_installer(
    program: &Path,
    args: &[String],
    timeout_secs: u64,
    label: Option<&str>,
) -> (bool, String) {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let prefix = label
        .map(|l| format!("[{l} · {}] ", args.join(" ")))
        .unwrap_or_default();

    match tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output()).await {
        Ok(Ok(out)) => {
            let code = out.status.code().unwrap_or(-1);
            // Windows installers return 0 (OK) or 3010 (OK, reboot required) or 1641 (OK, reboot initiated)
            let ok = out.status.success() || matches!(code, 3010 | 1641);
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
                if code == 3010 {
                    format!("{prefix}Installed silently (exit 3010 — reboot recommended)")
                } else if ok {
                    format!("{prefix}Installed silently (exit {code})")
                } else {
                    format!("{prefix}Installer failed with exit code {code}")
                }
            } else {
                format!("{prefix}{combined} (exit {code})")
                    .chars()
                    .take(7500)
                    .collect()
            };
            (ok, msg)
        }
        Ok(Err(e)) => (false, format!("{prefix}failed to launch installer: {e}")),
        Err(_) => (
            false,
            format!("{prefix}installer timed out after {timeout_secs}s (check silent flags for this .exe)"),
        ),
    }
}

async fn run_admin_shell(cmd: &str) -> (bool, String) {
    run_admin_shell_with_timeout(cmd, 120).await
}

async fn run_admin_shell_with_timeout(cmd: &str, timeout_secs: u64) -> (bool, String) {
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

    match tokio::time::timeout(Duration::from_secs(timeout_secs), fut).await {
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
        Err(_) => (false, format!("command timed out after {timeout_secs} seconds")),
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

// ---------------------------------------------------------------------------
// Failsafe Network Isolation (Block Internet while keeping OpenEndpoint HTTPS/HTTP channel alive)
// ---------------------------------------------------------------------------

/// Parse `https://host:port/...` or `http://host:port/...` into `(host, port, is_https)`.
fn parse_server_endpoint(base_url: &str) -> Option<(String, u16, bool)> {
    let trimmed = base_url.trim();
    let (is_https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return None;
    };
    let authority = rest.split('/').next().unwrap_or(rest).trim();
    if authority.is_empty() {
        return None;
    }
    let default_port = if is_https { 443 } else { 80 };
    if let Some(after_open) = authority.strip_prefix('[') {
        let (host, tail) = after_open.split_once(']')?;
        let port = tail
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        return Some((host.to_string(), port, is_https));
    }
    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if let Ok(port) = port_str.parse::<u16>() {
            return Some((host.to_string(), port, is_https));
        }
    }
    Some((authority.to_string(), default_port, is_https))
}

/// Apply failsafe network isolation: blocks all inbound & outbound Internet/LAN traffic
/// except the OpenEndpoint server channel (supports both HTTPS domains/Cloudflare and HTTP LAN IPs).
/// Immediately runs a live `/api/health` self-test and automatically rolls back if connectivity fails!
pub async fn apply_network_isolation(client: &ApiClient, state_dir: &Path) -> (bool, String) {
    let active_url = client.active_base();
    let Some((host, port, is_https)) = parse_server_endpoint(active_url) else {
        return (
            false,
            format!("cannot parse server URL '{active_url}' for isolation allowlist"),
        );
    };
    let proto_label = if is_https { "HTTPS" } else { "HTTP" };
    let _ = std::fs::create_dir_all(state_dir);

    let (applied, apply_msg) = apply_os_isolation(state_dir, &host, port).await;
    if !applied {
        return (false, format!("failed to apply firewall isolation: {apply_msg}"));
    }

    // CRITICAL FAILSAFE: verify the agent can still reach OpenEndpoint over HTTPS/HTTP!
    // If unreachable after 3 attempts, roll back immediately so the endpoint is NEVER stranded.
    let mut verified = false;
    let mut last_err = String::new();
    for attempt in 1..=3 {
        match client.check_health().await {
            Ok(()) => {
                verified = true;
                break;
            }
            Err(e) => {
                last_err = e.to_string();
                warn!(attempt, error = %last_err, "isolation connectivity self-test failed; retrying");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }

    if !verified {
        warn!("isolation self-test could not reach server — rolling back automatically!");
        let (_, rb_msg) = restore_network_isolation(state_dir).await;
        return (
            false,
            format!(
                "Safety rollback triggered: could not verify {proto_label} connection to {host}:{port} after isolating ({last_err}). Firewall restored ({rb_msg})."
            ),
        );
    }

    info!(host = %host, port, proto = proto_label, "endpoint network isolated; OpenEndpoint channel verified");
    (
        true,
        format!(
            "Internet blocked (all other inbound/outbound traffic dropped). OpenEndpoint {proto_label} channel ({host}:{port}) verified active."
        ),
    )
}

/// Restore full normal Internet/LAN access on an isolated endpoint.
pub async fn restore_network_isolation(state_dir: &Path) -> (bool, String) {
    let (ok, msg) = restore_os_isolation(state_dir).await;
    if ok {
        info!("endpoint network isolation removed; Internet restored");
    } else {
        warn!(error = %msg, "failed to restore network isolation cleanly");
    }
    (ok, msg)
}

#[cfg(windows)]
async fn apply_os_isolation(state_dir: &Path, _host: &str, port: u16) -> (bool, String) {
    let agent_exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| r"C:\Program Files\OpenEndpoint\openendpoint-agent.exe".to_string());
    let state_file = state_dir
        .join("isolation_state.json")
        .to_string_lossy()
        .to_string();

    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$stateFile = {state_file}
$agentExe = {agent_exe}
$port = {port}
$group = 'OpenEndpoint-Isolate'

# 1) Save original firewall profile settings once so Restore restores the exact baseline
if (-not (Test-Path $stateFile)) {{
  $saved = @(Get-NetFirewallProfile | Select-Object Name, Enabled, DefaultInboundAction, DefaultOutboundAction)
  $saved | ConvertTo-Json -Depth 3 | Set-Content -Path $stateFile -Encoding UTF8
}}

# 2) Clear any previous OpenEndpoint isolation rules
Get-NetFirewallRule -Group $group -ErrorAction SilentlyContinue | Remove-NetFirewallRule -ErrorAction SilentlyContinue

# 3) Add surgical ALLOW rules ONLY for OpenEndpoint agent, DNS, DHCP, and Loopback
New-NetFirewallRule -DisplayName 'OpenEndpoint Isolate - Agent Server Channel' -Group $group -Direction Outbound -Action Allow -Program $agentExe -Protocol TCP -RemotePort $port -Profile Any | Out-Null
New-NetFirewallRule -DisplayName 'OpenEndpoint Isolate - Agent DNS UDP' -Group $group -Direction Outbound -Action Allow -Program $agentExe -Protocol UDP -RemotePort 53 -Profile Any | Out-Null
New-NetFirewallRule -DisplayName 'OpenEndpoint Isolate - Agent DNS TCP' -Group $group -Direction Outbound -Action Allow -Program $agentExe -Protocol TCP -RemotePort 53 -Profile Any | Out-Null
New-NetFirewallRule -DisplayName 'OpenEndpoint Isolate - Windows DNS Client UDP' -Group $group -Direction Outbound -Action Allow -Service Dnscache -Protocol UDP -RemotePort 53 -Profile Any | Out-Null
New-NetFirewallRule -DisplayName 'OpenEndpoint Isolate - Windows DNS Client TCP' -Group $group -Direction Outbound -Action Allow -Service Dnscache -Protocol TCP -RemotePort 53 -Profile Any | Out-Null
New-NetFirewallRule -DisplayName 'OpenEndpoint Isolate - DHCP' -Group $group -Direction Outbound -Action Allow -Protocol UDP -LocalPort 68 -RemotePort 67 -Profile Any | Out-Null
New-NetFirewallRule -DisplayName 'OpenEndpoint Isolate - Loopback Out' -Group $group -Direction Outbound -Action Allow -RemoteAddress 127.0.0.1,::1 -Profile Any | Out-Null
New-NetFirewallRule -DisplayName 'OpenEndpoint Isolate - Loopback In' -Group $group -Direction Inbound -Action Allow -RemoteAddress 127.0.0.1,::1 -Profile Any | Out-Null

# 4) Enforce default-deny inbound and outbound on Domain, Private, and Public profiles
Set-NetFirewallProfile -Profile Domain,Private,Public -Enabled True -DefaultInboundAction Block -DefaultOutboundAction Block
Write-Output 'Windows Defender Firewall isolation active'
"#,
        state_file = ps_quote(&state_file),
        agent_exe = ps_quote(&agent_exe),
        port = port,
    );

    run_admin_shell(&script).await
}

#[cfg(windows)]
async fn restore_os_isolation(state_dir: &Path) -> (bool, String) {
    let state_file = state_dir
        .join("isolation_state.json")
        .to_string_lossy()
        .to_string();

    let script = format!(
        r#"
$ErrorActionPreference = 'SilentlyContinue'
$stateFile = {state_file}
$group = 'OpenEndpoint-Isolate'

# 1) Remove all OpenEndpoint isolation rules
Get-NetFirewallRule -Group $group | Remove-NetFirewallRule

# 2) Restore saved original firewall profile settings (or safe Windows defaults if state file missing)
$restored = $false
if (Test-Path $stateFile) {{
  try {{
    $saved = Get-Content -Path $stateFile -Raw | ConvertFrom-Json
    foreach ($p in @($saved)) {{
      if ($p.Name) {{
        $en = if ($p.Enabled -eq 1 -or $p.Enabled -eq $true -or "$($p.Enabled)" -eq 'True') {{ 'True' }} else {{ 'False' }}
        $inAct = switch ("$($p.DefaultInboundAction)") {{ '2' {{ 'Allow' }} '4' {{ 'Block' }} 'Allow' {{ 'Allow' }} 'Block' {{ 'Block' }} default {{ 'Block' }} }}
        $outAct = switch ("$($p.DefaultOutboundAction)") {{ '2' {{ 'Allow' }} '4' {{ 'Block' }} 'Allow' {{ 'Allow' }} 'Block' {{ 'Block' }} default {{ 'Allow' }} }}
        Set-NetFirewallProfile -Name $p.Name -Enabled $en -DefaultInboundAction $inAct -DefaultOutboundAction $outAct
      }}
    }}
    Remove-Item -Path $stateFile -Force
    $restored = $true
  }} catch {{}}
}}
if (-not $restored) {{
  Set-NetFirewallProfile -Profile Domain,Private,Public -DefaultInboundAction Block -DefaultOutboundAction Allow
}}
Write-Output 'Internet restored and Windows Firewall baseline reinstated'
"#,
        state_file = ps_quote(&state_file),
    );

    run_admin_shell(&script).await
}

#[cfg(target_os = "linux")]
async fn apply_os_isolation(_state_dir: &Path, host: &str, port: u16) -> (bool, String) {
    let mut v4_ips: Vec<String> = Vec::new();
    let mut v6_ips: Vec<String> = Vec::new();
    if let Ok(addrs) = tokio::net::lookup_host((host, port)).await {
        for addr in addrs {
            match addr.ip() {
                std::net::IpAddr::V4(ip) => {
                    let s = ip.to_string();
                    if !v4_ips.contains(&s) {
                        v4_ips.push(s);
                    }
                }
                std::net::IpAddr::V6(ip) => {
                    let s = ip.to_string();
                    if !v6_ips.contains(&s) {
                        v6_ips.push(s);
                    }
                }
            }
        }
    }
    if v4_ips.is_empty() && v6_ips.is_empty() {
        return (false, format!("could not resolve server host '{host}'"));
    }

    let mut script = String::from(
        "set -e\n\
         iptables -N OE_ISO_OUT 2>/dev/null || iptables -F OE_ISO_OUT\n\
         iptables -N OE_ISO_IN 2>/dev/null || iptables -F OE_ISO_IN\n\
         iptables -D OUTPUT -j OE_ISO_OUT 2>/dev/null || true\n\
         iptables -D INPUT -j OE_ISO_IN 2>/dev/null || true\n\
         iptables -A OE_ISO_OUT -o lo -j RETURN\n\
         iptables -A OE_ISO_OUT -m conntrack --ctstate ESTABLISHED,RELATED -j RETURN\n\
         iptables -A OE_ISO_OUT -p udp --dport 53 -j RETURN\n\
         iptables -A OE_ISO_OUT -p tcp --dport 53 -j RETURN\n\
         iptables -A OE_ISO_OUT -p udp --sport 68 --dport 67 -j RETURN\n",
    );
    for ip in &v4_ips {
        script.push_str(&format!(
            "iptables -A OE_ISO_OUT -d {ip} -p tcp --dport {port} -j RETURN\n"
        ));
    }
    script.push_str(
        "iptables -A OE_ISO_OUT -j DROP\n\
         iptables -A OE_ISO_IN -i lo -j RETURN\n\
         iptables -A OE_ISO_IN -m conntrack --ctstate ESTABLISHED,RELATED -j RETURN\n\
         iptables -A OE_ISO_IN -j DROP\n\
         iptables -I OUTPUT 1 -j OE_ISO_OUT\n\
         iptables -I INPUT 1 -j OE_ISO_IN\n",
    );
    if !v6_ips.is_empty() {
        script.push_str(
            "if command -v ip6tables >/dev/null 2>&1; then\n\
               ip6tables -N OE_ISO_OUT 2>/dev/null || ip6tables -F OE_ISO_OUT\n\
               ip6tables -N OE_ISO_IN 2>/dev/null || ip6tables -F OE_ISO_IN\n\
               ip6tables -D OUTPUT -j OE_ISO_OUT 2>/dev/null || true\n\
               ip6tables -D INPUT -j OE_ISO_IN 2>/dev/null || true\n\
               ip6tables -A OE_ISO_OUT -o lo -j RETURN\n\
               ip6tables -A OE_ISO_OUT -m conntrack --ctstate ESTABLISHED,RELATED -j RETURN\n\
               ip6tables -A OE_ISO_OUT -p udp --dport 53 -j RETURN\n\
               ip6tables -A OE_ISO_OUT -p tcp --dport 53 -j RETURN\n",
        );
        for ip in &v6_ips {
            script.push_str(&format!(
                "  ip6tables -A OE_ISO_OUT -d {ip} -p tcp --dport {port} -j RETURN\n"
            ));
        }
        script.push_str(
            "  ip6tables -A OE_ISO_OUT -j DROP\n\
               ip6tables -A OE_ISO_IN -i lo -j RETURN\n\
               ip6tables -A OE_ISO_IN -m conntrack --ctstate ESTABLISHED,RELATED -j RETURN\n\
               ip6tables -A OE_ISO_IN -j DROP\n\
               ip6tables -I OUTPUT 1 -j OE_ISO_OUT\n\
               ip6tables -I INPUT 1 -j OE_ISO_IN\n\
             fi\n",
        );
    }
    script.push_str("echo 'Linux iptables network isolation active'\n");
    run_admin_shell(&script).await
}

#[cfg(target_os = "linux")]
async fn restore_os_isolation(_state_dir: &Path) -> (bool, String) {
    let script = "\
        iptables -D OUTPUT -j OE_ISO_OUT 2>/dev/null || true\n\
        iptables -D INPUT -j OE_ISO_IN 2>/dev/null || true\n\
        iptables -F OE_ISO_OUT 2>/dev/null || true\n\
        iptables -X OE_ISO_OUT 2>/dev/null || true\n\
        iptables -F OE_ISO_IN 2>/dev/null || true\n\
        iptables -X OE_ISO_IN 2>/dev/null || true\n\
        if command -v ip6tables >/dev/null 2>&1; then\n\
          ip6tables -D OUTPUT -j OE_ISO_OUT 2>/dev/null || true\n\
          ip6tables -D INPUT -j OE_ISO_IN 2>/dev/null || true\n\
          ip6tables -F OE_ISO_OUT 2>/dev/null || true\n\
          ip6tables -X OE_ISO_OUT 2>/dev/null || true\n\
          ip6tables -F OE_ISO_IN 2>/dev/null || true\n\
          ip6tables -X OE_ISO_IN 2>/dev/null || true\n\
        fi\n\
        echo 'Internet restored and Linux isolation rules removed'\n";
    run_admin_shell(script).await
}

#[cfg(not(any(windows, target_os = "linux")))]
async fn apply_os_isolation(_state_dir: &Path, _host: &str, _port: u16) -> (bool, String) {
    (false, "network isolation is supported on Windows and Linux".into())
}

#[cfg(not(any(windows, target_os = "linux")))]
async fn restore_os_isolation(_state_dir: &Path) -> (bool, String) {
    (true, "nothing to restore on this OS".into())
}

// ---------------------------------------------------------------------------
// Remote Agent Self-Destruct (Full Unattended Self-Uninstall)
// ---------------------------------------------------------------------------

/// Completely uninstall this agent from the machine after receiving a server self-destruct signal:
/// lifts any active network isolation, removes the OS service/scheduled task, deletes config &
/// credentials so the device never contacts the server again, and removes the executable itself.
pub async fn execute_self_destruct(state_dir: &Path, config_path: &Path) {
    // 1) Safety first: never leave a machine quarantined without an agent
    let _ = restore_network_isolation(state_dir).await;

    let exe_path = std::env::current_exe().ok();

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;

        let install_dir = exe_path
            .as_ref()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Program Files\OpenEndpoint"));

        // Remove scheduled task, Start Menu shortcut, and Control Panel Uninstall entry
        let ps = format!(
            r#"
$ErrorActionPreference = 'SilentlyContinue'
Unregister-ScheduledTask -TaskName 'OpenEndpointAgent' -Confirm:$false
Remove-Item -Force (Join-Path ([Environment]::GetFolderPath('CommonStartMenu')) 'Programs\OpenEndpoint Agent.lnk')
Remove-Item -Path 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenEndpointAgent' -Force
Remove-Item -Path {cfg} -Force
Remove-Item -Path {state} -Recurse -Force
"#,
            cfg = ps_quote(&config_path.to_string_lossy()),
            state = ps_quote(&state_dir.to_string_lossy()),
        );
        let _ = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &ps,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status();

        // Spawn a detached cmd.exe cleanup after this process exits so Windows lets us delete the .exe & folder
        let dir_str = install_dir.to_string_lossy().to_string();
        let state_str = state_dir.to_string_lossy().to_string();
        let cleanup_cmd = format!(
            "timeout /t 2 /nobreak >nul & rmdir /s /q \"{state_str}\" & rmdir /s /q \"{dir_str}\""
        );
        let _ = std::process::Command::new("cmd.exe")
            .args(["/C", &cleanup_cmd])
            .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
            .spawn();
    }

    #[cfg(target_os = "linux")]
    {
        // Remove systemd unit, desktop entry, config, state, and binary cleanly
        let _ = std::fs::remove_file(config_path);
        if let Some(cfg_dir) = config_path.parent() {
            if cfg_dir.to_string_lossy().contains("openendpoint") {
                let _ = std::fs::remove_dir_all(cfg_dir);
            }
        }
        let _ = std::fs::remove_dir_all(state_dir);
        let _ = std::fs::remove_file("/usr/share/applications/openendpoint-agent.desktop");
        let _ = std::fs::remove_file("/etc/systemd/system/openendpoint-agent.service");

        let exe_del = exe_path
            .as_ref()
            .map(|p| format!("rm -f '{}'", p.display()))
            .unwrap_or_default();
        let script = format!(
            "sleep 1; \
             systemctl disable openendpoint-agent 2>/dev/null || true; \
             rm -f /etc/systemd/system/openendpoint-agent.service; \
             systemctl daemon-reload 2>/dev/null || true; \
             rm -rf /etc/openendpoint /var/lib/openendpoint; \
             {exe_del}; \
             systemctl stop openendpoint-agent 2>/dev/null || true"
        );
        let _ = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("nohup /bin/sh -c \"{}\" >/dev/null 2>&1 &", script.replace('"', "\\\""))])
            .spawn();
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = std::fs::remove_file(config_path);
        let _ = std::fs::remove_dir_all(state_dir);
        if let Some(p) = exe_path {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[derive(serde::Deserialize)]
struct UninstallPayload {
    #[serde(default)]
    name: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    uninstall_cmd: String,
    #[serde(default)]
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    product_code: String,
}

/// Silently uninstall a detected application on Windows or Linux with strict safety checks.
async fn run_silent_uninstall(raw_json: &str) -> (bool, String) {
    let payload: UninstallPayload = match serde_json::from_str(raw_json) {
        Ok(p) => p,
        Err(e) => return (false, format!("invalid uninstall payload: {e}")),
    };
    let app_name = payload.name.trim();
    let low_name = app_name.to_ascii_lowercase();
    let low_cmd = payload.uninstall_cmd.to_ascii_lowercase();
    if low_name.contains("openendpoint") || low_cmd.contains("openendpoint") {
        return (
            false,
            "refusing to uninstall OpenEndpoint Agent from software list (use Trash -> Delete Forever instead)".into(),
        );
    }

    #[cfg(windows)]
    {
        // 1) MSI ProductCode -> guaranteed silent msiexec /x {GUID} /qn /norestart
        let guid = if !payload.product_code.trim().is_empty() {
            Some(payload.product_code.trim().to_string())
        } else {
            crate::software::extract_msi_product_code(&payload.uninstall_cmd)
        };
        if let Some(code) = guid {
            let args = vec![
                "/x".to_string(),
                code.clone(),
                "/qn".to_string(),
                "/norestart".to_string(),
                "REBOOT=ReallySuppress".to_string(),
            ];
            let (ok, out) = run_direct_installer(
                Path::new("msiexec.exe"),
                &args,
                300,
                Some("MSI Silent Uninstall"),
            )
            .await;
            return (
                ok,
                if ok {
                    format!("Silently uninstalled '{app_name}' (MSI {code}).\n{out}")
                } else {
                    format!("MSI silent uninstall failed for '{app_name}':\n{out}")
                },
            );
        }

        // 2) EXE / QuietUninstallString -> parse exe + args and auto-append silent flags when missing
        let raw_cmd = payload.uninstall_cmd.trim();
        if raw_cmd.is_empty() {
            return (false, format!("no uninstall command recorded for '{app_name}'"));
        }
        let (exe_path, mut args) = split_windows_command_line(raw_cmd);
        if exe_path.is_empty() {
            return (false, format!("could not parse uninstaller path for '{app_name}'"));
        }
        let joined_low = args.join(" ").to_ascii_lowercase();
        let already_silent = joined_low.contains("/qn")
            || joined_low.contains("/quiet")
            || joined_low.contains("/verysilent")
            || joined_low.contains("/silent")
            || joined_low.contains(" /s")
            || joined_low == "/s"
            || joined_low.contains(" -s")
            || joined_low.contains("--silent")
            || joined_low.contains("--force-uninstall");
        if !already_silent {
            let exe_low = exe_path.to_ascii_lowercase();
            if exe_low.contains("unins0") {
                // Inno Setup uninstaller
                args.push("/VERYSILENT".into());
                args.push("/SUPPRESSMSGBOXES".into());
                args.push("/NORESTART".into());
            } else if exe_low.ends_with("update.exe") && joined_low.contains("--uninstall") {
                // Squirrel / Electron apps (Discord, Slack, VS Code user, etc.)
                args.push("-s".into());
            } else if exe_low.contains("setup.exe") || exe_low.contains("installshield") {
                args.push("/quiet".into());
                args.push("/norestart".into());
            } else {
                // NSIS & most standard Windows uninstallers accept /S
                args.push("/S".into());
            }
        }
        let (ok, out) = run_direct_installer(
            Path::new(&exe_path),
            &args,
            300,
            Some("Silent Uninstaller"),
        )
        .await;
        (
            ok,
            if ok {
                format!("Silently uninstalled '{app_name}'.\n{out}")
            } else {
                format!("Silent uninstall failed for '{app_name}' (cmd: {exe_path} {}):\n{out}", args.join(" "))
            },
        )
    }

    #[cfg(not(windows))]
    {
        let pkg = payload.uninstall_cmd.trim();
        if pkg.is_empty()
            || pkg.len() > 160
            || !pkg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'_' | b'-' | b':'))
        {
            return (false, format!("invalid package identifier '{pkg}'"));
        }
        if crate::software::is_filtered_linux_pkg(pkg, "", "") {
            return (
                false,
                format!("refusing to uninstall protected/system package '{pkg}'"),
            );
        }
        let cmd = match payload.source.trim().to_ascii_lowercase().as_str() {
            "snap" => format!("snap remove --purge '{pkg}' 2>&1"),
            "flatpak" => format!("flatpak uninstall -y --noninteractive '{pkg}' 2>&1"),
            "rpm" => format!("(dnf remove -y '{pkg}' || yum remove -y '{pkg}') 2>&1"),
            _ => format!(
                "DEBIAN_FRONTEND=noninteractive apt-get remove -y --purge '{pkg}' 2>&1 && DEBIAN_FRONTEND=noninteractive apt-get autoremove -y 2>&1"
            ),
        };
        let (ok, out) = run_admin_shell(&cmd).await;
        (
            ok,
            if ok {
                format!("Silently uninstalled '{app_name}' ({pkg}).\n{out}")
            } else {
                format!("Failed to uninstall '{app_name}' ({pkg}):\n{out}")
            },
        )
    }
}

#[cfg(windows)]
fn split_windows_command_line(cmd: &str) -> (String, Vec<String>) {
    let trimmed = cmd.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end_q) = rest.find('"') {
            let exe = rest[..end_q].to_string();
            let tail = rest[end_q + 1..].trim();
            return (exe, parse_win_args(tail));
        }
    }
    // Unquoted path that may contain spaces (e.g. C:\Program Files\App\uninstall.exe /S)
    let low = trimmed.to_ascii_lowercase();
    if let Some(pos) = low.find(".exe") {
        let exe = trimmed[..pos + 4].trim().to_string();
        let tail = trimmed[pos + 4..].trim();
        return (exe, parse_win_args(tail));
    }
    let mut parts = parse_win_args(trimmed);
    if parts.is_empty() {
        return (String::new(), Vec::new());
    }
    let exe = parts.remove(0);
    (exe, parts)
}

#[cfg(windows)]
fn parse_win_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in input.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Built-in, audited native OS quick-fix routines (zero arbitrary injection).
async fn run_quick_fix(fix_key: &str) -> (bool, String) {
    let key = fix_key.trim().to_ascii_lowercase();
    #[cfg(windows)]
    {
        match key.as_str() {
            "empty_recycle_bin" => {
                let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$before = 0L
foreach ($d in Get-PSDrive -PSProvider FileSystem | Where-Object { $_.Free -ne $null }) {
  $rb = Join-Path $d.Root '$Recycle.Bin'
  if (Test-Path $rb) {
    $s = (Get-ChildItem -LiteralPath $rb -Force -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
    if ($s) { $before += [int64]$s }
  }
}
Clear-RecycleBin -Force -ErrorAction SilentlyContinue
foreach ($d in Get-PSDrive -PSProvider FileSystem | Where-Object { $_.Free -ne $null }) {
  $rb = Join-Path $d.Root '$Recycle.Bin'
  if (Test-Path $rb) {
    Get-ChildItem -LiteralPath $rb -Force -ErrorAction SilentlyContinue | ForEach-Object {
      Get-ChildItem -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
    }
  }
}
$mb = [math]::Round($before / 1MB, 1)
Write-Output "Recycle Bin emptied across local drives (freed ~${mb} MB)."
"#;
                run_admin_shell(script).await
            }
            "clean_temp" => {
                let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$paths = @("$env:WINDIR\Temp", "$env:TEMP")
Get-ChildItem "C:\Users" -Directory -ErrorAction SilentlyContinue | ForEach-Object {
  $t = Join-Path $_.FullName "AppData\Local\Temp"
  if (Test-Path $t) { $paths += $t }
}
$freed = 0L
$removed = 0
foreach ($p in ($paths | Select-Object -Unique)) {
  if (-not (Test-Path $p)) { continue }
  Get-ChildItem -LiteralPath $p -Force -ErrorAction SilentlyContinue | ForEach-Object {
    $sz = if ($_.PSIsContainer) { 0L } else { $_.Length }
    try {
      Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction Stop
      $freed += $sz
      $removed++
    } catch {}
  }
}
$mb = [math]::Round($freed / 1MB, 1)
Write-Output "Temp cleanup complete: removed $removed items (~${mb} MB freed; in-use files safely skipped)."
"#;
                run_admin_shell(script).await
            }
            "check_disk" => {
                let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$vols = Get-Volume | Where-Object { $_.DriveLetter -and $_.DriveType -eq 'Fixed' -and $_.FileSystem -eq 'NTFS' }
if (-not $vols) { Write-Output "No fixed NTFS volumes found."; exit 0 }
foreach ($v in $vols) {
  $dl = $v.DriveLetter
  Write-Output "=== Scanning ${dl}: ($($v.FileSystemLabel)) ==="
  try {
    $res = Repair-Volume -DriveLetter $dl -Scan -ErrorAction Stop
    Write-Output "Result: $res"
  } catch {
    & chkdsk.exe "${dl}:" /scan 2>&1 | Select-Object -Last 20 | ForEach-Object { Write-Output $_ }
  }
}
"#;
                run_admin_shell(script).await
            }
            "schedule_disk_repair" => {
                let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$out = cmd.exe /c "echo Y | chkdsk.exe C: /f /r" 2>&1
$out | ForEach-Object { Write-Output $_ }
Write-Output "Disk bad-sector repair (/f /r) scheduled for next reboot on C:."
"#;
                run_admin_shell(script).await
            }
            "flush_dns" => run_admin_shell("ipconfig /flushdns").await,
            "repair_os_files" => {
                let script = r#"
Write-Output "Running Windows System File Checker (sfc /scannow)..."
& sfc.exe /scannow 2>&1 | ForEach-Object { Write-Output $_ }
"#;
                run_admin_shell(script).await
            }
            "trim_drives" => {
                let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$vols = Get-Volume | Where-Object { $_.DriveLetter -and $_.DriveType -eq 'Fixed' }
foreach ($v in $vols) {
  Write-Output "Optimizing/TRIM volume $($v.DriveLetter):..."
  Optimize-Volume -DriveLetter $v.DriveLetter -ReTrim -Verbose 4>&1 | ForEach-Object { Write-Output $_ }
}
Write-Output "Drive optimization complete."
"#;
                run_admin_shell(script).await
            }
            other => (false, format!("unknown Windows quick fix: {other}")),
        }
    }
    #[cfg(not(windows))]
    {
        match key.as_str() {
            "empty_recycle_bin" => {
                let script = r#"
bytes=0
for d in /root/.local/share/Trash /home/*/.local/share/Trash; do
  [ -d "$d" ] || continue
  sz=$(du -sb "$d" 2>/dev/null | awk '{print $1}')
  bytes=$((bytes + ${sz:-0}))
  rm -rf "$d/files/"* "$d/info/"* 2>/dev/null || true
done
mb=$(awk "BEGIN {printf \"%.1f\", $bytes/1048576}")
echo "Trash emptied across local accounts (freed ~${mb} MB)."
"#;
                run_admin_shell(script).await
            }
            "clean_temp" => {
                let script = r#"
find /tmp -mindepth 1 -mtime +1 -delete 2>/dev/null || true
if command -v journalctl >/dev/null 2>&1; then
  journalctl --vacuum-time=7d 2>&1 | tail -n 5
fi
if command -v apt-get >/dev/null 2>&1; then
  apt-get clean 2>&1 || true
fi
echo "System temp files, package cache, and old journals cleaned."
"#;
                run_admin_shell(script).await
            }
            "check_disk" => {
                let script = r#"
echo "=== Internal Block Devices & Filesystem Health ==="
lsblk -d -o NAME,MODEL,SIZE,ROTA,TRAN 2>/dev/null || true
echo ""
if command -v smartctl >/dev/null 2>&1; then
  for dev in /dev/sd? /dev/nvme?n?; do
    [ -e "$dev" ] || continue
    echo "--- SMART check: $dev ---"
    smartctl -H "$dev" 2>/dev/null | grep -E "Model|result|overall-health" || true
    smartctl -t short "$dev" 2>/dev/null | grep -E "Testing has begun|Please wait" || true
  done
else
  echo "smartctl not installed; checking kernel disk I/O log:"
fi
dmesg -T 2>/dev/null | grep -iE "I/O error|bad sector|blk_update_request|nvme.*error|ata.*error" | tail -n 15 || echo "No recent kernel disk I/O errors."
"#;
                run_admin_shell(script).await
            }
            "schedule_disk_repair" => {
                let script = r#"
touch /forcefsck 2>/dev/null || true
root_dev=$(findmnt -n -o SOURCE / 2>/dev/null || true)
if [ -n "$root_dev" ] && command -v tune2fs >/dev/null 2>&1; then
  tune2fs -c 1 "$root_dev" 2>&1 || true
fi
echo "Scheduled filesystem integrity check on next reboot (root: ${root_dev:-unknown})."
"#;
                run_admin_shell(script).await
            }
            "flush_dns" => {
                let script = r#"
if command -v resolvectl >/dev/null 2>&1; then
  resolvectl flush-caches && echo "systemd-resolved DNS cache flushed."
elif command -v systemd-resolve >/dev/null 2>&1; then
  systemd-resolve --flush-caches && echo "DNS cache flushed."
elif command -v nscd >/dev/null 2>&1; then
  nscd -i hosts && echo "nscd host cache flushed."
else
  echo "No local DNS cache daemon running (using direct /etc/resolv.conf)."
fi
"#;
                run_admin_shell(script).await
            }
            "repair_os_files" => {
                let script = r#"
if command -v dpkg >/dev/null 2>&1; then
  dpkg --configure -a 2>&1 || true
  apt-get check 2>&1
elif command -v rpm >/dev/null 2>&1; then
  rpm --rebuilddb 2>&1 && echo "RPM database verified."
else
  echo "Package manager check not applicable on this distribution."
fi
"#;
                run_admin_shell(script).await
            }
            "trim_drives" => {
                let script = r#"
if command -v fstrim >/dev/null 2>&1; then
  fstrim -av 2>&1
else
  echo "fstrim utility not installed."
fi
"#;
                run_admin_shell(script).await
            }
            other => (false, format!("unknown Linux quick fix: {other}")),
        }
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
