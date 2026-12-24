# Installs DeskHawk on Windows from a GitHub release.
#
# It downloads the archive and SHA256SUMS.txt, checks the archive against the
# checksum, copies the programs into %LOCALAPPDATA%\Programs\DeskHawk and adds
# that folder to your user PATH. If DeskHawk is already in that folder, it
# first ends the running engine host, so that the files can be replaced.
# When it adds the folder to PATH, names in it such as %USERPROFILE% are
# written back as the folders they stand for. The download goes into a
# temporary folder that is removed at the end. It changes nothing else and
# needs no administrator rights.
#
# Usage:  .\install.ps1 [-Version 0.1.4] [-Dir FOLDER] [-NoPath]
param(
    [string]$Version = $env:DESKHAWK_VERSION,
    [string]$Dir = $env:DESKHAWK_INSTALL_DIR,
    [switch]$NoPath
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$repo = 'zakky8/deskhawk'
if (-not $Dir) { $Dir = Join-Path $env:LOCALAPPDATA 'Programs\DeskHawk' }
if (-not [Environment]::Is64BitOperatingSystem) { throw 'DeskHawk releases are built for 64-bit Windows only.' }

if (-not $Version) {
    $latest = Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/releases/latest" -Headers @{ 'User-Agent' = 'deskhawk-install' }
    $Version = $latest.tag_name
}
$Version = "$Version".TrimStart('v')
if ($Version -notmatch '^[0-9A-Za-z.+-]+$') { throw 'Cannot tell which release to install; pass -Version, for example -Version 0.1.4.' }

$name = "deskhawk-$Version-windows-x64"
$base = "https://github.com/$repo/releases/download/v$Version"
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("deskhawk-install-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    Write-Host "Downloading $name.zip"
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$name.zip" -OutFile (Join-Path $tmp "$name.zip")
    Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS.txt" -OutFile (Join-Path $tmp 'SHA256SUMS.txt')

    $want = $null
    foreach ($line in Get-Content (Join-Path $tmp 'SHA256SUMS.txt')) {
        $parts = $line -split '\s+', 2
        if ($parts.Count -eq 2 -and $parts[1].Trim() -eq "$name.zip") { $want = $parts[0] }
    }
    $got = (Get-FileHash (Join-Path $tmp "$name.zip") -Algorithm SHA256).Hash
    if (-not $want -or $want -ne $got) { throw 'The download does not match its checksum; nothing was installed.' }
    Write-Host 'Checksum matches'

    Expand-Archive -Path (Join-Path $tmp "$name.zip") -DestinationPath $tmp
    New-Item -ItemType Directory -Path $Dir -Force | Out-Null
    $old = Join-Path $Dir 'deskhawk.exe'
    if (Test-Path $old) {
        # A running engine host keeps the program file open.
        try { & $old serve --shutdown *> $null } catch { }
    }
    Copy-Item -Path (Join-Path $tmp "$name\*") -Destination $Dir -Recurse -Force
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "DeskHawk $Version is installed in $Dir"
if (-not $NoPath) {
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $folders = @("$userPath" -split ';' | Where-Object { $_ })
    if ($folders -notcontains $Dir) {
        [Environment]::SetEnvironmentVariable('Path', (($folders + $Dir) -join ';'), 'User')
        Write-Host "Added $Dir to your user PATH. Open a new terminal to run it as 'deskhawk'."
    }
}
Write-Host "Next: 'deskhawk status', then 'deskhawk skill --install claude' (or codex)."
