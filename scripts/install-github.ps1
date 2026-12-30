# OpenEndpoint Windows Agent Installer (PowerShell)
# Downloads OpenEndpoint-Agent-Setup.exe from GitHub Release or your OpenEndpoint server.
# Usage (elevated PowerShell):
#   irm https://github.com/calz-openslops/openendpoint/releases/latest/download/install.ps1 | iex
# Or with parameters:
#   .\install.ps1 -Server "http://your-server:10084" -Key "oe_enroll_..."
param(
  [Parameter(Mandatory = $true)][string]$Server,
  [Parameter(Mandatory = $true)][string]$Key,
  [string]$Name = $env:COMPUTERNAME,
  [string]$Tags = "",
  [string]$CaCert = "",
  [switch]$Insecure,
  [string]$ReleaseUrl = "https://github.com/calz-openslops/openendpoint/releases/latest/download/OpenEndpoint-Agent-Setup.exe"
)
$ErrorActionPreference = "Stop"

try {
  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 -bor [Net.SecurityProtocolType]::Tls13
} catch {
  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
}

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
  throw "OpenEndpoint installer must run from an Administrator PowerShell window."
}

$Server = $Server.TrimEnd('/')
$setup = Join-Path $env:TEMP "OpenEndpoint-Agent-Setup.exe"
Write-Host "→ Downloading OpenEndpoint-Agent-Setup.exe"
try {
  Invoke-WebRequest -Uri "$Server/download/OpenEndpoint-Agent-Setup.exe" -OutFile $setup -UseBasicParsing
} catch {
  Write-Host "→ Falling back to GitHub Release download"
  Invoke-WebRequest -Uri $ReleaseUrl -OutFile $setup -UseBasicParsing
}

$arguments = @("--server", $Server, "--key", $Key)
if ($Name) { $arguments += @("--name", $Name) }
if ($Tags) { $arguments += @("--tags", $Tags) }
if ($CaCert) { $arguments += @("--ca-cert", $CaCert) }
if ($Insecure) { $arguments += "--insecure" }

Write-Host "→ Installing & enrolling OpenEndpoint agent"
$proc = Start-Process -FilePath $setup -ArgumentList $arguments -Wait -PassThru
if ($proc.ExitCode -ne 0) { throw "Installer exited with code $($proc.ExitCode)" }
Remove-Item -Force $setup -ErrorAction SilentlyContinue
Write-Host "✅ OpenEndpoint agent installed and running as SYSTEM."
