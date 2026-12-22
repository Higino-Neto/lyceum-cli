# Installs lyceum-cli on Windows, for this user only:
#
#   irm https://github.com/Higino-Neto/lyceum-cli/releases/latest/download/install.ps1 | iex
$ErrorActionPreference = "Stop"
$name = "lyceum-cli-x86_64-pc-windows-msvc"
$from = "https://github.com/Higino-Neto/lyceum-cli/releases/latest/download"
$folder = Join-Path $env:LOCALAPPDATA "Programs\lyceum-cli"
$work = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
New-Item -ItemType Directory -Path $work | Out-Null
try {
  Invoke-WebRequest -UseBasicParsing "$from/$name.zip" -OutFile "$work\book.zip"
  Invoke-WebRequest -UseBasicParsing "$from/SHA256SUMS" -OutFile "$work\SHA256SUMS"
  $wanted = ((Get-Content "$work\SHA256SUMS" | Where-Object { $_ -like "*$name.zip" }) -split "\s+")[0]
  if ((Get-FileHash "$work\book.zip" -Algorithm SHA256).Hash -ne $wanted) { throw "The download is damaged." }
  Expand-Archive "$work\book.zip" $work
  New-Item -ItemType Directory -Force -Path $folder | Out-Null
  Copy-Item "$work\$name\lyceum-cli.exe" $folder -Force
} finally {
  Remove-Item -Recurse -Force $work
}
$path = [Environment]::GetEnvironmentVariable("Path", "User")
if (($path -split ";") -notcontains $folder) {
  [Environment]::SetEnvironmentVariable("Path", "$path;$folder", "User")
  Write-Host "Open a new terminal to call lyceum-cli by name."
}
& "$folder\lyceum-cli.exe" --version
