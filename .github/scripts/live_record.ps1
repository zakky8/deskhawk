# Films the screen of a GitHub-hosted Windows machine for live_run.py: a JPEG
# picture twice a second, named by its time in milliseconds, and only when the
# screen changed. It ends when the file `stop` is in the folder, or after so many
# seconds. The machine has no program that records the screen, and nothing is
# downloaded for it. live_run.py makes one film of the pictures.
param(
    [Parameter(Mandatory = $true)][string]$Folder,
    [int]$Seconds = 420
)

$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    Write-Host 'This films the screen, so it runs only on a machine that GitHub hosts.'
    exit 2
}

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

$codec = [Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq 'image/jpeg' }
$options = New-Object Drawing.Imaging.EncoderParameters 1
$options.Param[0] = New-Object Drawing.Imaging.EncoderParameter ([Drawing.Imaging.Encoder]::Quality), ([long]70)
$area = [Windows.Forms.Screen]::PrimaryScreen.Bounds
$picture = New-Object Drawing.Bitmap $area.Width, $area.Height
$canvas = [Drawing.Graphics]::FromImage($picture)
$md5 = [Security.Cryptography.MD5]::Create()
$last = ''
$clock = [Diagnostics.Stopwatch]::StartNew()

while ($clock.Elapsed.TotalSeconds -lt $Seconds -and -not (Test-Path (Join-Path $Folder 'stop'))) {
    $ms = $clock.ElapsedMilliseconds
    try {
        $canvas.CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size)
        $bytes = New-Object IO.MemoryStream
        $picture.Save($bytes, $codec, $options)
        $sum = [BitConverter]::ToString($md5.ComputeHash($bytes.ToArray()))
        if ($sum -ne $last) {
            [IO.File]::WriteAllBytes((Join-Path $Folder ('{0:d9}.jpg' -f $ms)), $bytes.ToArray())
            $last = $sum
        }
    }
    catch {
        # The screen cannot be read for a moment, for example while it is locked.
    }
    $rest = 500 - ($clock.ElapsedMilliseconds - $ms)
    if ($rest -gt 0) { Start-Sleep -Milliseconds $rest }
}
