; Inno Setup script for SMM. Built by .github/workflows/build.yml:
;   iscc /DAppVersion=0.1.0 /DSourceExe=..\target\release\smm.exe installer\smm.iss
;
; Per-user install (no admin) into %LOCALAPPDATA%\Programs\smm.
;
; Updating: running a newer setup over an existing install replaces it.
;
; Setup never starts SMM itself (no "Start SMM now", no restart after a silent
; install): the game bugsplats on start when SMM was started by setup (#23).
; The user opens SMM from the Start menu.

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

; No [Run]: setup must never start SMM, not after a normal install and not
; after an in-app update. The game bugsplats on start, for every profile,
; when SMM was started by setup (#23; cause unknown, breaking away from the
; job object didn't help). The user opens SMM from the Start menu.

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
