[CmdletBinding()]
param()
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# This probe is deliberately invalid on a developer workstation or self-hosted VM.
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows') {
    throw 'Only run WSL preflight on a disposable GitHub-hosted Windows runner'
}
$wsl = Join-Path $env:SystemRoot 'System32/wsl.exe'
if (!(Test-Path -LiteralPath $wsl -PathType Leaf)) { throw 'WSL executable unavailable' }
function Clean-WSLOutput([object[]]$Lines) {
    return (($Lines -join "`n").Replace([string][char]0, '')).Trim()
}
function Invoke-WSL([string[]]$Arguments,[int]$Seconds=35) {
    $start = [Diagnostics.ProcessStartInfo]::new($wsl)
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    foreach ($arg in $Arguments) { $start.ArgumentList.Add($arg) }
    $p = [Diagnostics.Process]::Start($start)
    try {
        $stdout = $p.StandardOutput.ReadToEndAsync()
        $stderr = $p.StandardError.ReadToEndAsync()
        if (!$p.WaitForExit($Seconds * 1000)) {
            $p.Kill($true)
            throw 'WSL operation exceeded the disposable preflight deadline'
        }
        return @{code = $p.ExitCode; stdout = (Clean-WSLOutput @($stdout.GetAwaiter().GetResult()));
                 stderr = (Clean-WSLOutput @($stderr.GetAwaiter().GetResult()))}
    } finally {
        if (!$p.HasExited) { $p.Kill($true) }
        $p.Dispose()
    }
}
$status = Invoke-WSL @('--status')
$list = Invoke-WSL @('--list','--quiet')
$lines = @($list.stdout -split '[\r\n]+' | ForEach-Object { $_.Trim() })
$distro = @($lines | Where-Object { $_ -ceq 'Ubuntu-24.04' } | Select-Object -First 1)
if ($distro.Count -eq 0) {
    $installed = Invoke-WSL @('--install','--distribution','Ubuntu-24.04','--no-launch','--web-download') 150
    if ($installed.code -ne 0) {
        Write-Host "WSL status exit: $($status.code)"
        Write-Host "No preinstalled Ubuntu-24.04; official distro installation exit: $($installed.code)"
        throw 'No usable Linux distribution in this runner image'
    }
    $distro = @('Ubuntu-24.04')
}
$info = Invoke-WSL @('--list','--verbose')
if ($info.code -ne 0 -or
    -not ($info.stdout -split '[\r\n]+' | Where-Object { $_.Trim() -match '^\*?\s*Ubuntu-24\.04\s+.+\s+2$' })) {
    throw 'The pinned Ubuntu-24.04 fixture distribution must use WSL2'
}
Write-Host "Disposable runner WSL distro: $($distro[0])"
Write-Host $info.stdout
$linux = Invoke-WSL @('--distribution',$distro[0],'--user','root','--exec','/bin/sh','-c','test -d /proc/self/fd && command -v python3 >/dev/null && command -v openssl >/dev/null && uname -s')
if ($linux.code -ne 0 -or $linux.stdout -cne 'Linux') {
    Write-Host "Linux startup/features probe exit: $($linux.code)"
    throw 'WSL boot, /proc/self/fd or fixture Python unavailable'
}
$portReservation = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
$portReservation.Start()
try { $port = $portReservation.LocalEndpoint.Port } finally { $portReservation.Stop() }
$marker = 'ssmcp-private-loopback-' + ([Guid]::NewGuid().ToString('N'))
$serverCode = @'
import socket
import sys
with socket.socket() as sock:
    sock.settimeout(18)
    sock.bind(("127.0.0.1", int(sys.argv[1])))
    sock.listen(1)
    hit, _ = sock.accept()
    with hit:
        hit.sendall(sys.argv[2].encode())
'@
$serverStart = [Diagnostics.ProcessStartInfo]::new($wsl)
$serverStart.UseShellExecute = $false
$serverStart.RedirectStandardOutput = $true
$serverStart.RedirectStandardError = $true
foreach ($arg in @('--distribution',$distro[0],'--user','root','--exec','python3','-c',$serverCode,"$port",$marker)) {
    $serverStart.ArgumentList.Add($arg)
}
$sidecar = [Diagnostics.Process]::Start($serverStart)
try {
    $done = $false
    $until = [DateTime]::UtcNow.AddSeconds(15)
    while (!$done -and [DateTime]::UtcNow -lt $until -and !$sidecar.HasExited) {
        $client = [Net.Sockets.TcpClient]::new()
        try {
            $client.Connect('127.0.0.1',$port)
            $stream = $client.GetStream()
            $stream.ReadTimeout = 1200
            $reader = [IO.StreamReader]::new($stream)
            try { $done = $reader.ReadToEnd() -ceq $marker } finally { $reader.Dispose() }
        } catch { Start-Sleep -Milliseconds 250 } finally { $client.Dispose() }
    }
    if (!$done) { throw 'Native Windows could not reach the WSL listener over loopback' }
    if (!$sidecar.WaitForExit(2000) -or $sidecar.ExitCode -ne 0) { throw 'One-shot loopback listener did not exit cleanly' }
    Write-Host 'PASS Windows-to-WSL loopback and bounded Linux prerequisites. No Meter or OAuth proof from this preflight.'
} finally {
    if (!$sidecar.HasExited) { $sidecar.Kill($true) }
    $sidecar.Dispose()
}
