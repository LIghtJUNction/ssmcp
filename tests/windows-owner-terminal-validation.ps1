# Run in a disposable Windows desktop/hosted guest only. No relay, credentials,
# installation, or changes to the running host are needed by these tests.
[CmdletBinding()]
param([switch]$RequireStandardInteractive)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Invoke-Cargo {
    & cargo @args
    if ($LASTEXITCODE -ne 0) { throw "Cargo exited with code $LASTEXITCODE." }
}

Invoke-Cargo build --locked --bin ssmcp
$binary = Join-Path (Resolve-Path ./target/debug).Path 'ssmcp.exe'
$sha = Get-FileHash $binary -Algorithm SHA256
Write-Host "Windows native build SHA-256: $($sha.Hash.ToLowerInvariant())"

# Exercise policy tests separately so their pass cannot be mistaken for
# execution of native CMD/PowerShell on a hosted administrator token.
Invoke-Cargo test --locked --lib owner_terminal
Invoke-Cargo test --locked --lib rejects_elevated_system_and_uiaccess_tokens
Invoke-Cargo test --locked --lib forbids_alternate_launch_forms

Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class SsmcpNativeSmokeToken {
    [DllImport("kernel32.dll")]
    private static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll", SetLastError=true)]
    private static extern bool CloseHandle(IntPtr handle);
    [DllImport("advapi32.dll", SetLastError=true)]
    private static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError=true)]
    private static extern bool GetTokenInformation(IntPtr token, int kind, IntPtr output, uint capacity, out uint written);
    [DllImport("advapi32.dll")]
    private static extern bool IsValidSid(IntPtr sid);
    [DllImport("advapi32.dll")]
    private static extern IntPtr GetSidSubAuthorityCount(IntPtr sid);
    [DllImport("advapi32.dll")]
    private static extern IntPtr GetSidSubAuthority(IntPtr sid, uint index);

    private static uint ReadFlag(IntPtr token, int kind) {
        IntPtr output = Marshal.AllocHGlobal(4);
        try {
            uint written;
            if (!GetTokenInformation(token, kind, output, 4, out written) || written != 4)
                throw new Win32Exception(Marshal.GetLastWin32Error());
            return unchecked((uint)Marshal.ReadInt32(output));
        } finally { Marshal.FreeHGlobal(output); }
    }

    public static uint[] Read() {
        IntPtr token;
        if (!OpenProcessToken(GetCurrentProcess(), 8, out token))
            throw new Win32Exception(Marshal.GetLastWin32Error());
        try {
            uint bytes;
            GetTokenInformation(token, 25, IntPtr.Zero, 0, out bytes);
            if (bytes < IntPtr.Size || bytes > 4096)
                throw new InvalidOperationException("Invalid integrity token metadata.");
            IntPtr buffer = Marshal.AllocHGlobal((int)bytes);
            try {
                uint actual;
                if (!GetTokenInformation(token, 25, buffer, bytes, out actual))
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                IntPtr sid = Marshal.ReadIntPtr(buffer);
                if (sid == IntPtr.Zero || !IsValidSid(sid) || Marshal.ReadByte(GetSidSubAuthorityCount(sid)) != 1)
                    throw new InvalidOperationException("Invalid integrity SID.");
                uint integrity = unchecked((uint)Marshal.ReadInt32(GetSidSubAuthority(sid, 0)));
                return new uint[] {ReadFlag(token, 20), ReadFlag(token, 12), ReadFlag(token, 26), integrity};
            } finally { Marshal.FreeHGlobal(buffer); }
        } finally { CloseHandle(token); }
    }
}
'@

$flags = [SsmcpNativeSmokeToken]::Read()
$standardInteractive = $flags[0] -eq 0 -and $flags[1] -ne 0 -and $flags[2] -eq 0 -and $flags[3] -eq 8192
Write-Host ("Windows token: elevated={0}, session={1}, UIAccess={2}, integrity={3}" -f $flags[0], $flags[1], $flags[2], $flags[3])
$raw = & $binary --windows-shells-capabilities
if ($LASTEXITCODE -ne 0) { throw 'CLI capability probe failed.' }
$probe = $raw | ConvertFrom-Json -AsHashtable
if ($probe.Count -ne 2 -or $probe.cmd -isnot [bool] -or $probe.powershell -isnot [bool]) {
    throw 'CLI capability probe schema mismatch.'
}

if ($standardInteractive) {
    if (!$probe.cmd -or !$probe.powershell) { throw 'Required shell unavailable in confirmed standard interactive Windows.' }
    $env:SSMCP_REQUIRE_WINDOWS_SHELL_SMOKE = '1'
    try {
        Invoke-Cargo test --locked --lib actual_windows_shell_respects_the_interactive_token -- --nocapture
        Invoke-Cargo test --locked --lib actual_windows_shell_deadline_ends_a_sleep -- --nocapture
        Invoke-Cargo test --locked --lib candidate_mount_denies_direct_native_reads_and_legacy_exec -- --nocapture
    } finally { Remove-Item Env:SSMCP_REQUIRE_WINDOWS_SHELL_SMOKE -ErrorAction SilentlyContinue }
    $result = 'Native standard-interactive CMD/PowerShell smoke: PASSED.'
} else {
    if ($probe.cmd -or $probe.powershell) { throw 'Restricted Windows token advertised execution.' }
    $result = 'Native standard-interactive CMD/PowerShell smoke: NOT RUN. Restricted-token refusal: PASSED.'
}

Write-Host $result
if ($env:GITHUB_STEP_SUMMARY) {
    Add-Content -Path $env:GITHUB_STEP_SUMMARY -Value @("# Windows owner terminal", $result, "Binary SHA-256: $($sha.Hash.ToLowerInvariant())")
}
if ($RequireStandardInteractive -and !$standardInteractive) {
    throw 'Required native smoke was not run. Run from a clean Windows VM signed in locally as a standard non-admin user.'
}
