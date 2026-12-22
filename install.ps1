# Installs the latest Orbit release on Windows:
#   irm https://orbit-editor.pages.dev/install.ps1 | iex
# Goes to %LOCALAPPDATA%\orbit (orbit.exe with its runtime\ beside it) and
# adds that folder to your user PATH. $env:ORBIT_VERSION picks a release.
$ErrorActionPreference = 'Stop'
$repo = 'https://github.com/lubabs770/orbit'
$target = 'x86_64-pc-windows-msvc'
$dest = Join-Path $env:LOCALAPPDATA 'orbit'

$version = $env:ORBIT_VERSION
if (-not $version) {
  # the latest release's page redirects to .../releases/tag/vX.Y.Z
  $r = Invoke-WebRequest "$repo/releases/latest" -UseBasicParsing
  $version = ($r.BaseResponse.ResponseUri, $r.BaseResponse.RequestMessage.RequestUri |
    Where-Object { $_ })[0].Segments[-1]
}
$name = "orbit-$version-$target"
$tmp = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid())
New-Item -ItemType Directory $tmp | Out-Null
try {
  Write-Host "Downloading Orbit $version for $target"
  Invoke-WebRequest "$repo/releases/download/$version/$name.zip" -OutFile "$tmp\orbit.zip" -UseBasicParsing
  Expand-Archive "$tmp\orbit.zip" $tmp
  New-Item -ItemType Directory -Force $dest | Out-Null
  Remove-Item -Recurse -Force "$dest\runtime" -ErrorAction SilentlyContinue
  Copy-Item -Recurse "$tmp\$name\runtime" "$dest\runtime"
  Copy-Item -Force "$tmp\$name\orbit.exe" "$dest\orbit.exe"
} finally {
  Remove-Item -Recurse -Force $tmp
}

$path = [Environment]::GetEnvironmentVariable('Path', 'User')
if (($path -split ';') -notcontains $dest) {
  [Environment]::SetEnvironmentVariable('Path', "$dest;$path", 'User')
  Write-Host "Added $dest to your PATH; open a new terminal, then run: orbit"
} else {
  Write-Host "Installed $dest\orbit.exe. Run: orbit"
}
