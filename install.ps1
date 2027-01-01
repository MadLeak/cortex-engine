# Copyright (c) 2026 Adhonys Diaz · By MadLeak · PolyForm Noncommercial 1.0.0 (see LICENSE.md)
# Installs Cortex on Windows with Docker Desktop alone. A normal PowerShell, no administrator:
#   powershell -ExecutionPolicy Bypass -File install.ps1            # this machine: http://cortex.localhost:8790
# It writes .env when there is none, creates %USERPROFILE%\Vaults and starts the container. After that, an agent is
# connected from the hub's "Connect an agent" form, and .\cortex.ps1 is the command line (in the container too).
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
function Get-EnvValue($k) { if (Test-Path .env) { (Select-String -Path .env -Pattern "^$k=(.*)$" | Select-Object -Last 1).Matches.Groups[1].Value } }
if (-not (Get-Command docker -ErrorAction SilentlyContinue)) { throw 'missing: Docker Desktop (docker)' }
docker compose version | Out-Null; if ($LASTEXITCODE) { throw 'missing: docker compose v2' }

if (-not (Test-Path .env)) {
  $name = ''; $email = ''
  if (Get-Command git -ErrorAction SilentlyContinue) { $name = (git config --global user.name); $email = (git config --global user.email) }
  if (-not $name -or -not $email) { Write-Host 'warning: git has no global user.name / user.email: the hub will not commit what it learns until you set CORTEX_GIT_NAME and CORTEX_GIT_EMAIL in .env' }
  $lit = { param($x) "$x".Replace('$', '$$') }   # a replacement text is literal: a $ in a name is not a group reference
  $text = (Get-Content .env.example -Raw) -replace '(?m)^CORTEX_OWNER=.*$', "CORTEX_OWNER=$(& $lit $(if ($name) { $name } else { 'the owner' }))" `
    -replace '(?m)^CORTEX_GIT_NAME=.*$', "CORTEX_GIT_NAME=$(& $lit $name)" -replace '(?m)^CORTEX_GIT_EMAIL=.*$', "CORTEX_GIT_EMAIL=$(& $lit $email)"
  [IO.File]::WriteAllText((Join-Path $PSScriptRoot '.env'), $text, (New-Object Text.UTF8Encoding $false))   # UTF-8 without BOM: Windows PowerShell 5.1 would write cp1252 and a non-ASCII name would reach the hub as invalid UTF-8
  'wrote .env' }
$vaults = Get-EnvValue CORTEX_VAULTS; if (-not $vaults) { $vaults = Join-Path $env:USERPROFILE 'Vaults' }
$folder = $vaults -match '[\\/]'   # a bare name (CORTEX_VAULTS=cortex-vaults) is a Docker volume: no folder here
if ($folder) { New-Item -ItemType Directory -Force -Path $vaults | Out-Null }
# the sync's token file is mounted into the container: when it is missing Docker makes a root-owned folder in its place
$pt = Get-EnvValue CORTEX_PUSH_TOKEN_HOST; if (-not $pt) { $pt = Join-Path $env:USERPROFILE '.cortex-secrets\push.token' }
if (Test-Path $pt -PathType Container) { throw "$pt is a folder (Docker made it): remove it and run again" }
if (-not (Test-Path $pt)) { New-Item -ItemType Directory -Force -Path (Split-Path $pt) | Out-Null; New-Item -ItemType File -Path $pt | Out-Null }
docker compose up -d --build; if ($LASTEXITCODE) { throw 'docker compose failed' }
for ($i = 0; $i -lt 300 -and -not (docker compose logs hub 2>$null | Select-String -SimpleMatch 'cortex-mcp: serving'); $i++) {
  if ($i -eq 45) { Write-Host "still starting: the hub first upgrades the vaults' engine and migrates their data (a large vault can take minutes); waiting up to 5 minutes" }
  Start-Sleep 1
}
if (-not (docker compose logs hub 2>$null | Select-String -SimpleMatch 'cortex-mcp: serving')) { throw 'the hub did not start in 5 minutes: docker compose logs hub' }

$domain = Get-EnvValue CORTEX_DOMAIN; if (-not $domain) { $domain = 'cortex.localhost' }
$port = Get-EnvValue CORTEX_PORT; if (-not $port) { $port = '8790' }
$url = "http://${domain}:$port"
"Ready: $url - 'Connect an agent' gives the line your agent's MCP client needs. Command line: .\cortex.ps1 list"
