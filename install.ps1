#!/usr/bin/env pwsh
param(
    [switch]$Sign,
    [switch]$SignScripts
)

$ErrorActionPreference = 'Stop'

$brokerCmd = $null
if ($Sign -or $SignScripts) {
    $brokerCmd = Get-Command teamy-broker -ErrorAction SilentlyContinue
    if (-not $brokerCmd) {
        Write-Error "teamy-broker was not found on PATH. Install teamy-broker or omit -Sign / -SignScripts for standalone unsigned builds."
        exit 1
    }
}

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

if ($Sign) {
    $installedExe = if (Test-Path -LiteralPath $targetExe -PathType Leaf) {
        $targetExe
    } else {
        (Get-Command teamy-zerogrep -ErrorAction Stop).Source
    }

    & $brokerCmd.Source sign `
        $installedExe `
        --tier app-code-signing `
        --target-app teamy-zerogrep `
        --purpose "Sign teamy-zerogrep binary" `
        --requesting-app teamy-zerogrep-install
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
}

# Notify Windows Explorer that the executable's embedded icon may have changed so cached thumbnails refresh.
if ($IsWindows -or $env:OS -eq 'Windows_NT') {
    try {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class ShellIconNotify {
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    public static extern void SHChangeNotify(int wEventId, uint uFlags, string dwItem1, IntPtr dwItem2);
}
'@ -ErrorAction SilentlyContinue
        # SHCNE_UPDATEITEM (0x2000) | SHCNF_PATHW (0x0005) | SHCNF_FLUSH (0x1000)
        [ShellIconNotify]::SHChangeNotify(0x00002000, 0x00001005, $targetExe, [IntPtr]::Zero)
        # SHCNE_ASSOCCHANGED (0x08000000) | SHCNF_IDLIST (0x0000)
        [ShellIconNotify]::SHChangeNotify(0x08000000, 0x00000000, $null, [IntPtr]::Zero)
        $ie4uinit = Get-Command ie4uinit.exe -ErrorAction SilentlyContinue
        if ($ie4uinit) {
            & $ie4uinit.Source -show | Out-Null
        }
    } catch {
        # Best-effort shell cache refresh; never fail installation.
    }
}

Write-Host "Now in PATH:"
(Get-Command teamy-zerogrep).Source
teamy-zerogrep --version

if ($SignScripts) {
    & $brokerCmd.Source sign `
        $PSCommandPath `
        --tier app-code-signing `
        --target-app teamy-zerogrep-scripts `
        --purpose "Sign teamy-zerogrep PowerShell script" `
        --requesting-app teamy-zerogrep-install
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
}
