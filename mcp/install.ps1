# Registers the Burrow MCP server with Claude Desktop and Claude Code,
# and installs the agent skill for Claude Code.
# Run:  powershell -ExecutionPolicy Bypass -File mcp\install.ps1
param(
    [string]$Exe = ""
)

# Prefer the installed app (stable path, never locked by a rebuild), then a local build.
if (-not $Exe) {
    $installed = Join-Path $env:LOCALAPPDATA "Burrow\burrow.exe"
    $built = Join-Path $PSScriptRoot "..\target\release\burrow.exe"
    $Exe = if (Test-Path $installed) { $installed } else { $built }
}
$Exe = [System.IO.Path]::GetFullPath($Exe)
if (-not (Test-Path $Exe)) {
    Write-Error "Not found: $Exe. Install Burrow or build it with: cargo build --release"
    exit 1
}
Write-Host "Using $Exe"

function Write-JsonNoBom($path, $obj) {
    $text = $obj | ConvertTo-Json -Depth 20
    [System.IO.File]::WriteAllText($path, $text, (New-Object System.Text.UTF8Encoding $false))
}

# Claude Desktop: classic install keeps its config in %APPDATA%\Claude; the
# Microsoft Store build keeps it inside its package folder.
$desktopDirs = @()
$classic = Join-Path $env:APPDATA "Claude"
if ((Test-Path $classic) -or (Test-Path (Join-Path $env:LOCALAPPDATA "AnthropicClaude"))) { $desktopDirs += $classic }
Get-ChildItem (Join-Path $env:LOCALAPPDATA "Packages") -Directory -Filter "Claude_*" -ErrorAction SilentlyContinue |
    ForEach-Object { $desktopDirs += (Join-Path $_.FullName "LocalCache\Roaming\Claude") }
$desktopFound = $desktopDirs.Count -gt 0
foreach ($dir in $desktopDirs) {
    $cfg = Join-Path $dir "claude_desktop_config.json"
    New-Item -ItemType Directory -Force $dir | Out-Null
    $json = if (Test-Path $cfg) { Get-Content $cfg -Raw | ConvertFrom-Json } else { [pscustomobject]@{} }
    if ($null -eq $json) { $json = [pscustomobject]@{} }
    if (-not $json.PSObject.Properties["mcpServers"]) {
        $json | Add-Member -NotePropertyName mcpServers -NotePropertyValue ([pscustomobject]@{})
    }
    $entry = [pscustomobject]@{ command = $Exe; args = @("--mcp") }
    $json.mcpServers | Add-Member -NotePropertyName burrow -NotePropertyValue $entry -Force
    if (Test-Path $cfg) { Copy-Item $cfg "$cfg.bak" -Force }
    Write-JsonNoBom $cfg $json
    Write-Host "Claude Desktop: added 'burrow' to $cfg (restart Claude Desktop)"
}
if (-not $desktopFound) { Write-Host "Claude Desktop not found; skipped." }

# Claude Code: user-scope MCP server + skill
if (Get-Command claude -ErrorAction SilentlyContinue) {
    claude mcp remove burrow -s user 2>$null | Out-Null
    claude mcp add burrow -s user -- "$Exe" --mcp
    Write-Host "Claude Code: added 'burrow' (user scope)"
} else {
    Write-Host "Claude Code CLI not found; skipped. Later run: claude mcp add burrow -s user -- `"$Exe`" --mcp"
}
$skillDst = Join-Path $env:USERPROFILE ".claude\skills\burrow"
New-Item -ItemType Directory -Force $skillDst | Out-Null
Copy-Item (Join-Path $PSScriptRoot "..\skill\burrow\SKILL.md") $skillDst -Force
Write-Host "Skill installed to $skillDst"
