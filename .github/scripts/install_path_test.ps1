# Tests the functions of install.ps1: which folder it installs into, how it changes a user PATH, on a registry
# key of its own under HKCU:\Software, how it tells running programs, on a window
# of its own, and which last lines it prints for a version. It never touches the real environment and installs nothing.
#
# The functions are taken out of the text of install.ps1 by PowerShell's own
# parser, and only they are run. So the installer needs no switch for tests,
# and no mistake here can start an install.
#
# Usage: install_path_test.ps1 [PATH_TO_INSTALL_PS1]
param([string]$Script = (Join-Path $PSScriptRoot '..\..\install.ps1'))

$ErrorActionPreference = 'Stop'

$problems = $null
$tree = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path -LiteralPath $Script).ProviderPath, [ref]$null, [ref]$problems)
if ($problems) { Write-Host "FAIL  $Script does not parse: $($problems[0].Message)"; exit 1 }
$functions = $tree.FindAll({ $args[0] -is [Management.Automation.Language.FunctionDefinitionAst] }, $false)
foreach ($name in 'Get-InstallFolder', 'Add-FolderToPath', 'Send-EnvironmentChange', 'Get-NextLines') {
    if ($functions.Name -notcontains $name) { Write-Host "FAIL  $Script has no function $name"; exit 1 }
}
foreach ($function in $functions) { . ([scriptblock]::Create($function.Extent.Text)) }

function Assert-Same($What, $Want, $Got) {
    if ($Want -cne $Got) {
        Write-Host "FAIL  $What"
        Write-Host "  wanted: $Want"
        Write-Host "  got:    $Got"
        exit 1
    }
}

# Puts $Before into the key ($null: no value at all), adds the folder, and
# compares what is stored then, unexpanded, with $After.
function Test-Path-Value($What, $Before, $Kind, $After, $KindAfter, $Folder = $ours) {
    $key.DeleteValue('Path', $false)
    if ($null -ne $Before) { $key.SetValue('Path', $Before, $Kind) }
    $added = Add-FolderToPath $Folder $key
    Assert-Same "$What (the value)" $After $key.GetValue('Path', $null, 'DoNotExpandEnvironmentNames')
    Assert-Same "$What (its kind)" $KindAfter "$($key.GetValueKind('Path'))"
    Assert-Same "$What (the answer)" ($Before -cne $After) $added
    Write-Host "ok    $What"
}

$ours = Join-Path $env:LOCALAPPDATA 'Programs\DeskHawk'
$short = '%LOCALAPPDATA%\Programs\DeskHawk'
$unknown = 'C:\%deskhawk-no-such-name%\x'
$long = (1..400 | ForEach-Object { "C:\a folder with a long name\number $_" }) -join ';'
$subkey = 'Software\deskhawk-path-test-' + [Guid]::NewGuid().ToString('N')
$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($subkey)
try {
    Test-Path-Value 'a %NAME% entry stays unexpanded' '%USERPROFILE%\x;C:\a' ExpandString "%USERPROFILE%\x;C:\a;$ours" ExpandString
    Test-Path-Value 'a plain value keeps its kind' 'C:\a;C:\b' String "C:\a;C:\b;$ours" String
    Test-Path-Value 'an expanding value without a name keeps its kind' 'C:\a' ExpandString "C:\a;$ours" ExpandString
    Test-Path-Value 'a plain value with a %NAME% keeps its kind' '%USERPROFILE%\x' String "%USERPROFILE%\x;$ours" String
    Test-Path-Value 'a plain value keeps its kind when our folder has a %NAME%' 'C:\a' String "C:\a;$unknown" String $unknown
    Test-Path-Value 'a lone % is not a name' 'C:\50%;C:\20%' String "C:\50%;C:\20%;$ours" String
    Test-Path-Value 'an empty value' '' ExpandString $ours ExpandString
    Test-Path-Value 'a missing value' $null $null $ours String

    $there = "%USERPROFILE%\x;$ours;C:\b"
    Test-Path-Value 'there already' $there ExpandString $there ExpandString
    $there = "C:\a;$short"
    Test-Path-Value 'there already, unexpanded' $there ExpandString $there ExpandString
    Test-Path-Value 'unexpanded in a plain value, where Windows does not find it' $there String "$there;$ours" String
    $there = "C:\a;$ours"
    Test-Path-Value 'there already, and we name it unexpanded' $there ExpandString $there ExpandString $short
    $there = "C:\a;$($ours.ToUpperInvariant())"
    Test-Path-Value 'there already, in another case' $there String $there String
    $there = "C:\a;$ours\;C:\b"
    Test-Path-Value 'there already, with a trailing backslash' $there String $there String
    $there = "C:\a;$ours"
    Test-Path-Value 'there already, and we name it with a trailing backslash' $there String $there String "$ours\"
    $there = "C:\a;$unknown"
    Test-Path-Value 'there already, with a %NAME% that Windows does not know' $there String $there String $unknown
    Test-Path-Value 'a folder that only begins like ours' "$ours-old;$ours\bin" String "$ours-old;$ours\bin;$ours" String

    Test-Path-Value 'a trailing semicolon' 'C:\a;' String "C:\a;$ours" String
    Test-Path-Value 'empty parts' ';C:\a;;C:\b;;' String ";C:\a;;C:\b;;$ours" String
    Test-Path-Value "a long value ($($long.Length) characters)" $long ExpandString "$long;$ours" ExpandString

    $key.SetValue('Path', [byte[]](1, 2, 3), 'Binary')
    Assert-Same 'a value that is not text (the answer)' $false (Add-FolderToPath $ours $key 3> $null)
    Assert-Same 'a value that is not text (the value)' '1 2 3' "$($key.GetValue('Path'))"
    Write-Host 'ok    a value that is not text is left alone'

    # The message goes to one window of this test, not to the running programs.
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PathTestWindow {
    delegate IntPtr Proc(IntPtr window, uint message, IntPtr wparam, IntPtr lparam);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr CreateWindowExW(uint ex, string cls, string title, uint style, int x, int y, int w, int h, IntPtr parent, IntPtr menu, IntPtr instance, IntPtr param);
    [DllImport("user32.dll")]
    static extern IntPtr SetWindowLongPtrW(IntPtr window, int index, Proc proc);
    [DllImport("user32.dll")]
    public static extern bool DestroyWindow(IntPtr window);
    [DllImport("user32.dll")]
    static extern IntPtr DefWindowProcW(IntPtr window, uint message, IntPtr wparam, IntPtr lparam);
    static readonly Proc Kept = Handle;
    public static string Heard = "";
    static IntPtr Handle(IntPtr window, uint message, IntPtr wparam, IntPtr lparam) {
        if (message == 0x1a) Heard += "WM_SETTINGCHANGE " + Marshal.PtrToStringUni(lparam);
        return DefWindowProcW(window, message, wparam, lparam);
    }
    public static IntPtr Open() {
        // -3: a window for messages only, never shown. -4: its procedure.
        IntPtr window = CreateWindowExW(0, "STATIC", "", 0, 0, 0, 0, 0, new IntPtr(-3), IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);
        SetWindowLongPtrW(window, -4, Kept);
        return window;
    }
}
'@
    $window = [PathTestWindow]::Open()
    function Add-Type { throw 'no compiler' }
    Assert-Same 'a message that cannot be made (the answer)' $false (Send-EnvironmentChange $window)
    Remove-Item function:Add-Type
    Write-Host 'ok    a message that cannot be made'
    $sent = Send-EnvironmentChange $window
    Assert-Same 'the message to running programs' 'WM_SETTINGCHANGE Environment' ([PathTestWindow]::Heard)
    Assert-Same 'the message to running programs (the answer)' $true $sent
    Write-Host 'ok    the message to running programs'
    [void][PathTestWindow]::DestroyWindow($window)
    Assert-Same 'a message that Windows does not take (the answer)' $false (Send-EnvironmentChange $window)
    Write-Host 'ok    a message that Windows does not take'

    Assert-Same 'the folder without -Dir' $ours (Get-InstallFolder '')
    Write-Host 'ok    the folder without -Dir'
    Assert-Same 'the folder for a -Dir with a %NAME%' $ours (Get-InstallFolder $short)
    Write-Host 'ok    the folder for a -Dir with a %NAME%'
    Assert-Same 'the folder for a -Dir with an unknown %NAME%' $unknown (Get-InstallFolder $unknown)
    Write-Host 'ok    the folder for a -Dir with an unknown %NAME%'
    Assert-Same 'the folder for a plain -Dir' 'D:\a b\x' (Get-InstallFolder 'D:\a b\x')
    Write-Host 'ok    the folder for a plain -Dir'

    $old = "Next: 'deskhawk status', then 'deskhawk skill --install claude' (or codex)."
    foreach ($version in '0.0.9', '0.1.0', '0.1.6') {
        Assert-Same "the last line for $version" $old ((Get-NextLines $version) -join '|')
        Write-Host "ok    the last line for $version"
    }
    foreach ($version in '0.2.0', '0.2.1', '0.10.0', '1.0.0', '1.0.1', '10.1.0') {
        $lines = @(Get-NextLines $version)
        Assert-Same "the last lines for $version (how many)" 2 $lines.Count
        Assert-Same "the last lines for $version (the first)" $true $lines[0].StartsWith("Next: 'deskhawk demo' ")
        Assert-Same "the last lines for $version (the second)" "Then: 'deskhawk skill --install claude' (or codex)." $lines[1]
        Write-Host "ok    the last lines for $version"
    }
}
finally {
    $key.Dispose()
    [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($subkey, $false)
}
Write-Host "All checks passed (PowerShell $($PSVersionTable.PSVersion))"
