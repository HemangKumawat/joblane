$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$temporary = Join-Path ([IO.Path]::GetTempPath()) ('joblane-installer-' + [guid]::NewGuid())
$assets = Join-Path $temporary 'assets'
$dest = Join-Path $temporary 'bin with spaces'
[IO.Directory]::CreateDirectory($assets) | Out-Null
[IO.Directory]::CreateDirectory($dest) | Out-Null
$asset = 'joblane-x86_64-pc-windows-msvc.exe'
$source = $env:JOBLANE_BINARY
if (-not $source) { $source = Join-Path $root 'var/target/debug/joblane.exe' }
Copy-Item -LiteralPath $source -Destination (Join-Path $assets $asset)
$manifest = Join-Path $assets ($asset + '.sha256')
$hash = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash
[IO.File]::WriteAllText($manifest, "$hash  $asset`n")
$oldRepo, $oldDir = $env:JOBLANE_REPOSITORY, $env:JOBLANE_INSTALL_DIR
$env:JOBLANE_REPOSITORY = 'synthetic/joblane'
$env:JOBLANE_INSTALL_DIR = $dest
$script:downloadFailure = $false
function Invoke-WebRequest {
    param([switch]$UseBasicParsing, [string]$Uri, [string]$OutFile)
    if ($script:downloadFailure) { throw 'Synthetic network failure' }
    if (-not $Uri.StartsWith('https://github.com/synthetic/joblane/releases/latest/download/')) { throw 'Unexpected URL' }
    Copy-Item -LiteralPath (Join-Path $assets ($Uri.Split('/')[-1])) -Destination $OutFile
}
function Check($condition, $message) { if (-not $condition) { throw $message } }
try {
    $parseErrors = $null
    [System.Management.Automation.Language.Parser]::ParseFile((Join-Path $root 'scripts/install.ps1'), [ref]$null, [ref]$parseErrors) | Out-Null
    Check (-not $parseErrors) ($parseErrors | Out-String)
    & (Join-Path $root 'scripts/install.ps1')
    $binary = Join-Path $dest 'joblane.exe'
    Check ((Get-FileHash -LiteralPath $binary).Hash -eq $hash) 'Installed checksum differs'
    & (Join-Path $root 'scripts/install.ps1')
    Check (@(Get-ChildItem -LiteralPath $dest).Count -eq 1) 'Expected exactly one installed file'
    [IO.File]::WriteAllText($manifest, (('0' * 64) + "  $asset`n"))
    foreach ($failure in 'checksum', 'download', 'repository', 'path') {
        $script:downloadFailure = $failure -eq 'download'
        $env:JOBLANE_REPOSITORY = if ($failure -eq 'repository') { '../private' } else { 'synthetic/joblane' }
        $env:JOBLANE_INSTALL_DIR = if ($failure -eq 'path') { '../relative' } else { $dest }
        $refused = $false
        try { & (Join-Path $root 'scripts/install.ps1') } catch { $refused = $true }
        Check $refused "Did not reject $failure"
        Check ((Get-FileHash -LiteralPath $binary).Hash -eq $hash) 'Failure replaced installed binary'
        Check (@(Get-ChildItem -LiteralPath $dest).Count -eq 1) 'Failure left download staging'
    }
    Write-Output 'PASS PowerShell installer: parse, verified binary, replacement, spaces, one file, bad checksum/download/repository/path preserve installation and clean staging'
} finally {
    $env:JOBLANE_REPOSITORY, $env:JOBLANE_INSTALL_DIR = $oldRepo, $oldDir
    Remove-Item -LiteralPath $temporary -Recurse -Force
}
