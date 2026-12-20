[CmdletBinding()]
param([Parameter(Mandatory)][String]$Archive,
      [Parameter(Mandatory)][ValidatePattern('^[0-9a-fA-F]{64}$')][String]$ExpectedSha256)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
    throw 'Requires an empty disposable GitHub-hosted Windows VM'
}
$Archive = (Resolve-Path -LiteralPath $Archive).Path
if ((Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash -cne $ExpectedSha256.ToUpperInvariant()) {
    throw 'Exact Linux fixture archive checksum mismatch'
}
$wsl = Join-Path $env:SystemRoot 'System32/wsl.exe'
$distro = 'Ubuntu-24.04'
$nonce = [Guid]::NewGuid().ToString('N')
$name = 'ssmcpci' + $nonce.Substring(0,10)
$root = Join-Path ([Environment]::GetFolderPath('CommonDocuments')) ('ssmcp-meter-test-' + $nonce)
$linuxRoot = "/tmp/ssmcp-meter-lab-$nonce"
$linuxWork = "$linuxRoot/work"
$linuxReceipt = "$linuxRoot/instance"
$secret = [Security.SecureString]::new()
$sidecar = $null
$account = $null
$child = $null
$linuxStarted = $false

function New-LinuxProcess([string[]]$ArgsTail) {
    $si = [Diagnostics.ProcessStartInfo]::new($wsl)
    $si.UseShellExecute = $false
    $si.RedirectStandardOutput = $true
    $si.RedirectStandardError = $true
    foreach ($arg in @('--distribution',$distro,'--user','root','--exec')+$ArgsTail) {
        $si.ArgumentList.Add($arg)
    }
    return [Diagnostics.Process]::Start($si)
}
function Linux([string]$Label, [string[]]$ArgsTail, [int]$MaxSeconds=75, [switch]$Capture) {
    $p = New-LinuxProcess $ArgsTail
    try {
        $output = $p.StandardOutput.ReadToEndAsync()
        $errorLog = $p.StandardError.ReadToEndAsync()
        if (!$p.WaitForExit(1000 * $MaxSeconds)) {
            $p.Kill($true)
            throw "$Label timed out"
        }
        if ($p.ExitCode -ne 0) {
            if ($Label -in @('Validate Linux shell grammar','Linux prerequisites')) {
                $diagnostic = $errorLog.GetAwaiter().GetResult()
                $category = switch -Regex ($diagnostic) {
                    'Syntax error|unexpected token|Illegal option' { 'shell syntax'; break }
                    'Could not resolve|Temporary failure resolving' { 'package repository DNS'; break }
                    'Failed to fetch|Unable to locate package' { 'package availability'; break }
                    'not found' { 'missing prerequisite'; break }
                    default { 'prerequisite command' }
                }
                throw "$Label failed ($category; exit $($p.ExitCode))"
            }
            throw "$Label failed with exit $($p.ExitCode)"
        }
        if ($Capture) {
            $text = $output.GetAwaiter().GetResult()
            if ($text.Length -gt 65536) { throw "$Label exceeded bounded output" }
            return $text
        }
    } finally {
        if (!$p.HasExited) { $p.Kill($true) }
        $p.Dispose()
    }
}

function Clear-OwnedFixtureProfile([string]$Sid) {
    # The shell and its browser callbacks must have exited before this point.
    # Wait for Windows to unload only the exact disposable account profile;
    # never kill an unverified process or touch another user's profile.
    for ($attempt = 0; $attempt -lt 120; $attempt++) {
        $profile = Get-CimInstance -ClassName Win32_UserProfile -Filter "SID='$Sid'"
        if (!$profile) { return }
        if ($profile.Special -or $profile.SID -cne $Sid) {
            throw 'Refusing to touch a special or mismatched fixture profile'
        }
        if (!$profile.Loaded) {
            Remove-CimInstance -InputObject $profile
            return
        }
        if (($attempt -eq 10) -or ($attempt -gt 10 -and $attempt % 10 -eq 0)) {
            $targets = Get-CimInstance -ClassName Win32_Process | Where-Object {
                $_.ProcessId -ne $PID
            }
            foreach ($target in $targets) {
                $owner = Invoke-CimMethod -InputObject $target -MethodName GetOwnerSid
                if ($owner.ReturnValue -eq 0 -and $owner.Sid -ceq $Sid) {
                    Stop-Process -Id $target.ProcessId -Force -ErrorAction Stop
                }
            }
        }
        Start-Sleep -Milliseconds 500
    }
    throw 'Exact disposable profile remained loaded after bounded cleanup wait'
}

try {
    $linuxStarted = $true
    $prerequisites = @'
set -eu
command -v python3 >/dev/null
command -v openssl >/dev/null
if ! command -v nginx >/dev/null; then
    test ! -e /usr/sbin/policy-rc.d
    printf '#!/bin/sh\nexit 101\n' > /usr/sbin/policy-rc.d
    chmod 755 /usr/sbin/policy-rc.d
    trap 'rm -f /usr/sbin/policy-rc.d' EXIT
    apt-get update -qq
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends nginx
fi
'@
    # git for Windows may put CRLF in this PowerShell here-string. Pass the
    # exact portable POSIX script to WSL; do not alter command data or secrets.
    $prerequisites = $prerequisites.Replace("`r",'')
    Linux 'Validate Linux shell grammar' @('/bin/sh','-n','-c',$prerequisites)
    Linux 'Linux prerequisites' @('/bin/sh','-c',$prerequisites) 165
    Linux 'Create isolated actual Linux filesystem' @('mkdir','-m','700','-p',$linuxWork)
    $wslArchive = (Linux 'Locate checked source archive' @('wslpath','-au',$Archive) 15 -Capture).Trim()
    if ($wslArchive -notmatch '^/mnt/[a-z]/[^\r\n]+$') { throw 'Unexpected archive location' }
    Linux 'Extract exact test-only fixture' @('tar','-xzf',$wslArchive,'-C',$linuxWork)
    Linux 'Verify both exact isolated Linux executables' @('/bin/sh','-c','cd "$1" && sha256sum --strict -c SHA256SUMS','sh',$linuxWork)
    $sidecar = New-LinuxProcess @('python3','-u',"$linuxWork/tests/standalone_windows_meter_lab.py",
                                 '--meter',"$linuxWork/meter",'--receiver',"$linuxWork/ssmcpd",
                                 '--directory',$linuxReceipt)
    $sidecarOut = $sidecar.StandardOutput.ReadToEndAsync()
    $sidecarErr = $sidecar.StandardError.ReadToEndAsync()
    for ($i=0; $i -lt 25; $i++) {
        if ($sidecar.HasExited) { throw "Fixture process exited prematurely ($($sidecar.ExitCode))" }
        try {
            Linux 'Wait for owned fixture receipt' @('test','-f',"$linuxReceipt/ready.json") 5
            break
        } catch { if ($i -eq 24) { throw 'Failed waiting for private fixture readiness' }; Start-Sleep -Milliseconds 500 }
    }

    $binary = (Resolve-Path './target/debug/ssmcp.exe').Path
    $python = (Get-Command python.exe -CommandType Application | Where-Object Source -notmatch '\\WindowsApps\\' | Select-Object -First 1).Source
    foreach ($c in 'C1!z'.ToCharArray()) { $secret.AppendChar($c) }
    $random = [Security.Cryptography.RandomNumberGenerator]::GetBytes(32)
    $alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-'
    foreach ($b in $random) { $secret.AppendChar($alphabet[$b % 64]) }
    [Array]::Clear($random)
    $secret.MakeReadOnly()
    $account = New-LocalUser -Name $name -Password $secret -Description 'Ephemeral SSMCP Meter standard test fixture' -AccountNeverExpires -ErrorAction Stop
    $sid = $account.SID.Value
    $admins = [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')
    if (@(Get-LocalGroupMember -SID $admins | Where-Object { $_.SID.Value -eq $sid }).Count -ne 0) {
        throw 'Ephemeral test identity unexpectedly has administrator membership'
    }
    $null = New-Item -ItemType Directory -Path $root
    $runner = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    & icacls.exe $root /inheritance:r /grant:r "*${runner}:(OI)(CI)F" '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' "*${sid}:(OI)(CI)RX" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Unable to set private fixture ACL' }
    $results = Join-Path $root 'results'
    $null = New-Item -ItemType Directory -Path $results
    & icacls.exe $results /grant:r "*${sid}:(OI)(CI)M" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Unable to set private output ACL' }

    Copy-Item -LiteralPath $binary -Destination (Join-Path $root 'ssmcp.exe')
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'windows-meter-owner-lab.py') -Destination (Join-Path $root 'e2e.py')
    $guestScript = Join-Path $root 'guest.ps1'
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'windows-meter-owner-hosted-guest.ps1') -Destination $guestScript
    @{python=$python} | ConvertTo-Json -Compress | Set-Content -LiteralPath (Join-Path $root 'fixture-tools.json') -Encoding utf8
    $raw = Linux 'Read private fixture receipt' @('cat',"$linuxReceipt/ready.json") 8 -Capture
    $parsed = $raw | ConvertFrom-Json
    if ($parsed.schema -cne 'ssmcp-meter-native-fixture-v1' -or $parsed.ca_file -cne 'fixture-ca.pem') { throw 'Bad private fixture receipt schema' }
    $ca = Linux 'Read public fixture CA' @('cat',"$linuxReceipt/fixture-ca.pem") 8 -Capture
    Set-Content -LiteralPath (Join-Path $root 'ready.json') -Value $raw -Encoding utf8 -NoNewline
    Set-Content -LiteralPath (Join-Path $root 'fixture-ca.pem') -Value $ca -Encoding utf8 -NoNewline
    $stdout = Join-Path $results 'stdout.txt'
    $stderr = Join-Path $results 'stderr.txt'
    $credential = [Management.Automation.PSCredential]::new((".\" + $name), $secret)
    $child = Start-Process -FilePath (Join-Path $PSHOME 'pwsh.exe') -Credential $credential -UseNewEnvironment -WorkingDirectory $root -ArgumentList @(
        '-NoLogo','-NoProfile','-NonInteractive','-File',('"' + $guestScript + '"'),'-ExpectedSid',$sid
    ) -RedirectStandardOutput $stdout -RedirectStandardError $stderr -PassThru
    # Allow both bounded owner exchanges to finish before outer guest cleanup.
    if (!$child.WaitForExit(360000)) { throw 'Native private fixture runtime exceeded deadline' }
    $child.WaitForExit()
    $childExit = $child.ExitCode
    Write-Host "CHECK native fixture guest exit=$childExit"
    $lines = Get-Content -LiteralPath $stdout
    # Print only known evidence. Authorization URLs or child stderr are never emitted.
    $lines | Where-Object { $_ -match '^(Secondary standard token: elevated=0, session=[0-9]+, UIAccess=0, integrity=8192|PASS enrolled native browser consumer grants for two separate synthetic users|PASS independently consented ordinary consumer token; no owner-terminal authority|PASS enrolled native publisher device grant: (cmd|powershell)|PASS fixed benign Windows probe and denied wrong-account and ordinary-cache attempts: (cmd|powershell)|PASS same publisher handles independent commands and recovers after nonzero exit: (cmd|powershell)|PASS private Meter native Windows owner fixture; no production relay used)$' } | ForEach-Object { Write-Host $_ }
    $lines | Where-Object { $_ -match '^CHECK native fixture (cmd|powershell) (owner|other|ordinary|isolated): (process deadline expired|process launch failed|exit=-?[0-9]{1,10}; (HTTP [1-5][0-9][0-9]|no HTTP error|no enrolled cache|credential refresh failed|unsupported operation|enrollment profile rejected|credential client mismatch|relay discovery failed|invalid device name|invalid terminal response|invalid terminal route|connection closed|incomplete response|timeout|certificate verification failed|terminal command exit [0-9]{1,10}|unclassified failure|stage (session|profile|authorization|tls-timeout|tls-connect|tls-peer|http-handshake|http-request|http-body|response-json|response-schema|http-connection|exchange-timeout)))$' } | ForEach-Object { Write-Host $_ }
    if ($childExit -ne 0 -or 'PASS private Meter native Windows owner fixture; no production relay used' -cnotin $lines) {
        Get-Content -LiteralPath $stderr | Where-Object {
            $_ -match '^Private Meter fixture failed: (Fixed native command exceeded process deadline|Fixed native command could not start|Unexpected status from fixed native CLI action|Fixed benign terminal validation did not match|Fixed benign terminal result too large|Fixed benign terminal result is not an object|Fixed benign terminal streams or exit code did not match|Publisher stopped during repeated commands|Denied fixture attempt returned probe output|Expected authorization denial was not observed|Explicit owner profile did not fail closed on missing enrolled state|Fixture event reader did not stop|fixture filesystem or cleanup error|Native CLI exited before (cmd|powershell) (publisher device consent|authenticated publisher)|Timed out waiting for (cmd|powershell) (publisher device consent|authenticated publisher))$'
        } | ForEach-Object { Write-Host $_ }
        if (@(Get-Content -LiteralPath $stderr | Where-Object { $_ -ceq 'Private Meter fixture failed with unexpected transport or test data' }).Count -gt 0) { Write-Host 'Private Meter fixture failed with unexpected transport or test data' }
        throw 'Native standard-account Meter fixture did not finish verified proof'
    }
} finally {
    try {
        if ($child) {
            try {
                if (!$child.HasExited) {
                    & taskkill.exe /PID $child.Id /T /F | Out-Null
                    if (!$child.WaitForExit(10000)) { throw 'Fixture guest process did not stop' }
                }
            } finally { $child.Dispose() }
        }
        if ($sidecar) {
            try {
                if (!$sidecar.HasExited) {
                    $sidecar.Kill($true)
                    if (!$sidecar.WaitForExit(5000)) { throw 'Fixture sidecar process did not stop' }
                }
            } finally { $sidecar.Dispose() }
        }
        if ($linuxStarted) { & $wsl --terminate $distro 2>&1 | Out-Null }
    } finally {
        try {
            if ($account) {
                try {
                    Clear-OwnedFixtureProfile $account.Sid.Value
                } finally { Remove-LocalUser -SID $account.Sid -ErrorAction Stop }
            }
        } finally {
            if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
            $secret.Dispose()
        }
    }
}

Write-Host 'PASS disposable Windows fixture process and profile cleanup'
