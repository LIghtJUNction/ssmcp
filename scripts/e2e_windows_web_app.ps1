[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$EvidenceDirectory,
    [Parameter(Mandatory)][string]$SourceCommit
)
$ErrorActionPreference = 'Stop'
$binaryPath = (Resolve-Path -LiteralPath $Binary).Path
$core = Join-Path (Split-Path $binaryPath) 'ssmcp.exe'
$fixture = Join-Path ([IO.Path]::GetTempPath()) ("ssmcp-web-app-" + [guid]::NewGuid().ToString('N'))
$evidence = New-Item -ItemType Directory -Force -Path $EvidenceDirectory
$owned = [Collections.Generic.List[Diagnostics.Process]]::new()
$relay = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$report = [ordered]@{ source_commit = $SourceCommit; status = 'failed'; windows = @() }
$connectionForms = @(
    @{ language = 'en'; username = 'Username'; relay = 'Relay address'; connect = 'Connect' }
    @{ language = 'zh'; username = '用户名'; relay = '服务器地址'; connect = '连接' }
)

function Open-Workbench([bool]$fromCli) {
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = if ($fromCli) { $core } else { $binaryPath }
    $info.UseShellExecute = $false
    if ($fromCli) { $info.ArgumentList.Add('gui') }
    $info.WorkingDirectory = $fixture
    foreach ($name in @('HOME','USERPROFILE','APPDATA','LOCALAPPDATA')) {
        $info.Environment[$name] = Join-Path $fixture 'home'
    }
    $info.Environment['SSMCP_SESSION_HOME'] = Join-Path $fixture 'sessions'
    $info.Environment['SSMCP_AUTH_HOME'] = Join-Path $fixture 'auth'
    $start = [Diagnostics.Process]::Start($info)
    $owned.Add($start)
    return $start
}

function Find-Form($owner, $previous) {
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    while ($deadline.Elapsed.TotalSeconds -lt 45) {
        if ($owner.HasExited) { throw 'Desktop launcher exited before rendering its form.' }
        $browsers = @(Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" |
            Where-Object {
                $_.CommandLine -like "*$fixture*" -and $_.CommandLine -match '--app=' -and
                $_.CommandLine -notmatch '--type=' -and $_.ProcessId -ne $previous
            })
        foreach ($row in $browsers) {
            if ($row.CommandLine -match '#[a-f0-9]{64}') { throw 'Pairing credential appeared in browser argv.' }
            $browser = Get-Process -Id $row.ProcessId -ErrorAction SilentlyContinue
            if (!$browser) { continue }
            $handle = $browser.MainWindowHandle
            if ($handle -eq [IntPtr]::Zero) { continue }
            $root = [Windows.Automation.AutomationElement]::FromHandle($handle)
            $desc = [Windows.Automation.TreeScope]::Descendants
            $edits = $root.FindAll($desc, [Windows.Automation.PropertyCondition]::new(
                [Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::Edit))
            $labels = @($edits | ForEach-Object { $_.Current.Name })
            $buttons = $root.FindAll($desc, [Windows.Automation.PropertyCondition]::new(
                [Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::Button))
            $buttonLabels = @($buttons | ForEach-Object { $_.Current.Name })
            $form = $connectionForms | Where-Object {
                $_.username -in $labels -and $_.relay -in $labels -and $_.connect -in $buttonLabels
            } | Select-Object -First 1
            if (!$form) { continue }
            $gateway = Get-CimInstance Win32_Process -Filter "ProcessId=$($row.ParentProcessId)"
            if (!$gateway -or $gateway.ExecutablePath -ine $core) { throw 'Web window did not originate from the packaged sibling core.' }
            return @{ browser = $browser; handle = $handle; gateway = Get-Process -Id $gateway.ProcessId; form = $form }
        }
        Start-Sleep -Milliseconds 250
    }
    throw 'The actual system Edge window did not render the connection form in a supported language.'
}

function Control($window, $kind, [string]$name) {
    $root = [Windows.Automation.AutomationElement]::FromHandle($window.handle)
    $condition = [Windows.Automation.AndCondition]::new(
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, $kind),
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $name))
    return $root.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
}

function Owned-Core($gateway) {
    return @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($gateway.Id) AND Name='ssmcp.exe'" |
        Where-Object { $_.ExecutablePath -ieq $core -and $_.CommandLine -match '__frontend-run' })
}

function Confirm-Account($window) {
    $root = [Windows.Automation.AutomationElement]::FromHandle($window.handle)
    $checks = $root.FindAll([Windows.Automation.TreeScope]::Descendants,
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::CheckBox))
    if ($checks.Count -lt 2) { throw 'The account and control confirmations are missing.' }
    foreach ($index in @(0, 1)) {
        $toggle = $checks[$index].GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
        if ($toggle.Current.ToggleState -ne [Windows.Automation.ToggleState]::On) { $toggle.Toggle() }
    }
}

function Initialize-FixtureAccount([string]$origin) {
    $auth = New-Item -ItemType Directory -Path "$fixture/auth"
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetSecurityDescriptorSddlForm("O:${sid}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;${sid})")
    Set-Acl -LiteralPath $auth.FullName -AclObject $acl
    $hash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData(
        [Text.Encoding]::UTF8.GetBytes("$origin`ndesktop-test"))).ToLowerInvariant()
    $credential = @{ direct = @{ token = 'cd_' + ('d' * 64); subject = '42'; expires_at = 4102444800 }; invited = $null }
    $credential | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $auth.FullName "managed-$hash.json") -Encoding utf8NoBOM
}

function Submit-Loopback($window, [string]$origin) {
    $edit = [Windows.Automation.ControlType]::Edit
    $button = [Windows.Automation.ControlType]::Button
    $value = [Windows.Automation.ValuePattern]::Pattern
    $invoke = [Windows.Automation.InvokePattern]::Pattern
    (Control $window $edit $window.form.username).GetCurrentPattern($value).SetValue('desktop-test')
    $address = (Control $window $edit $window.form.relay).GetCurrentPattern($value)
    if ($address.Current.Value -cne 'ssmcp.lmm.best') { throw 'Unexpected default relay.' }
    Confirm-Account $window
    (Control $window $button $window.form.connect).GetCurrentPattern($invoke).Invoke()
    $wait = [Diagnostics.Stopwatch]::StartNew()
    do {
        $root = [Windows.Automation.AutomationElement]::FromHandle($window.handle)
        $checks = $root.FindAll([Windows.Automation.TreeScope]::Descendants,
            [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::CheckBox))
        if ($checks.Count -ge 4) { break }
        Start-Sleep -Milliseconds 150
    } until ($wait.Elapsed.TotalSeconds -ge 8)
    if ($checks.Count -lt 4 -or @(Owned-Core $window.gateway).Count) {
        throw 'Hosted connection did not require terms and privacy consent before core launch.'
    }
    $address.SetValue($origin)
    Confirm-Account $window
    (Control $window $button $window.form.connect).GetCurrentPattern($invoke).Invoke()
    $wait.Restart()
    do {
        $starts = @(Owned-Core $window.gateway)
        if ($starts.Count) { break }
        Start-Sleep -Milliseconds 200
    } until ($wait.Elapsed.TotalSeconds -ge 20)
    $authority = ([Uri]$origin).Authority
    if ($starts.Count -ne 1 -or !$starts[0].CommandLine.Contains("desktop-test@$authority")) {
        throw 'The window did not create exactly one core for the selected loopback relay.'
    }
    return Get-Process -Id $starts[0].ProcessId
}

try {
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    New-Item -ItemType Directory -Path "$fixture/home" -Force | Out-Null
    $relay.Start()
    $origin = 'https://127.0.0.1:' + $relay.LocalEndpoint.Port
    Initialize-FixtureAccount $origin
    $first = Open-Workbench $false
    $a = Find-Form $first 0
    $second = Open-Workbench $true
    $b = Find-Form $second $a.browser.Id
    if ($a.gateway.Id -eq $b.gateway.Id) { throw 'Independent windows shared a gateway.' }
    $report.windows = @(
        @{ entry = 'ssmcp-desktop.exe'; browser_pid = $a.browser.Id; gateway_pid = $a.gateway.Id; language = $a.form.language }
        @{ entry = 'ssmcp.exe gui'; browser_pid = $b.browser.Id; gateway_pid = $b.gateway.Id; language = $b.form.language }
    )
    $session = Submit-Loopback $a $origin
    $report.hosted_consent_before_start = $true
    $report.loopback_core_pid = $session.Id
    if (!$a.browser.CloseMainWindow() -or !$first.WaitForExit(12000) -or $first.ExitCode -ne 0) {
        throw 'Closing the first Edge app did not end its launcher cleanly.'
    }
    if (!$session.WaitForExit(8000) -or !$a.gateway.HasExited -or $second.HasExited -or $b.browser.HasExited -or $b.gateway.HasExited) {
        throw 'Window closure did not release exactly its own gateway.'
    }
    if (!$b.browser.CloseMainWindow() -or !$second.WaitForExit(12000) -or $second.ExitCode -ne 0) {
        throw 'Closing the other application did not end its launcher cleanly.'
    }
    $report.status = 'passed'
} catch {
    $report.error = $_.Exception.Message
    throw
} finally {
    $relay.Stop()
    foreach ($process in $owned) {
        if (!$process.HasExited) { $process.Kill($true); [void]$process.WaitForExit(5000) }
        $process.Dispose()
    }
    $report | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 -LiteralPath (Join-Path $evidence.FullName 'result.json')
    # Edge helpers can briefly keep files open after the app windows close.
    # Only stop helpers still using this test's private profiles.
    $helpers = @(Get-CimInstance Win32_Process -Filter "Name='msedge.exe'" |
        Where-Object { $_.CommandLine -like "*$fixture*" })
    foreach ($helper in $helpers) {
        Stop-Process -Id $helper.ProcessId -ErrorAction SilentlyContinue
    }
    $cleanup = [Diagnostics.Stopwatch]::StartNew()
    while (Test-Path $fixture) {
        try {
            Remove-Item -LiteralPath $fixture -Recurse -Force
        } catch {
            if ($cleanup.Elapsed.TotalSeconds -ge 8) { throw }
            Start-Sleep -Milliseconds 250
        }
    }
}
