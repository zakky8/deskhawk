# Tests how install.ps1 changes a user PATH, on a registry key of its own under
# HKCU:\Software. It never touches the real environment and installs nothing.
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
foreach ($name in 'Add-FolderToPath', 'Send-EnvironmentChange') {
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
$long = (1..400 | ForEach-Object { "C:\a folder with a long name\number $_" }) -join ';'
$subkey = 'Software\deskhawk-path-test-' + [Guid]::NewGuid().ToString('N')
$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($subkey)
try {
    Test-Path-Value 'a %NAME% entry stays unexpanded' '%USERPROFILE%\x;C:\a' ExpandString "%USERPROFILE%\x;C:\a;$ours" ExpandString
    Test-Path-Value 'a plain value keeps its kind' 'C:\a;C:\b' String "C:\a;C:\b;$ours" String
    Test-Path-Value 'an expanding value without a name keeps its kind' 'C:\a' ExpandString "C:\a;$ours" ExpandString
    Test-Path-Value 'a plain value with a %NAME% becomes expanding' '%USERPROFILE%\x' String "%USERPROFILE%\x;$ours" ExpandString
    Test-Path-Value 'a lone % is not a name' 'C:\50%;C:\20%' String "C:\50%;C:\20%;$ours" String
    Test-Path-Value 'an empty value' '' ExpandString $ours ExpandString
    Test-Path-Value 'a missing value' $null $null $ours String

    $there = "%USERPROFILE%\x;$ours;C:\b"
    Test-Path-Value 'there already' $there ExpandString $there ExpandString
    $there = "C:\a;$short"
    Test-Path-Value 'there already, unexpanded' $there ExpandString $there ExpandString
    Test-Path-Value 'unexpanded in a plain value, where Windows does not find it' $there String "$there;$ours" ExpandString
    $there = "C:\a;$ours"
    Test-Path-Value 'there already, and we name it unexpanded' $there ExpandString $there ExpandString $short
    $there = "C:\a;$($ours.ToUpperInvariant())"
    Test-Path-Value 'there already, in another case' $there String $there String
    $there = "C:\a;$ours\;C:\b"
    Test-Path-Value 'there already, with a trailing backslash' $there String $there String
    $there = "C:\a;$ours"
    Test-Path-Value 'there already, and we name it with a trailing backslash' $there String $there String "$ours\"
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
    Send-EnvironmentChange ([PathTestWindow]::Open())
    Assert-Same 'the message to running programs' 'WM_SETTINGCHANGE Environment' ([PathTestWindow]::Heard)
    Write-Host 'ok    the message to running programs'
}
finally {
    $key.Dispose()
    [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($subkey, $false)
}
Write-Host "All checks passed (PowerShell $($PSVersionTable.PSVersion))"
