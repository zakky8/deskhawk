# Runs the Windows backend against Notepad on the runner's desktop: reading,
# typing, the app limit, and the question box that widens it.
# Usage: windows-desktop.ps1 PATH_TO_DESKHAWK [PATH_TO_DESKHAWK_CANVAS]
param([Parameter(Mandatory = $true)][string]$D, [string]$Canvas = '')

$ErrorActionPreference = 'Continue'
$script:fail = 0
$title = 'DeskHawk: let agents use more apps?'

Add-Type -Namespace Native -Name Win -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern IntPtr FindWindowW(IntPtr cls, string title);
[DllImport("user32.dll")]
public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr wparam, IntPtr lparam);
[DllImport("user32.dll")]
public static extern bool MoveWindow(IntPtr hwnd, int x, int y, int w, int h, bool repaint);
[DllImport("user32.dll")]
public static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int w, int h, uint flags);
'@

function Step {
    Write-Host ""
    Write-Host "`$ deskhawk $($args -join ' ')"
    $out = (& $D @args 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Write-Host $out.TrimEnd()
    Write-Host "[exit $code]"
    return [pscustomobject]@{ Out = $out; Code = $code }
}

function Bad([string]$why) {
    Write-Host "FAILED: $why"
    $script:fail = 1
}

# The command must fail and its output must hold the word.
function Refused([string]$word) {
    $r = Step @args
    if ($r.Code -eq 0 -or $r.Out -notmatch [regex]::Escape($word)) { Bad "not refused with '$word'" }
    return $r
}

function Find-Box {
    for ($i = 0; $i -lt 100; $i++) {
        $h = [Native.Win]::FindWindowW([IntPtr]::Zero, $title)
        if ($h -ne [IntPtr]::Zero) { return $h }
        Start-Sleep -Milliseconds 200
    }
    return [IntPtr]::Zero
}

# Start `deskhawk limit --off`, which waits for the box to be answered.
function Start-Off([string]$name) {
    $p = Start-Process -FilePath $D -ArgumentList 'limit', '--off' -NoNewWindow -PassThru `
        -RedirectStandardOutput "$name.out.txt" -RedirectStandardError "$name.err.txt"
    $null = $p.Handle
    return $p
}

# Press a button of the box: 6 is Yes, 7 is No.
function Press([IntPtr]$box, [int]$button) {
    $null = [Native.Win]::PostMessageW($box, 0x0111, [IntPtr]$button, [IntPtr]::Zero)
}

function End-Off($p, [string]$name) {
    if (-not $p.WaitForExit(20000)) { Bad "limit --off did not end"; $p.Kill() }
    $out = (Get-Content "$name.out.txt", "$name.err.txt" -ErrorAction SilentlyContinue | Out-String)
    Write-Host $out.TrimEnd()
    Write-Host "[exit $($p.ExitCode)]"
    return [pscustomobject]@{ Out = $out; Code = $p.ExitCode }
}

# An elevated host must refuse to run. Hosted runners may run without a split
# token, in which case the host runs and the refusal cannot be shown here.
$s = Step status
if ($s.Code -eq 3) {
    Write-Host "The host refused to run elevated, as it must. The desktop run needs a host that is not elevated, so it ends here."
    exit 0
}
if ($s.Code -ne 0) { Bad "status failed"; exit 1 }
Write-Host "The host runs here, so this account has no elevated split token."

Start-Process notepad.exe
Start-Process charmap.exe
Start-Sleep -Seconds 6
# Put the two windows side by side, so a point in one is not under the other.
$np = Get-Process notepad -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero } | Select-Object -First 1
$cm = Get-Process charmap -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero } | Select-Object -First 1
if ($np) { $null = [Native.Win]::MoveWindow($np.MainWindowHandle, 520, 40, 480, 400, $true) }
if ($cm) { $null = [Native.Win]::MoveWindow($cm.MainWindowHandle, 10, 40, 480, 430, $true) }
Start-Sleep -Seconds 1

$w = Step windows
if ($w.Out -notmatch 'Notepad') { Bad "Notepad is not listed" }
$other = ($w.Out -split "`n" | Where-Object { $_ -match '^window .*Character Map' } | Select-Object -First 1)
if (-not $other) { Bad "Character Map is not listed" }
$px = 0; $py = 0
if ($other -match '\[(-?\d+),(-?\d+) (\d+)x(\d+)\]') {
    $px = [int]$Matches[1] + [int]([int]$Matches[3] / 2)
    $py = [int]$Matches[2] + [int]([int]$Matches[4] / 2)
}
Write-Host "a point in Character Map: $px,$py"
$mine = ($w.Out -split "`n" | Where-Object { $_ -match '^window .*Notepad' } | Select-Object -First 1)
if ($mine -match '\[(-?\d+),(-?\d+) (\d+)x(\d+)\]') {
    $inX = $px -ge [int]$Matches[1] -and $px -lt ([int]$Matches[1] + [int]$Matches[3])
    $inY = $py -ge [int]$Matches[2] -and $py -lt ([int]$Matches[2] + [int]$Matches[4])
    if ($inX -and $inY) { Bad "test setup: the point is also inside Notepad" }
}

$r = Step act focus Notepad then type 'deskhawk 42'
$r = Step see --window Notepad --scope all --max 60
if ($r.Out -notmatch 'deskhawk 42') { Bad "the typed text was not read back" }

# The app limit.
$r = Step limit Notepad
if ($r.Out -notmatch '(?m)^limit: notepad') { Bad "the limit was not set" }
$inside = Step windows
if ($inside.Out -notmatch 'outside the limit') { Bad "no count of windows outside the limit" }
$a = Refused out_of_scope see --window 'Character Map'
$b = Refused out_of_scope act click "$px,$py"
$c = Refused out_of_scope look screen
$r = Step act focus Notepad then key a
if ($r.Out -notmatch 'confirmed') { Bad "a step inside the limit did not run" }
if (($inside.Out + $a.Out + $b.Out + $c.Out + $r.Out) -match 'Character Map|charmap') { Bad "a reply named the app outside the limit" }

# The question box: DeskHawk cannot answer it, No keeps the limit, Yes removes it.
$p = Start-Off 'off1'
$box = Find-Box
if ($box -eq [IntPtr]::Zero) {
    Bad "the question box did not appear"
    if (-not $p.HasExited) { $p.Kill() }
    Get-Content 'off1.out.txt', 'off1.err.txt' -ErrorAction SilentlyContinue | Write-Host
}
else {
    Write-Host "the question box is open"
    $null = Refused question act key y
    Press $box 7
    $r = End-Off $p 'off1'
    if ($r.Code -ne 1 -or $r.Out -notmatch 'the limit is unchanged') { Bad "No did not keep the limit" }
    $r = Step limit
    if ($r.Out -notmatch '(?m)^limit: notepad') { Bad "the limit changed after No" }

    $p = Start-Off 'off2'
    $box = Find-Box
    if ($box -eq [IntPtr]::Zero) { Bad "the second question box did not appear" } else { Press $box 6 }
    $r = End-Off $p 'off2'
    if ($r.Code -ne 0 -or $r.Out -notmatch '(?m)^no limit') { Bad "Yes did not remove the limit" }
    $r = Step windows
    if ($r.Out -notmatch 'Character Map') { Bad "Character Map is still hidden" }
}

# A picture under a limit: a dark window of another app lies over Notepad
# and stays on top. With no limit the picture of Notepad's place shows it;
# under the limit the picture is of Notepad alone and must not.
function Top-Color([string]$out) {
    if ($out -match '(?m)^colors: (#[0-9A-Fa-f]{6}) ([^,%]*?) (\d+)%') {
        return [pscustomobject]@{ Hex = $Matches[1]; Name = $Matches[2]; Share = [int]$Matches[3] }
    }
    return $null
}
if ($Canvas) {
    $cv = Start-Process -FilePath $Canvas -ArgumentList '--x', '500', '--y', '60', '--timeout-s', '600' -PassThru `
        -RedirectStandardOutput 'canvas.out.txt' -RedirectStandardError 'canvas.err.txt'
    Start-Sleep -Seconds 3
    $line = (Get-Content 'canvas.out.txt' -ErrorAction SilentlyContinue | Select-Object -First 1)
    if ($line -match 'hwnd=(\d+)') {
        # HWND_TOPMOST, without moving, sizing or activating it.
        $null = [Native.Win]::SetWindowPos([IntPtr][int64]$Matches[1], [IntPtr](-1), 0, 0, 0, 0, 0x0013)
    }
    else { Bad "the covering window did not start" }
    Start-Sleep -Seconds 1
    $null = Step windows

    $open = Step look window Notepad
    $seen = Top-Color $open.Out
    if (-not $seen) { Bad "look printed no colours" }
    else { Write-Host "with no limit the main colour is $($seen.Hex) $($seen.Name) $($seen.Share)%" }
    if ($seen -and $seen.Name -match 'white') { Bad "test setup: the covering window does not cover Notepad" }

    $r = Step limit Notepad
    if ($r.Out -notmatch '(?m)^limit: notepad') { Bad "the limit was not set again" }
    $alone = Step look window Notepad
    $mine = Top-Color $alone.Out
    if ($alone.Code -ne 0 -or -not $mine) { Bad "look of the allowed window failed under the limit" }
    else {
        Write-Host "under the limit the main colour is $($mine.Hex) $($mine.Name) $($mine.Share)%"
        if ($mine.Name -notmatch 'white') { Bad "the picture of Notepad alone is not mostly white" }
        if ($seen -and $alone.Out -match [regex]::Escape($seen.Hex)) { Bad "the covering window's colour is in the picture taken under the limit" }
    }
    $part = Step look region 600 200 200 100
    $inner = Top-Color $part.Out
    if ($part.Code -ne 0 -or -not $inner -or $inner.Name -notmatch 'white') { Bad "a region of Notepad under the covering window was not white" }
    $null = Refused out_of_scope look region 100 100 200 100
    $null = Refused out_of_scope look window 'Character Map'
    $r = Step see --window Notepad --colors --max 20
    if ($r.Code -ne 0 -or $r.Out -notmatch ' fill #') { Bad "see --colors gave no colours under the limit" }
    if ($seen -and $r.Out -match [regex]::Escape($seen.Hex)) { Bad "see --colors read the covering window's colour" }
    if (-not $cv.HasExited) { $cv.Kill() }
}

Get-Process notepad, charmap -ErrorAction SilentlyContinue | Stop-Process -Force
& $D serve --shutdown
exit $script:fail
