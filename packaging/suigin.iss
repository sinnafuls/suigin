; Built by package.ps1, which passes Version, NumericVersion, App, Icon, Stage,
; FileList and OutDir.
;
; TestInstall makes a variant for checking on a developer's PC: no registry entry
; and no Start menu shortcut. It is never released.

[Setup]
#ifdef TestInstall
AppId=SuiginTestInstall
CreateUninstallRegKey=no
UsePreviousAppDir=no
OutputBaseFilename=suigin-{#Version}-x64-testsetup
#else
; Never change this: it is how an update finds the copy to replace.
AppId={{7C0B5E2A-3F4D-4E8B-9C1A-5D2E6B8F4A17}
OutputBaseFilename=suigin-{#Version}-x64-setup
#endif
AppName=Suigin
AppVersion={#Version}
AppVerName=Suigin {#Version}
AppPublisher=Suigin contributors
AppPublisherURL=https://github.com/sinnafuls/suigin
VersionInfoVersion={#NumericVersion}
VersionInfoProductName=Suigin
VersionInfoDescription=Suigin setup
DefaultDirName={localappdata}\Programs\Suigin
DisableProgramGroupPage=yes
; Per user. Administrator rights are never asked for.
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile={#Stage}\LICENSE.txt
InfoBeforeFile={#Stage}\NOTICE.txt
SetupIconFile={#Icon}
UninstallDisplayIcon={app}\{#App}
UninstallDisplayName=Suigin
CloseApplications=yes
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
OutputDir={#OutDir}
#ifdef Sign
SignTool=suigin
SignedUninstaller=yes
#endif

[Files]
#include FileList

#ifndef TestInstall
[Icons]
Name: "{autoprograms}\Suigin"; Filename: "{app}\{#App}"
#endif

[Run]
Filename: "{app}\{#App}"; Description: "Start Suigin"; Flags: nowait postinstall skipifsilent
; The updater installs silently and asks for the app to be started again.
Filename: "{app}\{#App}"; Flags: nowait; Check: Relaunch

[Messages]
ConfirmUninstall=Remove %1? Your accounts are kept: the folder %%LOCALAPPDATA%%\suigin is not deleted.
UninstalledAll=%1 was removed. Your accounts were not deleted. They are still in %%LOCALAPPDATA%%\suigin.

; There is no [UninstallDelete] section on purpose: only installed files go.

[Code]
function Relaunch: Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCH|0}') = '1';
end;

{ The account file lives there; a program in the same folder invites deleting both. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Data, Target: String;
begin
#ifdef TestInstall
  { Lets the check be tried against a scratch folder instead of the real one. }
  Data := Lowercase(AddBackslash(ExpandConstant('{param:DATADIR|{localappdata}\suigin}')));
#else
  Data := Lowercase(AddBackslash(ExpandConstant('{localappdata}\suigin')));
#endif
  Target := Lowercase(AddBackslash(ExpandConstant('{app}')));
  if Pos(Data, Target) = 1 then
    Result := 'Suigin keeps your accounts in that folder. Choose another one for the program.'
  else
    Result := '';
end;
