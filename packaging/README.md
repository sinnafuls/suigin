# Packaging

```powershell
powershell -File packaging\package.ps1
```

This builds the release programs (with the C runtime linked in) and writes to `target\package`:

- `suigin-<version>-x64-portable.zip`
- `suigin-<version>-x64-setup.exe`
- `update.json`, which the release workflow signs, and `SHA256SUMS.txt`

The version is `ram-app`'s. It needs Inno Setup 6; pass `-Iscc <path to ISCC.exe>` if it is not installed in the
usual place. `-BuildOnly` compiles and stops. `-SkipBuild -BinDir <folder>` packages programs that are already
built, without cargo; the release workflow signs in that phase only.

## Files

[files.psd1](files.psd1) is the only list of what ships. Add a new program or licence there. A listed file that is
missing stops the build, and the message names every missing one.

## Installer: Inno Setup

- The release workflow downloads the version pinned by SHA-256 in `.github/scripts/get-tool.ps1`, not whatever the
  runner image has.
- A per-user install without administrator rights is one directive, and the uninstaller removes only what was
  installed.
- It has silent switches for the updater and a portable mode for trying it without installing it.

NSIS would need more hand-written script for the same, and WiX builds MSI packages, where per-user installs are
awkward.

The program goes to `%LOCALAPPDATA%\Programs\Suigin`. Accounts live in `%LOCALAPPDATA%\suigin`; the uninstaller
never deletes that folder and says so, and setup refuses to install into it.

## Testing the installer

`-TestInstaller` also builds `suigin-<version>-x64-testsetup.exe`, which writes no uninstall registry entry and no
Start menu shortcut, so it can be installed into a scratch folder and removed again. It is not released.

```powershell
.\suigin-0.1.0-x64-testsetup.exe /VERYSILENT /CURRENTUSER /DIR=C:\path\to\scratch
C:\path\to\scratch\unins000.exe /VERYSILENT
```

## Signing

Everything works unsigned. With `WINDOWS_CERTIFICATE_BASE64` (a `.pfx`) and `WINDOWS_CERTIFICATE_PASSWORD` set, the
programs, the installer and the uninstaller are Authenticode-signed. That path has not been run: there is no
certificate.
