#!/usr/bin/env pwsh
$ErrorActionPreference = 'Stop'

# Resolve Cargo's bin directory so a running teamy-zerogrep (e.g. MCP server)
# can be safely displaced on Windows via rename without killing the process.
$cargoRoot = if (-not [string]::IsNullOrWhiteSpace($env:CARGO_INSTALL_ROOT)) {
    $env:CARGO_INSTALL_ROOT
} elseif (-not [string]::IsNullOrWhiteSpace($env:CARGO_HOME)) {
    $env:CARGO_HOME
} else {
    Join-Path ([Environment]::GetFolderPath('UserProfile')) '.cargo'
}
$binDir = Join-Path $cargoRoot 'bin'
$targetExe = Join-Path $binDir 'teamy-zerogrep.exe'
$backupExe = $null

if (Test-Path -LiteralPath $targetExe -PathType Leaf) {
    # Clean up any prior displaced binaries no longer held open.
    Get-ChildItem -LiteralPath $binDir -Filter 'teamy-zerogrep.exe.old*' -ErrorAction SilentlyContinue |
        ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }

    $stamp = Get-Date -Format 'yyyyMMddHHmmss'
    $candidate = Join-Path $binDir "teamy-zerogrep.exe.old.$stamp"
    Move-Item -LiteralPath $targetExe -Destination $candidate -Force
    $backupExe = $candidate
}

try {
    cargo install --path $PSScriptRoot --locked --offline
    if ($LASTEXITCODE -ne 0) {
        throw "cargo install exited with code $LASTEXITCODE"
    }
} catch {
    if ($backupExe -and -not (Test-Path -LiteralPath $targetExe -PathType Leaf)) {
        Move-Item -LiteralPath $backupExe -Destination $targetExe -Force -ErrorAction SilentlyContinue
    }
    throw
}

if ($backupExe) {
    Remove-Item -LiteralPath $backupExe -Force -ErrorAction SilentlyContinue
}

Write-Host "Now in PATH:"
(Get-Command teamy-zerogrep).Source
teamy-zerogrep --version
