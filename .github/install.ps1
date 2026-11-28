# Install or update subplease on Windows from the latest GitHub release.
#
#   irm https://raw.githubusercontent.com/zamkara/subplease/main/.github/install.ps1 | iex
#
# Environment:
#   SUBPLEASE_INSTALL_DIR  install directory (default: %LOCALAPPDATA%\Programs\subplease)
#   SUBPLEASE_VERSION      a specific tag such as v0.3.0 (default: latest)
#
# The executable is checked against the release's SHA256SUMS. Signature
# verification needs OpenSSL; use "subplease -U" (which always verifies the
# signature) for later updates.
$ErrorActionPreference = 'Stop'
$repo = 'zamkara/subplease'

function Fail($message) { Write-Error "subplease installer: $message"; exit 1 }

switch ($env:PROCESSOR_ARCHITECTURE) {
    'AMD64' { $arch = 'x86_64' }
    'ARM64' { $arch = 'aarch64' }
    default { Fail "unsupported CPU $($env:PROCESSOR_ARCHITECTURE)" }
}
$target = "$arch-pc-windows-msvc"

$tag = $env:SUBPLEASE_VERSION
if (-not $tag) {
    $tag = (Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/releases/latest" -Headers @{ Accept = 'application/vnd.github+json' }).tag_name
    if (-not $tag) { Fail 'cannot find the latest release' }
}

$dir = $env:SUBPLEASE_INSTALL_DIR
if (-not $dir) { $dir = Join-Path $env:LOCALAPPDATA 'Programs\subplease' }
$asset = "subplease-$tag-$target.exe"
$base = "https://github.com/$repo/releases/download/$tag"
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("subplease-" + [System.Guid]::NewGuid())
New-Item -ItemType Directory -Path $tmp | Out-Null

try {
    Write-Host "subplease installer: downloading subplease $tag for $target"
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile (Join-Path $tmp $asset)
    Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile (Join-Path $tmp 'SHA256SUMS')

    $expected = $null
    foreach ($line in Get-Content (Join-Path $tmp 'SHA256SUMS')) {
        $parts = $line -split '\s+', 2
        if ($parts.Count -eq 2 -and $parts[1].TrimStart('*') -eq $asset) { $expected = $parts[0].ToLowerInvariant() }
    }
    if (-not $expected) { Fail "$asset is not listed in SHA256SUMS" }
    $actual = (Get-FileHash -Algorithm SHA256 (Join-Path $tmp $asset)).Hash.ToLowerInvariant()
    if ($actual -ne $expected) { Fail "checksum mismatch for $asset" }

    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $exe = Join-Path $dir 'subplease.exe'
    if (Test-Path $exe) { Move-Item -Force $exe "$exe.old" }
    Move-Item -Force (Join-Path $tmp $asset) $exe
    $version = & $exe --version
    Write-Host "subplease installer: installed $version to $exe"

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not (($userPath -split ';') -contains $dir)) {
        [Environment]::SetEnvironmentVariable('Path', "$userPath;$dir", 'User')
        Write-Host "subplease installer: added $dir to your PATH (open a new terminal)"
    }
    Write-Host "subplease installer: run 'subplease config set-key' once, then 'subplease <folder>'. Later updates: 'subplease -U'"
}
finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
