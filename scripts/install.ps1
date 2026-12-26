$ErrorActionPreference = 'Stop'
$repo = if ($env:JOBLANE_REPOSITORY) { $env:JOBLANE_REPOSITORY } else { '__RELEASE_REPOSITORY__' }
if ($repo -notmatch '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$' -or $repo.Contains('..') -or $repo -eq '__RELEASE_REPOSITORY__') { throw 'Set JOBLANE_REPOSITORY to the published owner/repository.' }
if ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') { throw 'This Windows release requires x86_64.' }
$asset = 'joblane-x86_64-pc-windows-msvc.exe'
$installDir = if ($env:JOBLANE_INSTALL_DIR) { $env:JOBLANE_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\Joblane' }
if (-not [System.IO.Path]::IsPathRooted($installDir)) { throw 'JOBLANE_INSTALL_DIR must be absolute.' }
[System.IO.Directory]::CreateDirectory($installDir) | Out-Null
$binary = Join-Path $installDir 'joblane.exe'
if ((Test-Path -LiteralPath $binary) -and ((Get-Item -LiteralPath $binary).Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Refusing to replace a link.' }
if (Test-Path -LiteralPath $binary) {
    # Windows PowerShell 5.1 turns redirected native stderr into terminating errors under 'Stop'.
    $running = & { $ErrorActionPreference = 'Continue'; & $binary status *> $null; $LASTEXITCODE -eq 0 }
    if ($running) { throw 'Stop Joblane before updating it.' }
}
$temporary = Join-Path $installDir ('.joblane-install.' + [guid]::NewGuid())
[System.IO.Directory]::CreateDirectory($temporary) | Out-Null
try {
    $base = "https://github.com/$repo/releases/latest/download"
    $download = Join-Path $temporary 'binary.exe'
    $checksum = Join-Path $temporary 'checksum'
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile $download
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset.sha256" -OutFile $checksum
    $manifest = (Get-Content -LiteralPath $checksum -Raw).Trim()
    if ($manifest -notmatch ('^([a-fA-F0-9]{64})\s+' + [regex]::Escape($asset) + '$')) { throw 'Invalid checksum manifest.' }
    if ((Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash -ne $Matches[1]) { throw 'Release checksum mismatch; existing installation kept.' }
    if (Test-Path -LiteralPath $binary) { [System.IO.File]::Replace($download, $binary, [NullString]::Value) }
    else { [System.IO.File]::Move($download, $binary) }
    Write-Output "Installed one file. Start: & '$binary' start"
    Write-Output "Stop: & '$binary' stop"
    Write-Output "Uninstall (keeps data): & '$binary' uninstall"
} finally {
    if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary -Recurse -Force }
}
