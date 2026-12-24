# The winget package

These files describe DeskHawk 0.2.0 for winget, the package manager of Windows. They follow version 1.28.0 of the manifest schema. DeskHawk is not in winget yet: the owner of the project sends them in, as step 4 below says.

The folder has the same path as in [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs), the public list that `winget install` reads:

| File in `manifests/z/zakky8/DeskHawk/0.2.0/` | What it holds |
|---|---|
| `zakky8.DeskHawk.yaml` | The name and the version |
| `zakky8.DeskHawk.installer.yaml` | The download address, its SHA-256 and the two programs in the zip |
| `zakky8.DeskHawk.locale.en-US.yaml` | The texts that a person sees |

Two values in the installer file are placeholders. They start with `FILL-IN`, and `winget validate` must refuse the files until both are filled. The manifests install the zip of the release as it is: no installer runs, and winget makes the commands `deskhawk` and `deskhawk-pilot`.

Run every command below in PowerShell on Windows, in the root folder of this repository.

## 1. Fill in the address and the hash

This block downloads the Windows zip of the release, compares it with `SHA256SUMS.txt` and writes both values into the file. If the two differ, it says so and changes nothing.

```powershell
$v = '0.2.0'
$file = "packaging/winget/manifests/z/zakky8/DeskHawk/$v/zakky8.DeskHawk.installer.yaml"
$zip = "deskhawk-$v-windows-x64.zip"
$from = "https://github.com/zakky8/deskhawk/releases/download/v$v"
Invoke-WebRequest "$from/$zip" -OutFile "$env:TEMP/$zip" -UseBasicParsing
Invoke-WebRequest "$from/SHA256SUMS.txt" -OutFile "$env:TEMP/SHA256SUMS.txt" -UseBasicParsing
$hash = (Get-FileHash "$env:TEMP/$zip" -Algorithm SHA256).Hash
$sums = (Get-Content "$env:TEMP/SHA256SUMS.txt") -match [regex]::Escape($zip)
if ("$sums" -eq "$hash  $zip") {
    $text = (Get-Content $file -Raw).Replace('FILL-IN-THE-DOWNLOAD-ADDRESS-OF-THE-WINDOWS-ZIP', "$from/$zip").Replace('FILL-IN-THE-SHA256-OF-THE-WINDOWS-ZIP', $hash)
    Set-Content $file $text -NoNewline -Encoding ascii
    "Filled in: $hash"
} else {
    "Nothing changed: the zip is not the one in SHA256SUMS.txt"
}
```

The published 0.2.0 has these values (read 2026-12-24):

- Address: `https://github.com/zakky8/deskhawk/releases/download/v0.2.0/deskhawk-0.2.0-windows-x64.zip`
- SHA-256: `B4E2C3E4327115BC0162A034D06534C21B983E8466E13EB641974ECC8BD77FCC`

## 2. Validate

```powershell
winget validate --manifest packaging/winget/manifests/z/zakky8/DeskHawk/0.2.0
```

## 3. Try it on your PC

The first command needs a PowerShell window that runs as administrator, and is needed only once. It allows winget to install from files on your PC.

```powershell
winget settings --enable LocalManifestFiles
```

```powershell
winget install --manifest packaging/winget/manifests/z/zakky8/DeskHawk/0.2.0
```

Open a new terminal, then check that `deskhawk --version` prints 0.2.0 and that `deskhawk pilot --help` finds the second program. If you have DeskHawk from the install script or from Scoop too, `where.exe deskhawk` shows which one runs. Take the test copy away with `winget uninstall --manifest packaging/winget/manifests/z/zakky8/DeskHawk/0.2.0`.

## 4. Submit

A submission is a pull request to microsoft/winget-pkgs. You need a GitHub account.

1. Open <https://github.com/microsoft/winget-pkgs> and select **Fork**.
2. Get the part of your fork that you need. The whole repository is very large.

   ```powershell
   git clone --filter=blob:none --no-checkout https://github.com/zakky8/winget-pkgs ../winget-pkgs
   git -C ../winget-pkgs sparse-checkout set manifests/z/zakky8
   git -C ../winget-pkgs checkout
   ```

3. Copy the filled files into it and push them on a branch of their own.

   ```powershell
   git -C ../winget-pkgs checkout -b deskhawk-0.2.0
   Copy-Item packaging/winget/manifests ../winget-pkgs -Recurse -Force
   git -C ../winget-pkgs add manifests/z/zakky8
   git -C ../winget-pkgs commit -m "New package: zakky8.DeskHawk version 0.2.0"
   git -C ../winget-pkgs push -u origin deskhawk-0.2.0
   ```

4. On GitHub, open a pull request from that branch into microsoft/winget-pkgs. One pull request holds one version of one package.

Automatic checks install the package and scan it with antivirus programs. Then a moderator reads it. The programs are not code-signed. If a scan stops the pull request, its label and Microsoft's [page on submissions](https://learn.microsoft.com/en-us/windows/package-manager/package/repository) say what to do next. When a label asks for an answer, give it within 10 days, or a bot closes the pull request.

When it is merged, this works for everybody:

```powershell
winget install zakky8.DeskHawk
```

## For the next version

1. Copy the folder `0.2.0`, give the copy the new number and write that number wherever the three files say 0.2.0. It is in the paths inside the zip too.
2. Put the two placeholders back into the installer file.
3. Do steps 1 to 4 again with the new number.

An engine host that runs keeps its program file open. Before an upgrade, run `deskhawk serve --shutdown`.

## What was checked

On 2026-12-24 the three files were checked on Linux against Microsoft's 1.28.0 schemas. With the two values filled in they are valid; with the placeholders the installer file is refused. The block in step 1 was run in PowerShell 7 on Linux against the published release, and both paths in the zip exist. `winget` itself was not run, so nobody has installed DeskHawk with these files yet.
