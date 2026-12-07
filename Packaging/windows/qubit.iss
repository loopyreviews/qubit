; Per-user Qubit installer (Inno Setup 6). scripts\bundle-windows.ps1 passes AppVersion, SourceDir
; (the built Qubit folder), OutDir and Icon. The wizard art beside this file comes from
; scripts/installer-art.py, one BMP per DPI scale; Inno Setup picks the closest.
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{5B7E3C2A-9D41-4F6B-8E2C-1A7D0C3F9B64}
AppName=Qubit
AppVersion={#AppVersion}
AppVerName=Qubit {#AppVersion}
AppPublisher=Loopy
AppPublisherURL=https://usequbit.app
AppSupportURL=https://usequbit.app
VersionInfoVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\Qubit
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
DisableWelcomePage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir={#OutDir}
OutputBaseFilename=Qubit-{#AppVersion}-windows-x64-setup
SetupIconFile={#Icon}
UninstallDisplayIcon={app}\Qubit.exe
UninstallDisplayName=Qubit
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; The side panel shows on the finish page (the welcome page stays off to keep the install short),
; the small logo in the header while it installs.
WizardImageFile=wizard-100.bmp,wizard-125.bmp,wizard-150.bmp,wizard-175.bmp,wizard-200.bmp,wizard-225.bmp,wizard-250.bmp
WizardSmallImageFile=wizard-small-100.bmp,wizard-small-125.bmp,wizard-small-150.bmp,wizard-small-175.bmp,wizard-small-200.bmp,wizard-small-225.bmp,wizard-small-250.bmp
CloseApplications=yes
RestartApplications=no
ChangesEnvironment=yes

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{userprograms}\Qubit"; Filename: "{app}\Qubit.exe"; AppUserModelID: "app.tryloopy.qubit"

[Run]
Filename: "{app}\Qubit.exe"; Description: "Open Qubit"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: filesandordirs; Name: "{app}"

[Code]
// The app adds {app}\bin to the user's Path when you install the `qubit` command; take it back out.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Path, Bin: string;
  P: Integer;
begin
  if CurUninstallStep <> usPostUninstall then exit;
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then exit;
  Bin := ExpandConstant('{app}\bin');
  P := Pos(';' + Lowercase(Bin) + ';', ';' + Lowercase(Path) + ';');
  if P = 0 then exit;
  Delete(Path, P, Length(Bin) + 1);
  if (Length(Path) > 0) and (Path[Length(Path)] = ';') then Delete(Path, Length(Path), 1);
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path);
end;
