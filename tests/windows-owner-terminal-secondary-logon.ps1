[CmdletBinding()]
param()
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$nonce = [Guid]::NewGuid().ToString('N')
$name = 'ssmcpci' + $nonce.Substring(0, 10)
$root = Join-Path ([Environment]::GetFolderPath('CommonDocuments')) ('ssmcp-test-' + $nonce)
$outDir = Join-Path $root 'results'
$account = $null
$child = $null
$secret = [System.Security.SecureString]::new()

try {
    & cargo build --locked --bin ssmcp --bin ssmcpd
    if ($LASTEXITCODE -ne 0) { throw 'Native Windows relay build failed.' }
    $binary = (Resolve-Path './target/debug/ssmcp.exe').Path
    $daemon = (Resolve-Path './target/debug/ssmcpd.exe').Path
    $python = (Get-Command python.exe -CommandType Application | Where-Object Source -notmatch "\\WindowsApps\\" | Select-Object -First 1).Source
    $openssl = Join-Path $env:ProgramFiles 'Git/usr/bin/openssl.exe'
    if (!(Test-Path -LiteralPath $openssl -PathType Leaf)) {
        $openssl = (Get-Command openssl.exe -CommandType Application | Select-Object -First 1).Source
    }
    foreach ($c in 'C1!z'.ToCharArray()) { $secret.AppendChar($c) }
    $random = [Security.Cryptography.RandomNumberGenerator]::GetBytes(32)
    $alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-'
    foreach ($b in $random) { $secret.AppendChar($alphabet[$b % 64]) }
    [Array]::Clear($random)
    $secret.MakeReadOnly()
    $account = New-LocalUser -Name $name -Password $secret -Description 'Ephemeral SSMCP standard-token fixture' -AccountNeverExpires -ErrorAction Stop
    $sid = $account.SID.Value
    $adminGroup = [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')
    if (@(Get-LocalGroupMember -SID $adminGroup | Where-Object { $_.SID.Value -eq $sid }).Count -ne 0) {
        throw 'Fixture account unexpectedly belongs to Administrators.'
    }

    $null = New-Item -ItemType Directory -Path $root
    # No inherited permissions; only this runner account, SYSTEM, admins
    # and the fixture identity can see the synthetic files.
    $runner = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    & icacls.exe $root /inheritance:r /grant:r "*${runner}:(OI)(CI)F" '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' "*${sid}:(OI)(CI)RX" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Unable to set fixture ACL.' }
    $null = New-Item -ItemType Directory -Path $outDir
    & icacls.exe $outDir /grant:r "*${sid}:(OI)(CI)M" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Unable to restrict fixture output path.' }
    Copy-Item -LiteralPath $binary -Destination (Join-Path $root 'ssmcp.exe')
    Copy-Item -LiteralPath $daemon -Destination (Join-Path $root 'ssmcpd.exe')
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'windows-owner-terminal-e2e.py') -Destination (Join-Path $root 'e2e.py')
    @{python = $python; openssl = $openssl} | ConvertTo-Json -Compress |
        Set-Content -LiteralPath (Join-Path $root 'fixture-tools.json') -Encoding utf8
    $runnerScript = Join-Path $root 'guest.ps1'
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'windows-owner-terminal-guest.ps1') -Destination $runnerScript
    $credential = [Management.Automation.PSCredential]::new((".\" + $name), $secret)
    $stdout = Join-Path $outDir 'stdout.txt'
    $stderr = Join-Path $outDir 'stderr.txt'
    $child = Start-Process -FilePath (Join-Path $PSHOME 'pwsh.exe') -Credential $credential -LoadUserProfile -UseNewEnvironment -WorkingDirectory $root -ArgumentList @(
        '-NoLogo', '-NoProfile', '-NonInteractive', '-File', ('"' + $runnerScript + '"'), '-ExpectedSid', $sid
    ) -RedirectStandardOutput $stdout -RedirectStandardError $stderr -PassThru
    if (!$child.WaitForExit(240000)) { throw 'Secondary logon runtime smoke timed out.' }
    $result = [IO.File]::ReadAllText($stdout)
    Write-Host $result.Trim()
    if (Test-Path $stderr) {
        Get-Content -LiteralPath $stderr | Where-Object {
            $_ -match '^(diag |Cmd:|PowerShell:)'
        } | ForEach-Object { Write-Host $_ }
    }
    if ($child.ExitCode -ne 0 -or $result -notmatch '(?m)^Native Windows owner relay E2E: PASSED\.?\r?$') {
        if (Test-Path $stderr) { Write-Host ([IO.File]::ReadAllText($stderr).Trim()) }
        throw 'Secondary logon did not complete a verified native standard-user smoke.'
    }
    if ($env:GITHUB_STEP_SUMMARY) {
        Add-Content -Path $env:GITHUB_STEP_SUMMARY -Value 'Separate non-admin Windows local account: positive native relay owner/different-account acceptance PASSED; actual standard interactive token verified.'
    }
} finally {
    try {
        if ($child -and !$child.HasExited) {
            & taskkill.exe /PID $child.Id /T /F | Out-Null
            if (!$child.WaitForExit(10000)) { throw 'Failed to stop secondary-logon fixture process.' }
        }
    } finally {
        try {
            if ($account) {
                try {
                    $profile = Get-CimInstance -ClassName Win32_UserProfile -Filter "SID='$($account.Sid.Value)'"
                    if ($profile) {
                        if ($profile.Loaded -or $profile.Special -or $profile.SID -cne $account.Sid.Value) {
                            throw 'Temporary profile was not eligible for cleanup.'
                        }
                        Remove-CimInstance -InputObject $profile
                    }
                } finally {
                    Remove-LocalUser -SID $account.Sid -ErrorAction Stop
                }
            }
        } finally {
            if (Test-Path $root) { Remove-Item -LiteralPath $root -Recurse -Force }
            $secret.Dispose()
        }
    }
}
