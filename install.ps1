# Installs DeskHawk on Windows from a GitHub release.
#
# It downloads the archive and SHA256SUMS.txt, checks the archive against the
# checksum, copies the programs into %LOCALAPPDATA%\Programs\DeskHawk and adds
# that folder to your user PATH. If DeskHawk is already in that folder, it
# first ends the running engine host, so that the files can be replaced.
# The folder goes at the end of PATH and the rest of PATH stays as it is, names
# such as %USERPROFILE% included. The download goes into a temporary folder
# that is removed at the end. It changes nothing else and needs no
# administrator rights.
#
# Usage:  .\install.ps1 [-Version 0.2.1] [-Dir FOLDER] [-NoPath]
param(
    [string]$Version = $env:DESKHAWK_VERSION,
    [string]$Dir = $env:DESKHAWK_INSTALL_DIR,
    [switch]$NoPath
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

# Puts $Folder at the end of the value Path of a registry key, unless it is
# there already, and says whether it did. [Environment]::GetEnvironmentVariable
# and SetEnvironmentVariable are not used: they would write %NAME% entries back
# as fixed folders and lose the kind of the value.
# .github/scripts/install_path_test.ps1 tests this on a key of its own.
function Add-FolderToPath {
    param(
        [string]$Folder,
        [Microsoft.Win32.RegistryKey]$Key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    )
    $value = $Key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    $kind = [Microsoft.Win32.RegistryValueKind]::String
    if ($null -ne $value) { $kind = $Key.GetValueKind('Path') }
    if ($kind -notin 'String', 'ExpandString') {
        Write-Warning "Your user PATH is not stored as text, so it was left as it is. Add $Folder to it yourself."
        return $false
    }

    $plain = { [Environment]::ExpandEnvironmentVariables($args[0]).TrimEnd('\') }
    $wanted = & $plain $Folder
    foreach ($entry in "$value" -split ';') {
        # In a value of the plain kind Windows does not replace %NAME%.
        if ($kind -eq 'String' -and $entry -match '%[^%;]+%') { continue }
        if ((& $plain $entry) -eq $wanted) { return $false }
    }

    $between = if ("$value" -eq '' -or $value.EndsWith(';')) { '' } else { ';' }
    $value = "$value$between$Folder"
    # Windows replaces %NAME% only in a value of the expanding kind.
    if ($value -match '%[^%;]+%') { $kind = [Microsoft.Win32.RegistryValueKind]::ExpandString }
    $Key.SetValue('Path', $value, $kind)
    return $true
}

# Tells running programs that the environment has changed (WM_SETTINGCHANGE),
# so that a terminal opened from now on gets the new PATH. 0xffff is every
# top-level window.
function Send-EnvironmentChange {
    param([IntPtr]$Window = [IntPtr]0xffff)
    if (-not ('DeskHawkInstall.User32' -as [type])) {
        Add-Type -Namespace DeskHawkInstall -Name User32 -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern IntPtr SendMessageTimeoutW(IntPtr window, uint message, UIntPtr wparam, string lparam, uint flags, uint timeout, out UIntPtr result);
'@
    }
    $result = [UIntPtr]::Zero
    # 0x1a is WM_SETTINGCHANGE; 2 (SMTO_ABORTIFHUNG) skips a window that hangs.
    [void][DeskHawkInstall.User32]::SendMessageTimeoutW($Window, 0x1a, [UIntPtr]::Zero, 'Environment', 2, 1000, [ref]$result)
}

$repo = 'zakky8/deskhawk'
if (-not $Dir) { $Dir = Join-Path $env:LOCALAPPDATA 'Programs\DeskHawk' }
if (-not [Environment]::Is64BitOperatingSystem) { throw 'DeskHawk releases are built for 64-bit Windows only.' }

if (-not $Version) {
    $latest = Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/releases/latest" -Headers @{ 'User-Agent' = 'deskhawk-install' }
    $Version = $latest.tag_name
}
$Version = "$Version".TrimStart('v')
if ($Version -notmatch '^[0-9A-Za-z.+-]+$') { throw 'Cannot tell which release to install; pass -Version, for example -Version 0.2.1.' }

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
    if (Add-FolderToPath $Dir) {
        try {
            Send-EnvironmentChange
            Write-Host "Added $Dir to your user PATH. Open a new terminal to run it as 'deskhawk'."
        }
        catch {
            Write-Host "Added $Dir to your user PATH. Sign out of Windows and in again to run it as 'deskhawk'."
        }
    }
}
Write-Host "Next: 'deskhawk demo' works out a small sum in Calculator. Close Calculator first, and leave mouse and keyboard alone while it runs."
Write-Host "Then: 'deskhawk skill --install claude' (or codex)."
