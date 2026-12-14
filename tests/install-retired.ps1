# Exercise the installer cleanup without a network request or an actual running client.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$scriptPath = Join-Path $PSScriptRoot '../scripts/install.ps1'
$ast = [scriptblock]::Create([IO.File]::ReadAllText($scriptPath)).Ast
$cleanup = $ast.Find({
    param($node)
    $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Remove-RetiredClients'
}, $true)
. ([scriptblock]::Create($cleanup.Extent.Text))

$dir = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString('N'))
[IO.Directory]::CreateDirectory($dir) | Out-Null
try {
    $previous = Join-Path $dir ('.ssmcp-previous-' + [Guid]::NewGuid().ToString('N') + '.exe')
    [IO.File]::WriteAllText($previous, 'old')
    $retired = "$previous.retired-" + (Get-FileHash -LiteralPath $previous -Algorithm SHA256).Hash
    $locked = $true
    function Remove-Item {
        param([string]$LiteralPath, [switch]$Force)
        if ($locked) { throw 'in use' }
        [IO.File]::Delete($LiteralPath)
    }
    Remove-RetiredClients $dir $previous
    Remove-RetiredClients $dir $null
    if (-not [IO.File]::Exists($retired)) { throw 'Locked client lost' }
    [IO.File]::WriteAllText($previous, 'rollback')
    $changed = "$previous.retired-" + ('A' * 64)
    [IO.File]::WriteAllText($changed, 'changed')
    $locked = $false
    Remove-RetiredClients $dir $null
    if ([IO.File]::Exists($retired)) { throw 'Unlocked client left behind' }
    if (-not [IO.File]::Exists($changed) -or -not [IO.File]::Exists($previous)) { throw 'Unexpected deletion' }
    Remove-RetiredClients $dir $previous
    if ([IO.File]::Exists($previous)) { throw 'Ordinary update left a backup' }
} finally {
    [IO.Directory]::Delete($dir, $true)
}
