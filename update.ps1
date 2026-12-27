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

cargo install --path . --locked
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

if ($Sign) {
    $cargoRoot = if (-not [string]::IsNullOrWhiteSpace($env:CARGO_INSTALL_ROOT)) {
        $env:CARGO_INSTALL_ROOT
    } elseif (-not [string]::IsNullOrWhiteSpace($env:CARGO_HOME)) {
        $env:CARGO_HOME
    } else {
        Join-Path ([Environment]::GetFolderPath('UserProfile')) '.cargo'
    }
    $installedExe = Join-Path (Join-Path $cargoRoot 'bin') 'teamy-zerogrep.exe'
    if (-not (Test-Path -LiteralPath $installedExe -PathType Leaf)) {
        $installedExe = (Get-Command teamy-zerogrep -ErrorAction Stop).Source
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
