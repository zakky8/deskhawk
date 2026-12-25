# Runs four whole tasks through the Windows backend on the runner's desktop.
# Each one is checked by something outside DeskHawk: a file on disk, the
# page's own script, the engine's state after the stop key, the instructions file on disk.
# Usage: windows-tasks.ps1 PATH_TO_DESKHAWK
param([Parameter(Mandatory = $true)][string]$D)

$ErrorActionPreference = 'Continue'
$script:fail = 0
$script:bytes = 0
$script:calls = 0

Add-Type -Namespace Native -Name Task -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern IntPtr FindWindowW(IntPtr cls, string title);
[DllImport("user32.dll")]
public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr wparam, IntPtr lparam);
[DllImport("user32.dll")]
public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
'@

function Step {
    Write-Host ""
    Write-Host "`$ deskhawk $($args -join ' ')"
    $out = (& $D @args 2>&1 | Out-String)
    $code = $LASTEXITCODE
    Write-Host $out.TrimEnd()
    Write-Host "[exit $code]"
    $script:bytes += [Text.Encoding]::UTF8.GetByteCount($out.TrimEnd())
    $script:calls += 1
    return [pscustomobject]@{ Out = $out; Code = $code }
}

# What the task cost an agent to read: the replies of its commands, in bytes.
function Cost([string]$task) {
    Write-Host "cost of ${task}: $($script:calls) commands, $($script:bytes) bytes of replies"
    $script:bytes = 0
    $script:calls = 0
}

function Bad([string]$why) {
    Write-Host "FAILED: $why"
    $script:fail = 1
}

# The ref of the first control in `find` output whose line matches.
function Ref-Of([string]$out, [string]$pattern) {
    foreach ($line in ($out -split "`n")) {
        if ($line -match $pattern -and $line -match '^\s+(e\d+) ') { return $Matches[1] }
    }
    return $null
}

function Find-Box([string]$title) {
    for ($i = 0; $i -lt 100; $i++) {
        $h = [Native.Task]::FindWindowW([IntPtr]::Zero, $title)
        if ($h -ne [IntPtr]::Zero) { return $h }
        Start-Sleep -Milliseconds 200
    }
    return [IntPtr]::Zero
}

# ---- 1. Save a file through Notepad's Save As dialog ----
Write-Host "`n===== task 1: save a file through the Save As dialog"
$saved = Join-Path $PWD 'deskhawk-task.txt'
Remove-Item $saved -ErrorAction SilentlyContinue
$r = Step act open notepad
if ($r.Code -ne 0) { Bad "open notepad failed" }
$r = Step wait window Notepad --timeout 15000
$r = Step act focus Notepad then type 'saved by deskhawk' then key ctrl+s
$r = Step wait window 'Save As' --timeout 15000
if ($r.Code -ne 0) { Bad "the Save As dialog did not open" }
$f = Step find 'File name' --window 'Save As'
# While Notepad opens the dialog it can leave the read of the step before
# unanswered. The reply then says to try again, as an agent would. Each try
# counts in the cost below.
for ($i = 0; $i -lt 3 -and $f.Out -match '(?m)^error timeout'; $i++) {
    Start-Sleep -Seconds 1
    $f = Step find 'File name' --window 'Save As'
}
$name = Ref-Of $f.Out '(edit|combobox) "File name:?".* set'
$b = Step find Save --window 'Save As' --role button
$save = Ref-Of $b.Out 'button "Save"'
Write-Host "refs: file name=$name save=$save"
if ($name -and $save) {
    $r = Step act set $name $saved then invoke $save
    if ($r.Code -ne 0) { Bad "set and invoke in the dialog failed" }
    $r = Step wait window 'Save As' --gone --timeout 15000
}
else { Bad "the dialog's file name field or Save button was not found" }
Start-Sleep -Seconds 1
if (Test-Path $saved) {
    $text = (Get-Content $saved -Raw)
    Write-Host "the file on disk holds: $text"
    if ($text -notmatch '^saved by deskhawk\s*$') { Bad "the saved file does not hold the typed text" }
}
else { Bad "no file was saved" }
Get-Process notepad -ErrorAction SilentlyContinue | Stop-Process -Force

Cost 'the Save As task'

# ---- 2. Fill a form on a web page in Edge ----
Write-Host "`n===== task 2: fill a form on a web page"
$page = Join-Path $PWD 'deskhawk-task.html'
@'
<!doctype html>
<html><head><meta charset="utf-8"><title>DeskHawk task page</title></head>
<body>
<h1>Order form</h1>
<label for="q">Quantity</label>
<input id="q" type="text">
<button onclick="document.getElementById('out').textContent = 'Total: ' + (parseInt(document.getElementById('q').value, 10) * 7)">Work out total</button>
<p id="out">Total: none</p>
</body></html>
'@ | Set-Content -Path $page -Encoding utf8
$edge = @("${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe", "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe") |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $edge) { Bad "Edge is not installed on this runner" }
else {
    $edgeData = Join-Path $PWD 'edge-profile'
    Start-Process -FilePath $edge -ArgumentList '--no-first-run', '--no-default-browser-check', "--user-data-dir=`"$edgeData`"", '--new-window', "`"$page`""
    $r = Step wait window 'DeskHawk task page' --timeout 30000
    if ($r.Code -ne 0) { Bad "the page's window did not open" }
    # A browser builds its accessibility tree when it is first asked for it.
    $field = $null
    for ($i = 0; $i -lt 10 -and -not $field; $i++) {
        $f = Step find Quantity --window 'DeskHawk task page'
        $field = Ref-Of $f.Out 'edit "Quantity"'
        if (-not $field) { Start-Sleep -Seconds 2 }
    }
    $b = Step find 'Work out total' --window 'DeskHawk task page'
    $button = Ref-Of $b.Out 'button "Work out total"'
    Write-Host "refs: quantity=$field button=$button"
    if ($field -and $button) {
        $r = Step act set $field 6 then invoke $button
        if ($r.Code -ne 0) { Bad "set and invoke on the page failed" }
        $r = Step wait text 'Total: 42' --window 'DeskHawk task page' --timeout 15000
        if ($r.Code -ne 0) { Bad "the page did not show Total: 42" }
    }
    else { Bad "the page's field or button was not found" }
    Get-Process msedge -ErrorAction SilentlyContinue | Stop-Process -Force
}

Cost 'the web form task'

# ---- 3. The stop key, and the question box that lifts the stop ----
Write-Host "`n===== task 3: the stop key"
$s = Step status
if ($s.Out -notmatch 'stop_key') { Bad "the stop key is not active on this runner" }
Start-Process notepad
$r = Step wait window Notepad --timeout 15000
# Ctrl+Alt+Shift+X, pressed from outside DeskHawk.
foreach ($vk in 0x11, 0x12, 0x10, 0x58) { [Native.Task]::keybd_event($vk, 0, 0, [UIntPtr]::Zero) }
foreach ($vk in 0x58, 0x10, 0x12, 0x11) { [Native.Task]::keybd_event($vk, 0, 2, [UIntPtr]::Zero) }
Start-Sleep -Seconds 2
$s = Step status
if ($s.Out -notmatch '(?m)^stopped:') { Bad "the stop key did not stop the engine" }
$r = Step act focus Notepad then key a
if ($r.Code -eq 0 -or $r.Out -notmatch 'stopped') { Bad "a step ran after the stop" }

function Resume-With([int]$button, [string]$name) {
    $p = Start-Process -FilePath $D -ArgumentList 'resume' -NoNewWindow -PassThru `
        -RedirectStandardOutput "$name.out.txt" -RedirectStandardError "$name.err.txt"
    $null = $p.Handle
    $box = Find-Box 'DeskHawk: let agents use this PC again?'
    if ($box -eq [IntPtr]::Zero) { Bad "the resume box did not appear"; if (-not $p.HasExited) { $p.Kill() }; return '' }
    # 6 is Yes, 7 is No. A Yes in the first second does nothing.
    if ($button -eq 6) { Start-Sleep -Seconds 2 }
    $null = [Native.Task]::PostMessageW($box, 0x0111, [IntPtr]$button, [IntPtr]::Zero)
    if (-not $p.WaitForExit(20000)) { Bad "resume did not end"; $p.Kill() }
    $out = (Get-Content "$name.out.txt", "$name.err.txt" -ErrorAction SilentlyContinue | Out-String)
    Write-Host $out.TrimEnd()
    return $out
}
$out = Resume-With 7 'resume1'
if ($out -notmatch 'still stopped') { Bad "No did not keep the stop" }
$s = Step status
if ($s.Out -notmatch '(?m)^stopped:') { Bad "the engine is not stopped after No" }
# After a No the question is not put again for 30 seconds.
Start-Sleep -Seconds 31
$out = Resume-With 6 'resume2'
if ($out -notmatch '(?m)^resumed') { Bad "Yes did not lift the stop" }
$s = Step status
if ($s.Out -notmatch '(?m)^capabilities:.* stop_key\b') { Bad "the host that resume started has no stop key" }
$r = Step act focus Notepad then key a
if ($r.Code -ne 0 -or $r.Out -notmatch 'confirmed') { Bad "a step did not run after the resume" }

# ---- 4. The option that makes an agent prefer the skill ----
# The runner's own home folder stands in for a person's.
Write-Host "`n===== task 4: add and remove the line in the agent's instructions file"
$claude = Join-Path $env:USERPROFILE '.claude'
$file = Join-Path $claude 'CLAUDE.md'
New-Item -ItemType Directory -Path $claude -Force | Out-Null
[IO.File]::WriteAllText($file, "Be brief.`r`n")
$r = Step skill --install claude --prefer
$text = [IO.File]::ReadAllText($file)
if ($text -notmatch 'use the deskhawk skill') { Bad "the line was not added" }
if (-not $text.StartsWith("Be brief.`r`n")) { Bad "the file's own text was lost" }
if ($text -match "[^`r]`n") { Bad "the block did not keep the file's line endings" }
if (-not (Test-Path (Join-Path $claude 'skills\deskhawk\SKILL.md'))) { Bad "the skill was not installed" }
$r = Step skill --install claude --prefer
if ($r.Out -notmatch 'already in') { Bad "a second run did not say the line is there" }
$r = Step skill --install claude --no-prefer
if ([IO.File]::ReadAllText($file) -cne "Be brief.`r`n") { Bad "taking the line out did not give the file back as it was" }
$codex = Join-Path $PWD 'codex-home'
New-Item -ItemType Directory -Path $codex -Force | Out-Null
[IO.File]::WriteAllText((Join-Path $codex 'AGENTS.override.md'), "Use tabs.`n")
$env:CODEX_HOME = $codex
$r = Step skill --install codex --prefer
Remove-Item Env:CODEX_HOME
if (-not (Test-Path (Join-Path $codex 'AGENTS.md')) -or [IO.File]::ReadAllText((Join-Path $codex 'AGENTS.md')) -notmatch 'use the deskhawk skill') { Bad "the line did not go into CODEX_HOME" }
if ($r.Out -notmatch '(?m)^note: Codex reads') { Bad "the override file was not pointed out" }

Get-Process notepad -ErrorAction SilentlyContinue | Stop-Process -Force
& $D serve --shutdown
exit $script:fail
