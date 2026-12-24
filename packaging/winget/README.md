# The winget package

winget is the package manager of Windows. These files describe DeskHawk for it, filled in for release 0.2.1 as the example. **DeskHawk is not in winget.** Only the owner can send it in.

The three files in `manifests/z/zakky8/deskhawk/0.2.1/` follow version 1.28.0 of the manifest schema, the one that [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs) asked for on 2026-12-24:

| File | What it holds |
|---|---|
| `zakky8.deskhawk.yaml` | The name and the version |
| `zakky8.deskhawk.installer.yaml` | The address of the zip, its SHA-256 and the two programs in it |
| `zakky8.deskhawk.locale.en-US.yaml` | The texts a person sees |

winget unpacks the zip of the release and makes the commands `deskhawk` and `deskhawk-pilot`. Keep both in the list: `deskhawk pilot` looks for the second program next to the first.

## For a new version

1. Copy the folder `0.2.1` and give the copy the new number.
2. In the three files, write the new number wherever 0.2.1 stands. It is also in the paths inside the zip and in the web addresses.
3. In the installer file, set `ReleaseDate` and `InstallerSha256`. Download the zip from the public release and compute its hash:

   ```powershell
   (Get-FileHash deskhawk-0.2.2-windows-x64.zip -Algorithm SHA256).Hash
   ```

   It must be the same as in `SHA256SUMS.txt` of that release. Upper and lower case do not matter.
4. Look at the [pull request template](https://github.com/microsoft/winget-pkgs/blob/master/.github/PULL_REQUEST_TEMPLATE.md) of winget-pkgs. If it asks for a newer schema, change `ManifestVersion` and the first line in all three files.

## Test on Windows

The first command needs a terminal that runs as administrator, once. It allows winget to install from files on the PC.

```powershell
winget settings --enable LocalManifestFiles
```

```powershell
winget validate --manifest packaging\winget\manifests\z\zakky8\deskhawk\0.2.1
```

```powershell
winget install --manifest packaging\winget\manifests\z\zakky8\deskhawk\0.2.1
```

In a new terminal, `deskhawk --version` must print the version and `deskhawk pilot --help` must find the second program. If DeskHawk is also installed in another way, `where.exe deskhawk` shows which one runs.

## The first submission

It is a pull request to microsoft/winget-pkgs from the owner's GitHub account. The rules, read on 2026-12-24:

- One pull request holds one version of one package and no other change. The title is `New package: zakky8.deskhawk version 0.2.1`. No issue is needed first.
- The path in that repository is `manifests/z/zakky8/deskhawk/0.2.1/`. Folders and file names must match the identifier, also in upper and lower case. There was no publisher `zakky8` in it yet.
- The owner must accept Microsoft's Contributor License Agreement when its bot asks. Nobody else can do that.
- The address must be the publisher's own release, over HTTPS, with one address per version. The install must need no answer from a person.
- Several antivirus programs scan the zip, then Microsoft installs it and scans again. After that a moderator reads it.
- If a label asks for an answer, give it within 10 days, or a bot closes the pull request.

**The risk is the scan.** DeskHawk is not code-signed and sends keys and clicks to other apps. A program that a scan flags is refused even when the finding is wrong, and a moderator cannot lift that. The way out is to [report the false finding to Microsoft](https://www.microsoft.com/wdsi/filesubmission) and wait until it is cleared.

A running engine host keeps its program file open. Run `deskhawk serve --shutdown` before an upgrade.

## What was checked

On 2026-12-24, on Linux: the three files are valid against Microsoft's 1.28.0 schemas, the hash is the one of the zip downloaded from the public release, and both programs are at the named places in it. winget itself has not been run on these files.
