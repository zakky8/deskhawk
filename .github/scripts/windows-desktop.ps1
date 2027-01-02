# Runs the Windows backend against Notepad on the runner's desktop: reading,
# typing, the app limit, the question box that widens it, the one before a
# risky press, what the audit log keeps of typed text, and `deskhawk stop`.
# Usage: windows-desktop.ps1 PATH_TO_DESKHAWK [PATH_TO_DESKHAWK_CANVAS] [PATH_TO_DESKHAWK_FIXTURE]
param([Parameter(Mandatory = $true)][string]$D, [string]$Canvas = '', [string]$Fixture = '')

$ErrorActionPreference = 'Continue'
$script:fail = 0
$title = 'DeskHawk: let agents use more apps?'

Add-Type -Namespace Native -Name Win -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern IntPtr FindWindowW(IntPtr cls, string title);
[DllImport("user32.dll")]
public static extern IntPtr GetDlgItem(IntPtr dialog, int id);
[DllImport("user32.dll")]
public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr wparam, IntPtr lparam);
[DllImport("user32.dll")]
public static extern bool MoveWindow(IntPtr hwnd, int x, int y, int w, int h, bool repaint);
[DllImport("user32.dll")]
public static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int w, int h, uint flags);
[DllImport("user32.dll")]
public static extern bool IsWindowVisible(IntPtr hwnd);
[DllImport("user32.dll")]
public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")]
public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern int GetClassNameW(IntPtr hwnd, System.Text.StringBuilder text, int most);
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern int GetWindowTextW(IntPtr hwnd, System.Text.StringBuilder text, int most);
[DllImport("dwmapi.dll")]
public static extern int DwmGetWindowAttribute(IntPtr hwnd, int which, out int value, int size);
public delegate bool EachWindow(IntPtr hwnd, IntPtr more);
[DllImport("user32.dll")]
public static extern bool EnumWindows(EachWindow each, IntPtr more);
// Every window at the top level that a person can see. Windows keeps some
// ready that are visible by name only: those it calls cloaked (14).
public static IntPtr[] Shown() {
    var all = new System.Collections.Generic.List<IntPtr>();
    EnumWindows(delegate(IntPtr hwnd, IntPtr more) {
        int cloaked = 0;
        DwmGetWindowAttribute(hwnd, 14, out cloaked, 4);
        if (IsWindowVisible(hwnd) && cloaked == 0) { all.Add(hwnd); }
        return true;
    }, IntPtr.Zero);
    return all.ToArray();
}
public static uint Owner(IntPtr hwnd) {
    uint pid;
    GetWindowThreadProcessId(hwnd, out pid);
    return pid;
}
public static string Words(IntPtr hwnd) {
    var kind = new System.Text.StringBuilder(128);
    var title = new System.Text.StringBuilder(128);
    GetClassNameW(hwnd, kind, 128);
    GetWindowTextW(hwnd, title, 128);
    return "class '" + kind + "', title '" + title + "'";
}
[DllImport("user32.dll")]
public static extern bool RegisterHotKey(IntPtr hwnd, int id, uint modifiers, uint key);
[DllImport("user32.dll")]
public static extern bool UnregisterHotKey(IntPtr hwnd, int id);
[DllImport("user32.dll")]
public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
[DllImport("ntdll.dll")]
public static extern int NtSuspendProcess(IntPtr process);
[DllImport("ntdll.dll")]
public static extern int NtResumeProcess(IntPtr process);
[DllImport("user32.dll", CharSet = CharSet.Unicode)]
public static extern IntPtr FindWindowExW(IntPtr parent, IntPtr after, string cls, string title);
[DllImport("user32.dll")]
public static extern IntPtr SendMessageTimeoutW(IntPtr hwnd, uint msg, IntPtr wparam, IntPtr lparam, uint flags, uint ms, out IntPtr result);
[DllImport("user32.dll", EntryPoint = "SendMessageTimeoutW", CharSet = CharSet.Unicode)]
public static extern IntPtr GetTextTimeoutW(IntPtr hwnd, uint msg, IntPtr size, System.Text.StringBuilder text, uint flags, uint ms, out IntPtr result);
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

# The name of the program that a window belongs to; empty when it has ended.
function Program-Of([IntPtr]$window) {
    $p = Get-Process -Id ([int][Native.Win]::Owner($window)) -ErrorAction SilentlyContinue
    if ($p) { return $p.ProcessName }
    return ''
}

# The windows of other programs that are there now and were not before. One
# whose program has ended does not count, and neither does a notification.
function New-Strangers($before) {
    foreach ($window in [Native.Win]::Shown()) {
        if ($before -contains $window) { continue }
        $of = Program-Of $window
        if ($of -and $of -notin 'deskhawk', 'notepad', 'ShellExperienceHost') {
            [pscustomobject]@{ Window = $window; Of = $of; Says = "$of, $([Native.Win]::Words($window))" }
        }
    }
}

# Ask those of them that belong to the desktop itself, as the Run box and a
# folder do, to close, and bring Notepad back for the steps that follow.
function Close-Strangers($found) {
    foreach ($one in $found | Where-Object { $_.Of -eq 'explorer' }) {
        $null = [Native.Win]::PostMessageW($one.Window, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)
    }
    Start-Sleep -Seconds 1
    $null = Step act focus Notepad
}

# Look for the box for 20 seconds, every so many milliseconds.
function Find-Box([int]$every = 200) {
    for ($i = 0; $i -lt 20000 / $every; $i++) {
        $h = [Native.Win]::FindWindowW([IntPtr]::Zero, $title)
        if ($h -ne [IntPtr]::Zero) { return $h }
        Start-Sleep -Milliseconds $every
    }
    return [IntPtr]::Zero
}

# Start `deskhawk limit --off`, or another command that waits for the box to be
# answered.
function Start-Off([string]$name, [string[]]$command = @('limit', '--off')) {
    $p = Start-Process -FilePath $D -ArgumentList $command -NoNewWindow -PassThru `
        -RedirectStandardOutput "$name.out.txt" -RedirectStandardError "$name.err.txt"
    $null = $p.Handle
    return $p
}

# Press a button of the box: 6 is Yes, 7 is No. A Yes in the first second
# after the box opened does nothing.
function Press([IntPtr]$box, [int]$button) {
    if ($button -eq 6) { Start-Sleep -Seconds 2 }
    $null = [Native.Win]::PostMessageW($box, 0x0111, [IntPtr]$button, [IntPtr]::Zero)
}

# Press a key in the box or in a button of it, by its virtual-key code: down,
# the character, up. The code of each key used here is its character too.
function Press-Key([IntPtr]$to, [int]$key) {
    foreach ($message in 0x0100, 0x0102, 0x0101) {
        $null = [Native.Win]::PostMessageW($to, $message, [IntPtr]$key, [IntPtr]1)
    }
}

# The Yes button of the box.
function Find-Yes([IntPtr]$box) {
    # The window can be found a moment before it has its buttons.
    for ($i = 0; $i -lt 50; $i++) {
        $yes = [Native.Win]::GetDlgItem($box, 6)
        if ($yes -ne [IntPtr]::Zero) { return $yes }
        Start-Sleep -Milliseconds 10
    }
    Bad "the box has no Yes button"
    return [IntPtr]::Zero
}

# Click the Yes button of the box with the mouse: down, then up, inside it.
function Click-Yes([IntPtr]$box) {
    $yes = Find-Yes $box
    if ($yes -eq [IntPtr]::Zero) { return }
    $inside = [IntPtr]((10 -shl 16) -bor 10)
    $null = [Native.Win]::PostMessageW($yes, 0x0201, [IntPtr]1, $inside)
    $null = [Native.Win]::PostMessageW($yes, 0x0202, [IntPtr]::Zero, $inside)
}

function End-Off($p, [string]$name) {
    if (-not $p.WaitForExit(20000)) { Bad "the command that asked did not end"; $p.Kill() }
    $out = (Get-Content "$name.out.txt", "$name.err.txt" -ErrorAction SilentlyContinue | Out-String)
    Write-Host $out.TrimEnd()
    Write-Host "[exit $($p.ExitCode)]"
    return [pscustomobject]@{ Out = $out; Code = $p.ExitCode }
}

# An elevated host must refuse to run. Hosted runners may run without a split
# token, in which case the host runs and the refusal cannot be shown here.
$s = Step status
# Exit code 3 is also what a host that cannot be reached gives, so the words
# are tested too, without their spaces: the text of an error can be wrapped.
if ($s.Code -eq 3 -and ($s.Out -replace '\s+', '') -match 'doesnotrunasadministrator') {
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

# With no limit Windows+R opens the Run box. This shows that the look for new
# windows below can see what such a chord opens. The box is closed with nothing
# in it. A machine that shows none gets a warning, because the limit is not at
# fault then.
$null = Step act focus Notepad
$before = [Native.Win]::Shown()
$null = Step act key win+r
$found = @()
for ($i = 0; $i -lt 10 -and -not $found; $i++) {
    Start-Sleep -Milliseconds 500
    $found = @(New-Strangers $before)
}
if ($found) { Write-Host "with no limit win+r opened: $($found.Says -join '; ')" }
else { Write-Host "::warning::win+r opened no window with no limit, so the looks for new windows below prove little" }
Close-Strangers $found
if (New-Strangers $before | Where-Object { $_.Of -eq 'explorer' }) { Bad "test setup: what win+r opened did not close" }

# The app limit.
$r = Step limit Notepad
if ($r.Out -notmatch '(?m)^limit: "notepad"') { Bad "the limit was not set" }
$inside = Step windows
if ($inside.Out -notmatch 'outside the limit') { Bad "no count of windows outside the limit" }
$a = Refused out_of_scope see --window 'Character Map'
$b = Refused out_of_scope act click "$px,$py"
$c = Refused out_of_scope look screen
$r = Step act focus Notepad then key a
if ($r.Out -notmatch 'confirmed') { Bad "a step inside the limit did not run" }

# Chords that Windows answers itself, with the allowed Notepad in front: each is
# refused for that reason, no window of another program comes up, and Notepad
# stays in front. The windows are asked of Windows, because DeskHawk's own list
# leaves out what is outside the limit.
$chords = ''
foreach ($chord in 'win+r', 'win+e', 'alt+tab') {
    $before = [Native.Win]::Shown()
    $k = Refused out_of_scope act key $chord
    $chords += $k.Out
    if ($k.Out -notmatch 'the system answers this chord') { Bad "$chord was refused for another reason, or not at all" }
    Start-Sleep -Seconds 3
    $found = @(New-Strangers $before)
    if ($found) { Bad "after $chord a window came up: $($found.Says -join '; ')" }
    $front = Program-Of ([Native.Win]::GetForegroundWindow())
    if ($front -ne 'notepad') { Bad "after $chord the window in front is of '$front'" }
    if ($found -or $front -ne 'notepad') { Close-Strangers $found }
}
$k = Step act key home
if ($k.Code -ne 0) { Bad "a plain key did not go to Notepad after the refused chords" }

if (($inside.Out + $a.Out + $b.Out + $c.Out + $r.Out + $chords) -match 'Character Map|charmap') { Bad "a reply named the app outside the limit" }

# The question box: DeskHawk cannot answer it, letters and a click that comes
# too early do nothing, No keeps the limit, and Yes removes it, with the
# keyboard, with a click and with the button's command.
$p = Start-Off 'off1'
$box = Find-Box 20
if ($box -eq [IntPtr]::Zero) {
    Bad "the question box did not appear"
    if (-not $p.HasExited) { $p.Kill() }
    Get-Content 'off1.out.txt', 'off1.err.txt' -ErrorAction SilentlyContinue | Write-Host
}
else {
    # In the first second: the box was looked for every 20 ms.
    Click-Yes $box
    Write-Host "the question box is open"
    Start-Sleep -Milliseconds 700
    if ($p.HasExited) { Bad "a click in the first second answered the question" }
    $null = Refused question act key y
    # Y, J, O and S with a pause before each, as somebody types who thinks: in
    # the box, and in its Yes button, which is where a key goes that comes
    # while that button has the keyboard.
    foreach ($to in $box, (Find-Yes $box)) {
        foreach ($key in 0x59, 0x4A, 0x4F, 0x53) {
            Start-Sleep -Milliseconds 1200
            Press-Key $to $key
        }
    }
    # And a click right after a key.
    Click-Yes $box
    Start-Sleep -Milliseconds 700
    if ($p.HasExited) { Bad "a letter key, or a click right after it, answered the question" }
    Press $box 7
    $r = End-Off $p 'off1'
    if ($r.Code -ne 1 -or $r.Out -notmatch 'the limit is unchanged') { Bad "No did not keep the limit" }
    $r = Step limit
    if ($r.Out -notmatch '(?m)^limit: "notepad"') { Bad "the limit changed after No" }

    # After a No the question is not put again for 30 seconds.
    $null = Refused 'not asked again yet' limit --off
    Start-Sleep -Seconds 31

    # Typed in one go, Tab and Space are a No. They go to the Yes button, and
    # an ordinary button would be pressed by the Space.
    $p = Start-Off 'off2'
    $box = Find-Box
    if ($box -eq [IntPtr]::Zero) { Bad "the second question box did not appear" }
    else {
        $yes = Find-Yes $box
        Start-Sleep -Seconds 2
        Press-Key $yes 0x09
        Press-Key $yes 0x20
    }
    $r = End-Off $p 'off2'
    if ($r.Code -ne 1 -or $r.Out -notmatch 'the limit is unchanged') { Bad "Tab and Space without a pause did not keep the limit" }
    Start-Sleep -Seconds 31

    # With a pause before each they are a Yes.
    $p = Start-Off 'off3'
    $box = Find-Box
    if ($box -eq [IntPtr]::Zero) { Bad "the third question box did not appear" }
    else {
        Start-Sleep -Seconds 2
        Press-Key $box 0x09
        Start-Sleep -Seconds 2
        Press-Key $box 0x0D
    }
    $r = End-Off $p 'off3'
    if ($r.Code -ne 0 -or $r.Out -notmatch '(?m)^no limit') { Bad "Tab, a pause and Enter did not remove the limit" }

    # And the Yes button.
    $r = Step limit Notepad
    $p = Start-Off 'off4'
    $box = Find-Box
    if ($box -eq [IntPtr]::Zero) { Bad "the fourth question box did not appear" } else { Press $box 6 }
    $r = End-Off $p 'off4'
    if ($r.Code -ne 0 -or $r.Out -notmatch '(?m)^no limit') { Bad "Yes did not remove the limit" }

    # And a click on it, after a pause.
    $r = Step limit Notepad
    $p = Start-Off 'off5'
    $box = Find-Box
    if ($box -eq [IntPtr]::Zero) { Bad "the fifth question box did not appear" }
    else {
        Start-Sleep -Seconds 2
        Click-Yes $box
    }
    $r = End-Off $p 'off5'
    if ($r.Code -ne 0 -or $r.Out -notmatch '(?m)^no limit') { Bad "a click on Yes did not remove the limit" }
    $r = Step windows
    if ($r.Out -notmatch 'Character Map') { Bad "Character Map is still hidden" }
}

# The question before a risky press, with a button called Delete that only
# counts: No leaves it unpressed, Yes presses it, and it goes off with a Yes.
if ($Fixture) {
    # All boxes share a pace of four a minute, so those above have to be over.
    Start-Sleep -Seconds 61
    $fx = Start-Process -FilePath $Fixture -ArgumentList '--delete', '--timeout-s', '600' -PassThru
    Start-Sleep -Seconds 3
    $r = Step confirm on
    if ($r.Code -ne 0 -or $r.Out -notmatch '(?m)^on\s*$') { Bad "confirm on failed" }
    $ref = ''
    $r = Step find Delete --window 'DeskHawk Fixture' --role button
    if ($r.Out -match '(?m)^\s+(e\d+) button "Delete"') { $ref = $Matches[1] }
    if (-not $ref) { Bad "test setup: the button Delete was not found" }
    else {
        $title = 'DeskHawk: let an agent press this?'
        $p = Start-Off 'press1' @('act', 'invoke', $ref)
        $box = Find-Box
        if ($box -eq [IntPtr]::Zero) { Bad "the question before a risky press did not appear" } else { Press $box 7 }
        $r = End-Off $p 'press1'
        if ($r.Code -ne 1 -or $r.Out -notmatch 'refused: not pressed: the person at the PC did not say Yes') { Bad "No did not refuse the press" }
        $r = Step see --window 'DeskHawk Fixture' --scope all --max 60
        if ($r.Out -notmatch 'Count: 0') { Bad "the button was pressed after No" }

        # After the No, and once more for the pace.
        Start-Sleep -Seconds 61
        $p = Start-Off 'press2' @('act', 'invoke', $ref)
        $box = Find-Box
        if ($box -eq [IntPtr]::Zero) { Bad "the second question before a risky press did not appear" } else { Press $box 6 }
        $r = End-Off $p 'press2'
        if ($r.Code -ne 0) { Bad "the press failed after Yes" }
        $r = Step see --window 'DeskHawk Fixture' --scope all --max 60
        if ($r.Out -notmatch 'Count: 1') { Bad "Yes did not press the button one time" }
    }
    $title = 'DeskHawk: stop asking before a risky press?'
    $p = Start-Off 'press3' @('confirm', 'off')
    $box = Find-Box
    if ($box -eq [IntPtr]::Zero) { Bad "the question about confirm off did not appear" } else { Press $box 6 }
    $r = End-Off $p 'press3'
    if ($r.Code -ne 0 -or $r.Out -notmatch '(?m)^off: ') { Bad "Yes did not turn the question off" }
    if (-not $fx.HasExited) { $fx.Kill() }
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
    if ($r.Out -notmatch '(?m)^limit: "notepad"') { Bad "the limit was not set again" }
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

# Typed text in the audit log, and `deskhawk stop`: with a running host, with
# none, and against a frozen one. Each case prints `stop-proof: <case>: ok`, or
# a line for all that differed. The limit from above, Notepad only, still holds.
$script:proof = ''
$script:proofBad = $false
function Start-Case([string]$name) {
    $script:proof = $name
    $script:proofBad = $false
}
function Differs([string]$what) {
    Write-Host "stop-proof: $($script:proof): $what"
    $script:proofBad = $true
    $script:fail = 1
}
function End-Case {
    if (-not $script:proofBad) { Write-Host "stop-proof: $($script:proof): ok" }
}
function Want($r, [int]$code, [string]$text) {
    if ($r.Code -ne $code) { Differs "exit code $($r.Code) and not $code" }
    if (-not $r.Out.Contains($text)) { Differs "the reply does not say: $text" }
}

# The state, the host's process and the folders, as status tells them.
function Read-Status {
    $r = Step status
    $found = [pscustomobject]@{ Out = $r.Out; Engine = 0; State = ''; Audit = '' }
    if ($r.Out -match '(?m)^engine host: process (\d+)') { $found.Engine = [int]$Matches[1] }
    if ($r.Out -match '(?m)^state folder: (.+?)\s*$') { $found.State = $Matches[1] }
    if ($r.Out -match '(?m)^audit log: (.+?)\s*$') { $found.Audit = $Matches[1] }
    if ($r.Code -ne 0 -or $found.Engine -eq 0) { Differs "status failed or names no engine host" }
    return $found
}

# docs/commands.md gives a stop "about 10 seconds at most". The rest is for the
# start of the program on a busy machine. End-Off ends it after 20 seconds.
function Stop-Timed([string]$reason) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Off $reason @('stop', $reason)
    $r = End-Off $p $reason
    $seconds = [Math]::Round($clock.Elapsed.TotalSeconds, 1)
    Write-Host "[$seconds s]"
    if ($seconds -gt 12) { Differs "the stop took $seconds s" }
    return $r
}

function Test-Record([string]$folder, [string]$reason) {
    $text = Get-Content -LiteralPath (Join-Path $folder 'stopped') -Raw -ErrorAction SilentlyContinue
    if (-not "$text".Contains($reason)) { Differs "the stop is not on record in $folder" }
}

# Status says that the engine is stopped and why, and a step is refused.
function Test-Stopped([string]$reason) {
    $s = Read-Status
    if (-not $s.Out.Contains("stopped ($reason)")) { Differs "status does not say: stopped ($reason)" }
    $r = Step act focus Notepad then key a
    Want $r 1 "stopped: $reason"
    return $s
}

# The person lifts the stop. The fresh host holds the stop key, and a step runs
# again.
function Resume-Yes([string]$folder, [string]$name) {
    $script:title = 'DeskHawk: let agents use this PC again?'
    $p = Start-Off $name @('resume')
    # At most four boxes come up in a minute. For one more the reply comes at
    # once and says how long to wait.
    if ($p.WaitForExit(1500)) {
        $r = End-Off $p $name
        if ($r.Out -match 'questions within a minute.* wait (\d+) seconds') {
            Start-Sleep -Seconds ([int]$Matches[1] + 1)
            $p = Start-Off $name @('resume')
        }
    }
    $box = Find-Box
    if ($box -eq [IntPtr]::Zero) { Differs "the resume box did not appear" } else { Press $box 6 }
    $r = End-Off $p $name
    Want $r 0 'resumed: '
    if (Test-Path -LiteralPath (Join-Path $folder 'stopped')) { Differs "the stop is on record after the resume" }
    $s = Read-Status
    if ($s.Out -notmatch '(?m)^capabilities:.* stop_key\b') { Differs "the host that resume started has no stop key" }
    $r = Step act focus Notepad then key a
    Want $r 0 'confirmed'
    return $s
}

# That status lists the stop key is not all: a press of Ctrl+Alt+Shift+X from
# outside DeskHawk must stop this host too.
function Test-Stop-Key($before) {
    foreach ($vk in 0x11, 0x12, 0x10, 0x58) { [Native.Win]::keybd_event($vk, 0, 0, [UIntPtr]::Zero) }
    foreach ($vk in 0x58, 0x10, 0x12, 0x11) { [Native.Win]::keybd_event($vk, 0, 2, [UIntPtr]::Zero) }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Read-Status).Out.Contains('stopped (stop key)') -and $clock.Elapsed.TotalSeconds -lt 5) { Start-Sleep -Milliseconds 500 }
    $after = Test-Stopped 'stop key'
    if ($after.Engine -ne $before.Engine) { Differs "another host answered after the press of the stop key" }
}

function Read-Log([string]$folder) {
    if (-not $folder) { return '' }
    return (Get-ChildItem -LiteralPath $folder -Recurse -File -ErrorAction SilentlyContinue |
        ForEach-Object { Get-Content -LiteralPath $_.FullName -Raw }) -join "`n"
}
# Every text that is typed or set here begins with 7qz, which is nowhere else.
# So this finds a text that the log has cut too.
function Test-No-Text([string]$folder) {
    if ((Read-Log $folder).Contains('7qz')) { Differs "the text of a step, or its beginning, is in the audit log" }
}

# How many characters without line ends Notepad's text has, asked of its
# control and not of DeskHawk; -1 when it cannot be read.
function Get-Typed {
    $edit = [Native.Win]::FindWindowExW($np.MainWindowHandle, [IntPtr]::Zero, 'Edit', $null)
    if ($edit -eq [IntPtr]::Zero) { return -1 }
    $size = [IntPtr]::Zero
    # WM_GETTEXTLENGTH and WM_GETTEXT, for 5 seconds at most.
    if ([Native.Win]::SendMessageTimeoutW($edit, 0x000E, [IntPtr]::Zero, [IntPtr]::Zero, 0, 5000, [ref]$size) -eq [IntPtr]::Zero) { return -1 }
    # It can grow in between.
    $room = $size.ToInt32() + 4096
    $text = New-Object System.Text.StringBuilder $room
    $got = [IntPtr]::Zero
    if ([Native.Win]::GetTextTimeoutW($edit, 0x000D, [IntPtr]$room, $text, 0, 5000, [ref]$got) -eq [IntPtr]::Zero) { return -1 }
    return ($text.ToString() -replace '[\r\n]', '').Length
}

Start-Case 'typed text and the audit log'
$s = Read-Status
$now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
$typed = "7qz${now}typed"
$given = "7qz${now}setting"
$r = Step act focus Notepad then type $typed
Want $r 0 'confirmed'
$r = Step see --window Notepad --scope all --max 60
Want $r 0 $typed
$field = ''
if ($r.Out -match '(?m)^\s+(e\d+) (?:document|edit) .*\].* set\b') { $field = $Matches[1] }
if (-not $field) { Differs "test setup: no field of Notepad can be set" }
else {
    $r = Step act set $field $given
    if ($r.Code -ne 0) { Differs "the set step failed" }
    $r = Step see --window Notepad --scope all --max 60
    Want $r 0 $given
}
$log = Read-Log $s.Audit
Test-No-Text $s.Audit
foreach ($line in "type <$($typed.Length) chars>", "set $field <$($given.Length) chars>") {
    if (-not $log.Contains("`"step`":`"$line`"")) { Differs "the audit log has no line for: $line" }
}
End-Case

Start-Case 'stop with a running host'
$s = Read-Status
if ($s.Out -match 'stopped') { Differs "the engine was stopped before" }
$r = Stop-Timed 'stop-proof-running'
Want $r 0 'stopped (stop-proof-running)'
if ($r.Out.Contains('not on record')) { Differs "the reply says that the stop is not on record" }
Test-Record $s.State 'stop-proof-running'
$after = Test-Stopped 'stop-proof-running'
if ($after.Engine -ne $s.Engine) { Differs "another host answered after the stop" }
$fresh = Resume-Yes $s.State 'resume-running'
End-Case

Start-Case 'stop key after a resume'
Test-Stop-Key $fresh
$null = Resume-Yes $s.State 'resume-key'
End-Case

# One `act` with 31 `type` steps of 10,000 characters. By the pauses between its
# keys alone that takes over two minutes, so it is still at work when the stop
# comes, however slow the machine is. The stop is sent once Notepad has taken
# some of the text. It can fall between two steps: then no step was cut, and the
# case is tried again.
Start-Case 'stop while a step types'
$text = -join (0..199 | ForEach-Object { '7qz{0:D4}0123456789abcdefghijkmnopqrstuvwxyz0123456\n' -f $_ })
$steps = @('{"focus":"Notepad"}') + (1..31 | ForEach-Object { "{`"type`":`"$text`"}" })
Set-Content -LiteralPath 'proof-steps.json' -Encoding ascii -Value "[$($steps -join ',')]"
$cut = -1
for ($try = 1; $try -le 3; $try++) {
    $s = Read-Status
    if ($s.Out -match 'stopped') { Differs "the engine was stopped before" }
    $before = Get-Typed
    if ($before -lt 0) { Differs "test setup: Notepad's text cannot be read"; break }
    Write-Host "deskhawk act --json proof-steps.json   (31 times 10000 characters)"
    $typist = Start-Off 'typing' @('act', '--changes', 'none', '--json', 'proof-steps.json')
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $seen = $false
    while (-not $seen -and $clock.Elapsed.TotalSeconds -lt 30 -and -not $typist.HasExited) {
        $seen = (Get-Typed) -gt $before
        if (-not $seen) { Start-Sleep -Milliseconds 100 }
    }
    if (-not $seen) { Differs "test setup: no typed text came into Notepad" }
    if ($typist.HasExited) { Differs "the typing ended before the stop" }
    $r = Stop-Timed 'stop-proof-typing'
    Want $r 0 'stopped (stop-proof-typing)'
    if ($r.Out.Contains('not on record')) { Differs "the reply says that the stop is not on record" }
    Test-Record $s.State 'stop-proof-typing'
    if (-not $typist.WaitForExit(3000)) { Differs "the typing step went on for 3 s after the stop" }
    $r = End-Off $typist 'typing'
    Want $r 1 'stop-proof-typing'
    $lines = @($r.Out -split "`n" | Where-Object { $_ -match '^\s*\d+\. type ' })
    $told = 10000 * @($lines | Where-Object { $_ -match '\(input, ' -and $_ -notmatch 'characters had been typed' }).Count
    foreach ($line in $lines) {
        if ($line -match 'stop-proof-typing; (\d+) of 10000 characters had been typed') { $cut = [int]$Matches[1]; $told += $cut }
    }
    $told -= [Math]::Floor($told / 50)   # every 50th is a line end
    $after = Test-Stopped 'stop-proof-typing'
    if ($after.Engine -ne $s.Engine) { Differs "another host answered after the stop" }
    $r = Step act type 7qzafter
    Want $r 1 'stopped: stop-proof-typing'
    # Notepad can still be at work on what was sent before the stop.
    $now = -1
    for ($i = 0; $i -lt 30; $i++) {
        $was = $now
        $now = Get-Typed
        if ($now -ge 0 -and $now -eq $was) { break }
        Start-Sleep -Seconds 1
    }
    $grown = $now - $before
    Write-Host "without line ends, the reply says that $told characters went out, and Notepad has $grown more"
    if ($grown -le 0 -or $grown -ge 303800) { Differs "Notepad took $grown of 303800 characters" }
    if ($grown -gt $told) { Differs "more was typed than the reply says" }
    if ($grown -lt $told) { Write-Host "note: Notepad did not take all that was sent" }
    Test-No-Text $s.Audit
    $null = Resume-Yes $s.State "resume-typing-$try"
    if ($cut -ge 0 -or $script:proofBad) { break }
    Write-Host "try $($try): the stop fell between two type steps"
}
if ($cut -lt 0) { Differs "no try cut a step short, so none says how far it got" }
End-Case

Start-Case 'stop with no host'
$s = Read-Status
if ($s.Out -match 'stopped') { Differs "the engine was stopped before" }
$p = Start-Off 'shutdown' @('serve', '--shutdown')
$r = End-Off $p 'shutdown'
Want $r 0 "(process $($s.Engine)) has exited"
$r = Stop-Timed 'stop-proof-no-host'
Want $r 0 'no engine host was found; the stop is on record'
Test-Record $s.State 'stop-proof-no-host'
# The status in here starts a host, which has only the record to go by.
$after = Test-Stopped 'stop-proof-no-host'
if ($after.Engine -eq $s.Engine) { Differs "no fresh host was started" }
$null = Resume-Yes $s.State 'resume-no-host'
End-Case

# This script holds the stop key while a host starts, as an old host that is
# just ending can, until the host itself says that it has no stop key. So its
# first tries were all in vain. Once the script lets go, the same host must take
# the key, and a press must stop it.
Start-Case 'stop key held while a host starts'
$p = Start-Off 'shutdown' @('serve', '--shutdown')
$r = End-Off $p 'shutdown'
Want $r 0 'has exited'
# Ctrl+Alt+Shift+X
if (-not [Native.Win]::RegisterHotKey([IntPtr]::Zero, 1, 0x7, 0x58)) { Differs "test setup: the script could not take the stop key" }
else {
    try { $held = Read-Status }
    finally { $null = [Native.Win]::UnregisterHotKey([IntPtr]::Zero, 1) }
    if (-not $held.Out.Contains('stop key: not active (another program or another DeskHawk engine host holds Ctrl+Alt+Shift+X)')) {
        Differs "the host does not say that the stop key is held"
    }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Seconds 1
        $s = Read-Status
        $has = $s.Out -match '(?m)^capabilities:.* stop_key\b'
    } until ($has -or $clock.Elapsed.TotalSeconds -gt 10)
    if (-not $has) { Differs "the key was let go, and the host has no stop key" }
    if ($s.Engine -ne $held.Engine) { Differs "another host answered than the one that had no key" }
    Test-Stop-Key $held
    $null = Resume-Yes $s.State 'resume-held'
}
End-Case

# A second host, on a pipe and with a state folder of its own, that is stopped
# has no use for the key. When the first one ends, the second must leave the key
# alone, so that the next host that runs has it.
function Use-Second([bool]$second) {
    if ($second) { $env:DESKHAWK_PIPE = 'stop-proof-second'; $env:DESKHAWK_STATE_DIR = $secondState }
    else { Remove-Item Env:DESKHAWK_PIPE, Env:DESKHAWK_STATE_DIR -ErrorAction SilentlyContinue }
}
Start-Case 'stop key and a stopped host'
$secondState = Join-Path $env:TEMP 'stop-proof-second'
$s = Read-Status
if ($s.Out -match 'stopped' -or $s.Out -notmatch '(?m)^capabilities:.* stop_key\b') { Differs "test setup: the first host does not run with the stop key" }
try {
    Use-Second $true
    $second = Read-Status
    if (-not $second.Out.Contains('stop key: not active (another program or another DeskHawk engine host holds')) { Differs "the second host does not say that the stop key is held" }
    $r = Step stop stop-proof-second
    Want $r 0 'stopped (stop-proof-second)'
    Use-Second $false
    $p = Start-Off 'shutdown-first' @('serve', '--shutdown')
    $r = End-Off $p 'shutdown-first'
    Want $r 0 'has exited'
    # Two of its tries would come in this time.
    Start-Sleep -Seconds 3
    Use-Second $true
    $after = Read-Status
    if (-not $after.Out.Contains('stop key: not active in this engine host, which is stopped')) { Differs "the stopped host does not say that it has no stop key" }
    if ($after.Engine -ne $second.Engine) { Differs "another host answered than the second one" }
    Use-Second $false
    $s = Read-Status
    if ($s.Out -match 'stopped' -or $s.Out -notmatch '(?m)^capabilities:.* stop_key\b') { Differs "a host that runs has no stop key while a stopped one is there" }
}
finally {
    Use-Second $true
    $p = Start-Off 'shutdown-second' @('serve', '--shutdown')
    $r = End-Off $p 'shutdown-second'
    Use-Second $false
}
End-Case

function Has-Key($s) { return $s.Out -match '(?m)^capabilities:.* stop_key\b' }
# Ask the host that runs for its status until it has the stop key.
function Wait-Key {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (-not (Has-Key ($s = Read-Status)) -and $clock.Elapsed.TotalSeconds -lt 10) { Start-Sleep -Seconds 1 }
    if (-not (Has-Key $s)) { Differs "the host that runs has no stop key while a stopped one is there" }
    if ($s.Out -match 'stopped') { Differs "the host that should run is stopped" }
    return $s
}
function Shut-Down([string]$name) {
    $p = Start-Off $name @('serve', '--shutdown')
    $r = End-Off $p $name
    Want $r 0 'has exited'
}
# The second host is there, stopped for this reason and without the stop key,
# which is no fault of another program.
function Test-Second([string]$reason) {
    $s = Read-Status
    if (-not $s.Out.Contains("stopped ($reason)")) { Differs "the second host does not say: stopped ($reason)" }
    if (-not $s.Out.Contains('stop key: not active in this engine host, which is stopped')) { Differs "the stopped host does not say that it has no stop key" }
    return $s
}

# The host that has the key is stopped by a command, which the other one does
# not hear of. It must give the key up: the host that runs takes it by itself,
# and one press must stop that one.
Start-Case 'stop key of a stopped host'
$secondState = Join-Path $env:TEMP 'stop-proof-holder'
# So that the key is free for the second host.
Shut-Down 'shutdown-for-holder'
try {
    Use-Second $true
    $second = Read-Status
    if ($second.Out -match 'stopped' -or -not (Has-Key $second)) { Differs "test setup: the second host does not run with the stop key" }
    Use-Second $false
    $s = Read-Status
    if (-not $s.Out.Contains('stop key: not active (another program or another DeskHawk engine host holds')) { Differs "the first host does not say that the stop key is held" }
    if ($s.Engine -eq $second.Engine) { Differs "test setup: there is no second host" }
    Use-Second $true
    $r = Step stop stop-proof-holder
    Want $r 0 'stopped (stop-proof-holder)'
    Want $r 0 'stop key: not active in this engine host, which is stopped'
    Use-Second $false
    $runs = Wait-Key
    if ($runs.Engine -ne $s.Engine) { Differs "another host answered than the one that had no key" }
    Test-Stop-Key $runs
    Use-Second $true
    $after = Test-Second 'stop-proof-holder'
    if ($after.Engine -ne $second.Engine) { Differs "the stopped host is not there any more" }
    Use-Second $false
    $null = Resume-Yes $runs.State 'resume-holder'
}
finally {
    Use-Second $true
    Shut-Down 'shutdown-holder'
    Use-Second $false
}
End-Case

# A host that starts with a stop on record has no use for the key either,
# whether it starts beside a host that has it or while it is free.
Start-Case 'stop key and a host that starts stopped'
$secondState = Join-Path $env:TEMP 'stop-proof-on-record'
$first = Read-Status
if ($first.Out -match 'stopped' -or -not (Has-Key $first)) { Differs "test setup: the first host does not run with the stop key" }
try {
    Use-Second $true
    $r = Step stop stop-proof-on-record
    Want $r 0 'no engine host was found; the stop is on record'
    # Each of these two starts the second host.
    $second = Test-Second 'stop-proof-on-record'
    if ($second.Engine -eq $first.Engine) { Differs "test setup: there is no second host" }
    Use-Second $false
    $s = Read-Status
    if ($s.Engine -ne $first.Engine -or -not (Has-Key $s)) { Differs "the host that runs has no stop key any more" }
    Shut-Down 'shutdown-first-again'
    Use-Second $true
    Shut-Down 'shutdown-on-record'
    $second = Test-Second 'stop-proof-on-record'
    Use-Second $false
    $runs = Wait-Key
    if ($runs.Engine -eq $second.Engine) { Differs "test setup: there is no host that runs" }
    Test-Stop-Key $runs
    Use-Second $true
    $after = Test-Second 'stop-proof-on-record'
    if ($after.Engine -ne $second.Engine) { Differs "the host that started stopped is not there any more" }
    Use-Second $false
    $null = Resume-Yes $runs.State 'resume-on-record'
}
finally {
    Use-Second $true
    Shut-Down 'shutdown-on-record-2'
    Use-Second $false
}
End-Case

# The last case: it leaves the stop on record. Windows can suspend a process
# as a whole through ntdll, which every Windows has.
Start-Case 'stop against a frozen host'
$s = Read-Status
if ($s.Out -match 'stopped') { Differs "the engine was stopped before" }
$engine = $null
if ($s.Engine -ne 0) { $engine = Get-Process -Id $s.Engine -ErrorAction SilentlyContinue }
if (-not $engine) { Differs "the host's process was not found" }
else {
    try {
        $handle = $engine.Handle
        try {
            $status = [Native.Win]::NtSuspendProcess($handle)
            if ($status -ne 0) { Differs ('the host could not be frozen (0x{0:X8})' -f $status) }
            $r = Stop-Timed 'stop-proof-frozen'
            # Read while the host still cannot have written it.
            Test-Record $s.State 'stop-proof-frozen'
        }
        finally { $null = [Native.Win]::NtResumeProcess($handle) }
        Want $r 3 'the stop is on record in '
        Want $r 3 'did not answer within 5 s'
        Want $r 3 'If an agent still acts, '
        Test-Record $s.State 'stop-proof-frozen'
        # The stop did not reach it over its pipe. It looks for a record in the
        # default state folder four times a second.
        Start-Sleep -Seconds 2
        $after = Test-Stopped 'stop-proof-frozen'
        if ($after.Engine -ne $s.Engine) { Differs "another host answered than the one that was frozen" }
    }
    finally {
        $p = Start-Off 'shutdown-frozen' @('serve', '--shutdown')
        $r = End-Off $p 'shutdown-frozen'
        if (-not $engine.WaitForExit(10000)) { Differs "the host did not end"; $engine.Kill() }
    }
}
End-Case

Get-Process notepad, charmap -ErrorAction SilentlyContinue | Stop-Process -Force
& $D serve --shutdown
exit $script:fail
