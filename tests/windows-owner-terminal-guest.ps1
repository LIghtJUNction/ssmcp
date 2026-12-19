[CmdletBinding()]
param([Parameter(Mandatory)][string]$ExpectedSid)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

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


$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
if ($identity.User.Value -cne $ExpectedSid) { throw 'The process is not running as the exact ephemeral test account.' }
$principal = [Security.Principal.WindowsPrincipal]::new($identity)
if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'The ephemeral test process must not have Administrators membership.'
}
$flags = [SsmcpNativeSmokeToken]::Read()
Write-Host ("Secondary standard token: elevated={0}, session={1}, UIAccess={2}, integrity={3}" -f $flags[0], $flags[1], $flags[2], $flags[3])
if ($flags[0] -ne 0 -or $flags[1] -eq 0 -or $flags[2] -ne 0 -or $flags[3] -ne 8192) {
    throw 'Secondary logon did not create an interactive, non-elevated medium-integrity token.'
}
$result = (& "$PSScriptRoot/ssmcp.exe" --windows-shells-capabilities) | ConvertFrom-Json -AsHashtable
if ($LASTEXITCODE -ne 0 -or $result.Count -ne 2 -or $result.cmd -cne $true -or $result.powershell -cne $true) {
    throw 'Required shell unavailable in confirmed standard interactive Windows.'
}
$env:SSMCP_REQUIRE_WINDOWS_SHELL_SMOKE = '1'
foreach ($test in @(
        'actual_windows_shell_respects_the_interactive_token',
        'actual_windows_shell_deadline_ends_a_sleep',
        'candidate_mount_denies_direct_native_reads_and_legacy_exec'
    )) {
    $output = & "$PSScriptRoot/native-tests.exe" --exact "client::windows_shells::implementation::tests::$test" --nocapture
    if ($LASTEXITCODE -ne 0 -or ($output -join "`n") -notmatch '1 passed; 0 failed; 0 ignored') {
        throw "Standard-interactive runtime test did not pass: $test"
    }
    $output | Where-Object { $_ -match "^(Cmd|PowerShell): verified exact smoke stdout in [0-9]+ ms$" } | ForEach-Object { Write-Host $_ }
    Write-Host "$test : PASSED (exactly 1 test)"
}
Write-Host 'Real standard-interactive CMD/PowerShell smoke: PASSED.'
