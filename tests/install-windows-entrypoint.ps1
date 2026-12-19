# Offline fixture: substitute only the downloader. Run in regular Windows PowerShell or pwsh.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$readme = [IO.File]::ReadAllText((Join-Path $PSScriptRoot '../README.md'))
$line = @($readme -split '\r?\n' | Where-Object { $_ -match '/latest/download/install\.ps1' })
if ($line.Count -ne 1) { throw 'Expected exactly one public Windows install command.' }
$tokens = $null
$parseErrors = $null
$null = [Management.Automation.Language.Parser]::ParseInput($line[0], [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count -ne 0) { throw ($parseErrors -join '; ') }

$script:downloaded = $null
$script:failDownload = $false
$envKey = 'SSMCP_WINDOWS_TEST_MARKER'
$oldValue = [Environment]::GetEnvironmentVariable($envKey)
function Invoke-TestDownload {
    param([string]$Uri, [string]$OutFile, [string]$ErrorAction)
    if ($Uri -ne 'https://github.com/LIghtJUNction/ssmcp/releases/latest/download/install.ps1' -or $ErrorAction -ne 'Stop') {
        throw 'The documented command did not request the official installer with terminating errors.'
    }
    $script:downloaded = $OutFile
    [IO.File]::WriteAllText($OutFile, 'if ($args.Count) { throw "Unexpected installer arguments." }; $env:SSMCP_WINDOWS_TEST_MARKER="current-session"')
    if ($script:failDownload) { throw 'synthetic download failed' }
}
Set-Alias irm Invoke-TestDownload -Scope Local
try {
    & ([scriptblock]::Create($line[0]))
    if ([Environment]::GetEnvironmentVariable($envKey) -ne 'current-session') {
        throw 'Installer did not execute in the current PowerShell process.'
    }
    if ([IO.File]::Exists($script:downloaded)) { throw 'Installer temp file was not cleaned up.' }
    [Environment]::SetEnvironmentVariable($envKey, $null)
    $script:failDownload = $true
    try {
        & ([scriptblock]::Create($line[0]))
        throw 'Synthetic download failure was ignored.'
    } catch {
        if ($_.Exception.Message -ne 'synthetic download failed') { throw }
    }
    if ([Environment]::GetEnvironmentVariable($envKey) -or [IO.File]::Exists($script:downloaded)) {
        throw 'Failed download executed a partial script or retained its temp file.'
    }
} finally {
    [Environment]::SetEnvironmentVariable($envKey, $oldValue)
}

