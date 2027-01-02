<#
.SYNOPSIS
    OpenEndpoint Agent — Active Directory (GPO) Computer Startup Deployment Script.
.DESCRIPTION
    Idempotent, silent deployment script designed for Active Directory Group Policy:
      GPO -> Computer Configuration -> Policies -> Windows Settings -> Scripts (Startup/Shutdown) -> Startup -> PowerShell Scripts

    Features:
    - Runs natively as NT AUTHORITY\SYSTEM at boot (zero user prompts, zero UAC).
    - Idempotent: exits in < 0.2s when already installed at >= MinVersion and enrolled.
    - Supports both SMB/SYSVOL share (\\domain.local\NETLOGON\OpenEndpoint\OpenEndpoint-Agent-Setup.msi)
      and direct HTTP/HTTPS download from your OpenEndpoint server.
    - Smart Dual-Route Failover: tries LocalServer (LAN) first, automatically falls back to HTTPS Server.
    - Optional -TagFromOU automatically tags the endpoint with its Active Directory OU name.
    - Logs all actions cleanly to C:\ProgramData\OpenEndpoint\ad-deploy.log.

.EXAMPLE
    GPO Script Parameters:
    -Server "https://endpoint.yourdomain.com" -LocalServer "http://192.168.1.50:10084" -Key "oe_enroll_..." -TagFromOU
.EXAMPLE
    With SYSVOL / UNC MSI share:
    -Server "https://endpoint.yourdomain.com" -Key "oe_enroll_..." -MsiPath "\\corp.local\NETLOGON\OpenEndpoint\OpenEndpoint-Agent-Setup.msi"
#>
param(
    [Parameter(Mandatory = $true)][string]$Server,
    [Parameter(Mandatory = $true)][string]$Key,
    [string]$LocalServer = "",
    [string]$MsiPath = "",
    [string]$Tags = "",
    [string]$MinVersion = "0.4.7",
    [string]$CaCert = "",
    [switch]$TagFromOU,
    [switch]$Insecure,
    [switch]$ForceReinstall
)

$ErrorActionPreference = "Stop"

# Ensure TLS 1.2+ on Windows 10/11 / Server 2016+ PowerShell 5.1
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 -bor [Net.SecurityProtocolType]::Tls13
} catch {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
}

$DataDir    = "C:\ProgramData\OpenEndpoint"
$ConfigPath = Join-Path $DataDir "agent.toml"
$LogPath    = Join-Path $DataDir "ad-deploy.log"
$InstallDir = "C:\Program Files\OpenEndpoint"
$AgentExe   = Join-Path $InstallDir "openendpoint-agent.exe"

New-Item -ItemType Directory -Force -Path $DataDir | Out-Null

function Write-Log([string]$Msg) {
    $line = "$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') [AD-DEPLOY] $Msg"
    Add-Content -Path $LogPath -Value $line -ErrorAction SilentlyContinue
}

function Compare-SemVer([string]$Current, [string]$Required) {
    try {
        $c = [version]($Current -replace '[^0-9\.]', '')
        $r = [version]($Required -replace '[^0-9\.]', '')
        return ($c -ge $r)
    } catch {
        return $false
    }
}

function Test-EndpointHealth([string]$BaseUrl) {
    if (-not $BaseUrl) { return $false }
    try {
        $u = "$($BaseUrl.TrimEnd('/'))/api/health"
        $resp = Invoke-WebRequest -Uri $u -TimeoutSec 3 -UseBasicParsing -ErrorAction Stop
        return ($resp.StatusCode -ge 200 -and $resp.StatusCode -lt 300)
    } catch {
        return $false
    }
}

function Get-AdOuTag {
    try {
        $searcher = New-Object System.DirectoryServices.DirectorySearcher
        $searcher.Filter = "(&(objectCategory=computer)(name=$env:COMPUTERNAME))"
        $res = $searcher.FindOne()
        if ($res -and $res.Path) {
            if ($res.Path -match 'OU=([^,]+)') {
                return ($Matches[1] -replace '[^A-Za-z0-9\-_ ]', '').Trim()
            }
        }
    } catch {}
    return ""
}

try {
    $Server      = $Server.Trim().TrimEnd('/')
    $LocalServer = $LocalServer.Trim().TrimEnd('/')

    # 1) Fast idempotent exit when already installed at >= MinVersion and enrolled
    if (-not $ForceReinstall -and (Test-Path $AgentExe) -and (Test-Path $ConfigPath)) {
        $verOut = (& $AgentExe --version 2>$null) -join " "
        $installedVer = if ($verOut -match '(\d+\.\d+\.\d+)') { $Matches[1] } else { "0.0.0" }
        if (Compare-SemVer $installedVer $MinVersion) {
            # Ensure scheduled task is running
            $task = Get-ScheduledTask -TaskName "OpenEndpointAgent" -ErrorAction SilentlyContinue
            if (-not $task) {
                Write-Log "Agent v$installedVer present but task missing; registering service..."
                & $AgentExe install-service --config $ConfigPath | Out-Null
            } elseif ($task.State -ne 'Running') {
                Start-ScheduledTask -TaskName "OpenEndpointAgent" -ErrorAction SilentlyContinue
            }
            exit 0
        }
        Write-Log "Upgrading OpenEndpoint agent from v$installedVer to v$MinVersion..."
    }

    # 2) Choose fastest reachable download route (Local LAN first, then HTTPS)
    $DownloadBase = $Server
    if ($LocalServer -and (Test-EndpointHealth $LocalServer)) {
        $DownloadBase = $LocalServer
        Write-Log "Local LAN server reachable ($LocalServer); using LAN route for download."
    } else {
        Write-Log "Using primary server route ($Server)."
    }

    # 3) Assemble tags (including optional AD Organizational Unit tag)
    $tagList = @()
    if ($Tags) {
        $tagList += ($Tags -split ',' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    }
    if ($TagFromOU) {
        $ou = Get-AdOuTag
        if ($ou) {
            $tagList += "ou:$ou"
            Write-Log "Detected Active Directory OU tag: ou:$ou"
        }
    }
    if ($env:USERDOMAIN) {
        $tagList += "ad:$($env:USERDOMAIN.ToLower())"
    }
    $finalTags = ($tagList | Select-Object -Unique) -join ","

    # 4) Acquire MSI installer (UNC/SYSVOL share or HTTP/HTTPS download)
    $localMsi = Join-Path $env:TEMP "OpenEndpoint-Agent-Setup.msi"
    if ($MsiPath -and (Test-Path $MsiPath)) {
        Write-Log "Copying MSI from share: $MsiPath"
        Copy-Item -Path $MsiPath -Destination $localMsi -Force
    } else {
        $msiUrl = "$DownloadBase/download/OpenEndpoint-Agent-Setup.msi"
        Write-Log "Downloading MSI from $msiUrl"
        Invoke-WebRequest -Uri $msiUrl -OutFile $localMsi -UseBasicParsing
    }

    # 5) Stop running agent cleanly before MSI install/upgrade
    schtasks.exe /End /TN OpenEndpointAgent 2>$null | Out-Null
    Stop-Process -Name "openendpoint-agent" -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 500

    # 6) Install silently via Windows Installer (msiexec)
    $msiLog = Join-Path $DataDir "msi-install.log"
    Write-Log "Running msiexec /i $localMsi /qn..."
    $proc = Start-Process -FilePath "msiexec.exe" -ArgumentList @(
        "/i", "`"$localMsi`"",
        "/qn",
        "/norestart",
        "/L*v", "`"$msiLog`""
    ) -Wait -PassThru

    if ($proc.ExitCode -ne 0 -and $proc.ExitCode -ne 3010) {
        throw "msiexec exited with code $($proc.ExitCode). Check $msiLog"
    }
    Remove-Item -Force $localMsi -ErrorAction SilentlyContinue

    if (-not (Test-Path $AgentExe)) {
        throw "Expected agent binary not found at $AgentExe after MSI install"
    }

    # 7) Enroll if not already enrolled (re-enroll preserves existing hardware ID on server!)
    if (-not (Test-Path $ConfigPath) -or $ForceReinstall) {
        $enrollArgs = @(
            "--config", $ConfigPath,
            "enroll",
            "--server", $Server,
            "--key", $Key,
            "--name", $env:COMPUTERNAME
        )
        if ($LocalServer) { $enrollArgs += @("--local-server", $LocalServer) }
        if ($finalTags)   { $enrollArgs += @("--tags", $finalTags) }
        if ($CaCert)      { $enrollArgs += @("--ca-cert", $CaCert) }
        if ($Insecure)    { $enrollArgs += "--insecure" }

        Write-Log "Enrolling $env:COMPUTERNAME with $Server (local failover: $(if ($LocalServer) { $LocalServer } else { 'none' }))..."
        $eProc = Start-Process -FilePath $AgentExe -ArgumentList $enrollArgs -Wait -PassThru -NoNewWindow
        if ($eProc.ExitCode -ne 0) {
            throw "openendpoint-agent enroll failed with exit code $($eProc.ExitCode)"
        }
    }

    # 8) Register & start SYSTEM scheduled task
    Write-Log "Installing and starting OpenEndpointAgent SYSTEM service..."
    $sProc = Start-Process -FilePath $AgentExe -ArgumentList @("--config", $ConfigPath, "install-service") -Wait -PassThru -NoNewWindow
    if ($sProc.ExitCode -ne 0) {
        throw "openendpoint-agent install-service failed with exit code $($sProc.ExitCode)"
    }

    Write-Log "SUCCESS: OpenEndpoint agent deployed and running on $env:COMPUTERNAME."
    exit 0
}
catch {
    Write-Log "ERROR: $($_.Exception.Message)"
    exit 1
}
