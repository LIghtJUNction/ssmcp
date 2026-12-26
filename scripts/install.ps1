# Install the native Windows client from a verified GitHub Release archive.
# Supports interactive first-time setup (relay server, Windows shell publishing, usage guide)
# while staying fully non-interactive in CI or with -NoInit / -NonInteractive.
[CmdletBinding()]
param(
    [string]$Version = $env:SSMCP_VERSION,
    [string]$InstallDir = $env:SSMCP_INSTALL_DIR,
    [switch]$NoModifyPath,
    [ValidateSet('ssmcp', 'ssmcpd')][string]$Component = 'ssmcp',
    [switch]$NoInit,
    [switch]$NonInteractive,
    [string]$Lang = $env:SSMCP_LANG
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw 'Use install.sh on Linux and macOS.'
}
if (-not $Version) { $Version = 'latest' }
if ($Version -ne 'latest') {
    if ($Version -notmatch '^v?(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {
        throw 'Version must be vMAJOR.MINOR.PATCH.'
    }
    $Version = 'v' + $Version.TrimStart('v')
}
if (-not $InstallDir) {
    $InstallDir = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'ssmcp\bin'
}
$InstallDir = [IO.Path]::GetFullPath($InstallDir)
try {
    $architecture = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
} catch {
    $architecture = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
}
$target = switch ($architecture.ToLowerInvariant()) {
    'x64' { 'x86_64-pc-windows-msvc' }
    'amd64' { 'x86_64-pc-windows-msvc' }
    'arm64' { 'aarch64-pc-windows-msvc' }
    default { throw "Unsupported Windows architecture: $architecture" }
}
$archive = "ssmcp-$target.zip"
$releaseUrl = 'https://github.com/LIghtJUNction/ssmcp/releases'
if ($Version -eq 'latest') { $releaseUrl += '/latest/download' } else { $releaseUrl += "/download/$Version" }
$workDir = Join-Path ([IO.Path]::GetTempPath()) ('ssmcp-install-' + [Guid]::NewGuid().ToString('N'))

$isZh = $false
if ($Lang) {
    $isZh = $Lang.ToLowerInvariant().StartsWith('zh')
} else {
    try {
        $isZh = [Globalization.CultureInfo]::CurrentUICulture.Name.ToLowerInvariant().StartsWith('zh')
    } catch { $isZh = $false }
}

function Wait-DownloadTask {
    param([Threading.Tasks.Task]$Task, [Diagnostics.Stopwatch]$Clock, [int]$PhaseMs, [int]$TotalMs, [string]$Phase)
    $remaining = [Math]::Min([long]$PhaseMs, [long]$TotalMs - $Clock.ElapsedMilliseconds)
    if ($remaining -le 0 -or -not $Task.Wait([int]$remaining)) { throw "Download $Phase deadline exceeded." }
}
function Receive-BoundedStream {
    param(
        [IO.Stream]$InputStream, [string]$OutFile, [long]$MaxBytes,
        [Diagnostics.Stopwatch]$Clock, [Threading.CancellationToken]$Token,
        [int]$TotalMs = 180000, [int]$IdleMs = 10000,
        [int]$RateWindowMs = 8000, [long]$MinimumRate = 65536
    )
    if ($MaxBytes -le 0) { throw 'Download size limit must be positive.' }
    $output = [IO.File]::Open($OutFile, [IO.FileMode]::Create, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        $buffer = New-Object byte[] 65536
        [long]$received = 0
        [long]$windowBytes = 0
        $rateClock = [Diagnostics.Stopwatch]::StartNew()
        while ($true) {
            $count = [int][Math]::Min([long]$buffer.Length, $MaxBytes - $received + 1)
            $read = $InputStream.ReadAsync($buffer, 0, $count, $Token)
            Wait-DownloadTask $read $Clock $IdleMs $TotalMs 'body/idle'
            $length = $read.Result
            if ($length -eq 0) { break }
            if ($received + $length -gt $MaxBytes) { throw 'Download exceeds its size limit.' }
            $output.Write($buffer, 0, $length)
            $received += $length
            $windowBytes += $length
            if ($rateClock.ElapsedMilliseconds -ge $RateWindowMs) {
                if ($windowBytes * 1000 -lt $MinimumRate * $rateClock.ElapsedMilliseconds) {
                    throw 'Download stayed below the minimum transfer rate.'
                }
                $windowBytes = 0
                $rateClock.Restart()
            }
        }
    } finally { $output.Dispose() }
}
function Invoke-BoundedDownload {
    param([string]$Url, [string]$OutFile, [long]$MaxBytes)
    Add-Type -AssemblyName System.Net.Http
    $handler = New-Object Net.Http.HttpClientHandler
    $handler.AllowAutoRedirect = $false
    $handler.UseCookies = $false
    $handler.UseDefaultCredentials = $false
    $client = [Net.Http.HttpClient]::new($handler)
    $client.Timeout = [Threading.Timeout]::InfiniteTimeSpan
    $client.DefaultRequestHeaders.UserAgent.ParseAdd('ssmcp-installer')
    $cancellation = New-Object Threading.CancellationTokenSource
    $cancellation.CancelAfter(180000)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $response = $null
    $request = $null
    $stream = $null
    try {
        $uri = [Uri]$Url
        for ($redirects = 0; ; $redirects++) {
            if ($uri.Scheme -ne 'https' -or $uri.UserInfo) { throw 'Only public HTTPS download sources are accepted.' }
            $request = [Net.Http.HttpRequestMessage]::new([Net.Http.HttpMethod]::Get, $uri)
            $headers = $client.SendAsync($request, [Net.Http.HttpCompletionOption]::ResponseHeadersRead, $cancellation.Token)
            Wait-DownloadTask $headers $clock 8000 180000 'connection/headers'
            $response = $headers.Result
            if ([int]$response.StatusCode -in @(301, 302, 303, 307, 308)) {
                if ($redirects -ge 5 -or -not $response.Headers.Location) { throw 'Download redirect limit exceeded or Location is missing.' }
                $uri = [Uri]::new($uri, $response.Headers.Location)
                $response.Dispose()
                $response = $null
                $request.Dispose()
                $request = $null
                continue
            }
            $null = $response.EnsureSuccessStatusCode()
            $size = $response.Content.Headers.ContentLength
            if ($null -ne $size -and $size -gt $MaxBytes) { throw 'Download exceeds its declared size limit.' }
            $open = $response.Content.ReadAsStreamAsync()
            Wait-DownloadTask $open $clock 10000 180000 'first-byte'
            $stream = $open.Result
            Receive-BoundedStream $stream $OutFile $MaxBytes $clock $cancellation.Token
            return
        }
    } finally {
        $cancellation.Cancel()
        if ($stream) { $stream.Dispose() }
        if ($response) { $response.Dispose() }
        if ($request) { $request.Dispose() }
        $client.Dispose()
        $handler.Dispose()
        $cancellation.Dispose()
    }
}
function Expand-VerifiedRelease {
    param([string]$Archive, [string]$Destination, [string]$Executable = 'ssmcp.exe')
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    Add-Type -AssemblyName System.IO.Compression
    if (-not [IO.Compression.ZipArchiveEntry].GetProperty('ExternalAttributes')) { throw 'Verified ZIP extraction requires .NET Framework 4.7.2 or later. Update Windows/.NET, or use PowerShell 7.' }
    $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        if ($zip.Entries.Count -gt 64) { throw 'Release archive contains too many entries.' }
        $entries = @($zip.Entries | Where-Object { $_.FullName -ceq $Executable })
        if ($entries.Count -ne 1) { throw 'Release archive must contain exactly one root executable.' }
        $entry = $entries[0]
        if ((($entry.ExternalAttributes -shr 16) -band 61440) -eq 40960 -or ($entry.ExternalAttributes -band 1024) -ne 0) { throw 'Archive links are not accepted.' }
        if ($entry.Length -le 0 -or $entry.Length -gt 268435456) { throw 'Release executable exceeds its expanded size limit.' }
        [IO.Directory]::CreateDirectory($Destination) | Out-Null
        $source = $entry.Open()
        $destinationPath = Join-Path $Destination $Executable
        $output = [IO.File]::Open($destinationPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        try {
            $buffer = New-Object byte[] 65536
            [long]$written = 0
            while (($count = $source.Read($buffer, 0, $buffer.Length)) -gt 0) {
                $written += $count
                if ($written -gt $entry.Length -or $written -gt 268435456) { throw 'Release executable exceeds its expanded size limit.' }
                $output.Write($buffer, 0, $count)
            }
            if ($written -ne $entry.Length) { throw 'Release executable is truncated.' }
        } finally {
            $output.Dispose()
            $source.Dispose()
        }
    } finally { $zip.Dispose() }
}

function Remove-RetiredClients {
    param([string]$Directory, [string]$Backup)
    try {
        foreach ($file in (Get-ChildItem -LiteralPath $Directory -Filter '.ssmcp-previous-*.retired-*' -File -Force)) {
            if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
            if ($file.Name -cnotmatch '^\.ssmcp-previous-[a-f0-9]{32}\.exe\.retired-([A-F0-9]{64})$') { continue }
            try {
                if ((Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash -ceq $Matches[1]) {
                    Remove-Item -LiteralPath $file.FullName
                }
            } catch { continue }
        }
    } catch { Write-Verbose "Cannot list retired clients in $Directory." }
    if (-not $Backup) { return }
    try { Remove-Item -LiteralPath $Backup -Force } catch {
        try {
            $hash = (Get-FileHash -LiteralPath $Backup -Algorithm SHA256).Hash
            [IO.File]::Move($Backup, "$Backup.retired-$hash")
        } catch {
            Write-Host "Previous binary retained at $Backup; remove it after the running client exits."
        }
    }
}

function ConvertTo-TomlString {
    param([string]$Value)
    return $Value.Replace('\', '\\').Replace('"', '\"')
}

function Read-YesNo {
    param([string]$Prompt, [bool]$DefaultYes)
    $ans = (Read-Host $Prompt).Trim()
    if (-not $ans) { return $DefaultYes }
    if ($ans -match '^(y|yes)$') { return $true }
    if ($ans -match '^(n|no)$') { return $false }
    return $DefaultYes
}

function Find-WindowsShells {
    $found = @()
    $sysRoot = if ($env:SystemRoot) { $env:SystemRoot } else { 'C:\Windows' }
    $progFiles = if ($env:ProgramFiles) { $env:ProgramFiles } else { 'C:\Program Files' }
    $candidates = @(
        @{ Mount = '/pwsh'; Paths = @((Join-Path $progFiles 'PowerShell\7\pwsh.exe')) },
        @{ Mount = '/powershell'; Paths = @((Join-Path $sysRoot 'System32\WindowsPowerShell\v1.0\powershell.exe')) },
        @{ Mount = '/cmd'; Paths = @((Join-Path $sysRoot 'System32\cmd.exe')) },
        @{ Mount = '/bash'; Paths = @((Join-Path $progFiles 'Git\bin\bash.exe'), (Join-Path $progFiles 'Git\usr\bin\bash.exe')) }
    )
    foreach ($item in $candidates) {
        foreach ($p in $item.Paths) {
            if (Test-Path -LiteralPath $p -PathType Leaf) {
                $found += [pscustomobject]@{ Mount = $item.Mount; Path = $p }
                break
            }
        }
    }
    return $found
}

function Invoke-InteractiveSetup {
    param([string]$InstalledExe, [string]$ReportedVersion, [bool]$Zh)
    $configFile = (& $InstalledExe config path 2>$null | Out-String).Trim()
    if (-not $configFile) {
        $configFile = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'ssmcp\config.toml'
    }

    Write-Host ''
    Write-Host '============================================================'
    if ($Zh) {
        Write-Host "  SSMCP 首次安装向导 ($ReportedVersion · Windows/$architecture)"
    } else {
        Write-Host "  SSMCP First-Time Setup ($ReportedVersion · Windows/$architecture)"
    }
    Write-Host '============================================================'

    if (Test-Path -LiteralPath $configFile -PathType Leaf) {
        if ($Zh) {
            Write-Host "检测到已有配置文件: $configFile"
            if (-not (Read-YesNo '是否重新初始化并覆盖现有配置（原文件将自动备份为 .bak）？[y/N]' $false)) { return '' }
        } else {
            Write-Host "Existing configuration found: $configFile"
            if (-not (Read-YesNo 'Re-initialize and overwrite it (a .bak backup will be saved)? [y/N]' $false)) { return '' }
        }
    } else {
        $q = if ($Zh) { '是否现在进行首次交互式初始化配置（中继地址 / 本机 Shell 发布）？[Y/n]' } else { 'Run interactive first-time setup now (relay / local shell publishing)? [Y/n]' }
        if (-not (Read-YesNo $q $true)) { return '' }
    }

    Write-Host ''
    if ($Zh) {
        Write-Host '[1/3] 中继服务器地址'
        Write-Host '  用户名现为可选项，仅需输入服务器域名（例如 ssmcp.lmm.best）。'
        Write-Host '  仅当同一服务器需同时登录多个账号时才填 user@server。'
        $relay = (Read-Host '  中继地址 [默认 ssmcp.lmm.best，输入 skip 跳过]').Trim()
    } else {
        Write-Host '[1/3] Relay server address'
        Write-Host '  Username is optional — enter the relay host (e.g. ssmcp.lmm.best).'
        Write-Host '  Only use user@server when signing into multiple accounts on the same relay.'
        $relay = (Read-Host '  Relay address [default: ssmcp.lmm.best, type "skip" to skip]').Trim()
    }
    if ($relay -match '^(skip)$') { return '' }
    if (-not $relay) { $relay = 'ssmcp.lmm.best' }
    $relay = $relay -replace '^https?://', '' -replace '/.*$', ''
    if (-not $relay) { return '' }

    Write-Host ''
    $shells = @(Find-WindowsShells)
    $publishShells = $false
    if ($Zh) {
        Write-Host '[2/3] 是否发布本机 Shell 程序'
        if ($shells.Count -gt 0) {
            Write-Host '  自动检测到本机可用 Shell:'
            foreach ($s in $shells) { Write-Host "    $($s.Mount) -> $($s.Path)" }
        }
        $publishShells = Read-YesNo '  是否将以上 Shell 挂载并发布到中继（便于远程终端 / AI 执行命令）？[Y/n]' $true
    } else {
        Write-Host '[2/3] Publish local shell(s)'
        if ($shells.Count -gt 0) {
            Write-Host '  Detected local shells:'
            foreach ($s in $shells) { Write-Host "    $($s.Mount) -> $($s.Path)" }
        }
        $publishShells = Read-YesNo '  Publish these local shells to the relay (mode 0100)? [Y/n]' $true
    }

    Write-Host ''
    if ($Zh) {
        Write-Host '[3/3] 本机 mcpfs 挂载说明：FUSE mcpfs 目录挂载目前仅支持 Linux；Windows 可直接使用远程 MCP、ssmcp shell 与一行救援模式。'
    } else {
        Write-Host '[3/3] Local mcpfs mount: FUSE mcpfs is Linux-only; Windows uses remote MCP, ssmcp shell, and rescue mode natively.'
    }

    $cfgDir = Split-Path -Parent $configFile
    [IO.Directory]::CreateDirectory($cfgDir) | Out-Null
    if (Test-Path -LiteralPath $configFile -PathType Leaf) {
        Copy-Item -LiteralPath $configFile -Destination "$configFile.bak" -Force
    }
    $escRelay = ConvertTo-TomlString $relay
    $lines = [Collections.Generic.List[string]]::new()
    $lines.Add('# Generated by ssmcp Windows installer')
    $lines.Add("[hosts.`"$escRelay`"]")
    $lines.Add('prefix = "${HOSTNAME}"')
    $lines.Add('')
    $lines.Add("[hosts.`"$escRelay`".mounts]")
    if ($publishShells -and $shells.Count -gt 0) {
        foreach ($s in $shells) {
            $escPath = ConvertTo-TomlString $s.Path
            $lines.Add("`"$($s.Mount)`" = { source = `"$escPath`", mode = `"0100`" }")
        }
    } else {
        $lines.Add('# Add local folders or tools anytime with:')
        $lines.Add('#   ssmcp mount add /notes C:\Users\You\notes --mode 0500')
    }
    $lines.Add('')
    $lines.Add('[background]')
    $lines.Add("target = `"$escRelay`"")

    $tmpCfg = Join-Path $cfgDir ('.config.toml.' + [Guid]::NewGuid().ToString('N'))
    [IO.File]::WriteAllText($tmpCfg, ($lines -join "`r`n") + "`r`n", (New-Object Text.UTF8Encoding $false))
    Move-Item -LiteralPath $tmpCfg -Destination $configFile -Force

    & $InstalledExe -F $configFile --check-config *> $null
    if ($LASTEXITCODE -eq 0) {
        if ($Zh) { Write-Host "`n已写入并通过校验: $configFile" } else { Write-Host "`nConfiguration saved and verified: $configFile" }
    } else {
        if ($Zh) { Write-Host "`n配置已写入 $configFile，请运行 ssmcp --check-config 查看详情。" } else { Write-Host "`nConfiguration written to $configFile; verify with: ssmcp --check-config" }
    }
    return $relay
}

$pending = $null
$backup = $null
$executable = "$Component.exe"
$installed = Join-Path $InstallDir $executable
try {
    [IO.Directory]::CreateDirectory($workDir) | Out-Null
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    Write-Host "Downloading trusted checksums for $target..."
    Invoke-BoundedDownload "$releaseUrl/SHA256SUMS" (Join-Path $workDir 'SHA256SUMS') 262144
    $pattern = '^([0-9a-fA-F]{64})  ' + [regex]::Escape($archive) + '$'
    $entries = @(Get-Content -LiteralPath (Join-Path $workDir 'SHA256SUMS') | Where-Object { $_ -match $pattern })
    if ($entries.Count -ne 1) { throw 'Release checksum entry is missing or duplicated.' }
    $expected = [regex]::Match($entries[0], $pattern).Groups[1].Value
    $archivePath = Join-Path $workDir $archive
    $verified = $false
    $lastFailure = ''
    $sources = @("$releaseUrl/$archive", "https://ghfast.top/$releaseUrl/$archive", "https://gh-proxy.com/$releaseUrl/$archive")
    foreach ($source in $sources) {
        Write-Host "Downloading public archive: $source"
        try {
            Invoke-BoundedDownload $source $archivePath 134217728
            $actual = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash
            if ($actual -ne $expected) { throw 'Checksum mismatch; rejecting this download source.' }
            $verified = $true
            break
        } catch {
            $lastFailure = $_.Exception.Message
            Write-Host "$lastFailure Trying the next source."
        }
    }
    if (-not $verified) { throw "All public download routes failed verification; existing installation was preserved. $lastFailure" }
    Expand-VerifiedRelease (Join-Path $workDir $archive) (Join-Path $workDir 'unpacked') $executable
    $binary = Join-Path (Join-Path $workDir 'unpacked') $executable
    if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) { throw "Release archive is missing $executable." }
    $reported = (& $binary --version | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $reported -notmatch ('^' + $Component + ' [0-9]+\.[0-9]+\.[0-9]+$')) {
        throw 'Downloaded executable cannot run on this system.'
    }
    if ($Version -ne 'latest' -and $reported -ne ($Component + ' ' + $Version.TrimStart('v'))) {
        throw 'Executable version differs from the requested release.'
    }
    [IO.Directory]::CreateDirectory($InstallDir) | Out-Null
    $pending = Join-Path $InstallDir ('.ssmcp-' + [Guid]::NewGuid().ToString('N') + '.exe')
    Copy-Item -LiteralPath $binary -Destination $pending
    if (Test-Path -LiteralPath $installed) {
        if (-not (Test-Path -LiteralPath $installed -PathType Leaf)) { throw 'Installation path is a directory.' }
        $backup = Join-Path $InstallDir ('.ssmcp-previous-' + [Guid]::NewGuid().ToString('N') + '.exe')
        Move-Item -LiteralPath $installed -Destination $backup
    }
    try {
        Move-Item -LiteralPath $pending -Destination $installed
        $pending = $null
    } catch {
        if ($backup -and -not (Test-Path -LiteralPath $installed)) {
            Move-Item -LiteralPath $backup -Destination $installed
            $backup = $null
        }
        throw
    }
    Remove-RetiredClients $InstallDir $backup
    if (-not $NoModifyPath) {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        if ($InstallDir -notin @($userPath -split ';')) {
            [Environment]::SetEnvironmentVariable('Path', ($InstallDir + ';' + $userPath).TrimEnd(';'), 'User')
        }
        if ($InstallDir -notin @($env:Path -split ';')) { $env:Path = "$InstallDir;$env:Path" }
    }
    Write-Host "Installed $reported -> $installed"
    if ($Component -eq 'ssmcp') {
        $configuredRelay = ''
        $canPrompt = (-not $NoInit) -and (-not $NonInteractive) -and ($env:SSMCP_NON_INTERACTIVE -ne '1') -and (-not $env:CI)
        if ($canPrompt) {
            try {
                if ([Environment]::UserInteractive -and -not [Console]::IsInputRedirected) {
                    $configuredRelay = Invoke-InteractiveSetup $installed $reported $isZh
                }
            } catch {
                # Non-interactive host; continue cleanly to usage guide.
            }
        }
        $relayExample = if ($configuredRelay) { $configuredRelay } else { 'ssmcp.lmm.best' }
        Write-Host ''
        Write-Host '============================================================'
        if ($isZh) {
            Write-Host "  SSMCP 安装完成 — 快速上手指南 (Windows/$architecture)"
            Write-Host '============================================================'
            Write-Host '1. 一行前台救援模式（零配置、自动挂载本机 Shell、终端显示二维码）：'
            Write-Host "   ssmcp rescue $relayExample"
            Write-Host '2. 使用当前配置登录并前台启动发布：'
            Write-Host "   ssmcp $relayExample"
            Write-Host '3. 后台常驻运行：'
            Write-Host '   ssmcp --background'
            Write-Host '4. 常用管理命令：'
            Write-Host '   ssmcp mount list          # 查看挂载列表'
            Write-Host '   ssmcp doctor              # 检查环境与连通性'
            Write-Host '   ssmcp update              # 一键检查并升级版本'
        } else {
            Write-Host "  SSMCP Installed — Quickstart (Windows/$architecture)"
            Write-Host '============================================================'
            Write-Host '1. One-line foreground rescue mode (zero config, auto-mounts shells, terminal QR):'
            Write-Host "   ssmcp rescue $relayExample"
            Write-Host '2. Sign in and publish using your config (username is optional):'
            Write-Host "   ssmcp $relayExample"
            Write-Host '3. Run in the background:'
            Write-Host '   ssmcp --background'
            Write-Host '4. Useful commands:'
            Write-Host '   ssmcp mount list          # list mounts'
            Write-Host '   ssmcp doctor              # check environment & connectivity'
            Write-Host '   ssmcp update              # upgrade to latest release'
        }
        Write-Host '============================================================'
    }
} finally {
    if ($pending -and (Test-Path -LiteralPath $pending)) { Remove-Item -LiteralPath $pending -Force }
    if (Test-Path -LiteralPath $workDir) { Remove-Item -LiteralPath $workDir -Recurse -Force }
}
