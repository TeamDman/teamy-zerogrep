#!/usr/bin/env pwsh
$ErrorActionPreference = 'Stop'

cargo install --path $PSScriptRoot --locked
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

Write-Host "Now in PATH:"
(Get-Command teamy-zerogrep).Source
teamy-zerogrep --version
