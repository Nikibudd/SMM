; Inno Setup script for SMM. Built by .github/workflows/build.yml:
;   iscc /DAppVersion=0.1.0 /DSourceExe=..\target\release\smm.exe installer\smm.iss
;
; Per-user install (no admin) into %LOCALAPPDATA%\Programs\smm.
;
; Updating: running a newer setup over an existing install replaces it. For
; in-app updates, run it with /VERYSILENT /SUPPRESSMSGBOXES /NORESTART: it
; closes the running app, installs, and starts the new version.

#ifndef AppVersion
  #define AppVersion "0.0.0-dev"
#endif
#ifndef NumericVersion
  #define NumericVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\target\release\smm.exe"
#endif
#ifndef OutputName
  #define OutputName "smm-setup"
#endif

[Setup]
; Never change AppId: it's how setup recognises an existing install.
AppId={{B18FBA47-070B-4D53-A126-7255FCFBB847}
AppName=Scrap Mechanic Mod Manager
AppVersion={#AppVersion}
AppVerName=Scrap Mechanic Mod Manager {#AppVersion}
AppPublisher=Nikibudd
AppPublisherURL=https://github.com/Nikibudd/SMM
AppSupportURL=https://github.com/Nikibudd/SMM/issues
AppUpdatesURL=https://github.com/Nikibudd/SMM/releases
VersionInfoVersion={#NumericVersion}
DefaultDirName={localappdata}\Programs\smm
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
OutputDir=..\dist
OutputBaseFilename={#OutputName}
UninstallDisplayName=Scrap Mechanic Mod Manager
UninstallDisplayIcon={app}\smm.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
SetupMutex=SmmSetup
CloseApplications=no

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "smm.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Scrap Mechanic Mod Manager"; Filename: "{app}\smm.exe"; Comment: "Enable and disable Scrap Mechanic mods"

[Run]
Filename: "{app}\smm.exe"; Description: "Start SMM now"; Flags: nowait postinstall skipifsilent
; Silent installs are updates started from the app: bring it back up.
Filename: "{app}\smm.exe"; Flags: nowait; Check: WizardSilent

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM smm.exe"; Flags: runhidden; RunOnceId: "CloseSmm"

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM smm.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(500);
  Result := '';
end;
