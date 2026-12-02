; Inno Setup script for Orbit. Per-user install: no administrator rights, nothing under HKLM.
; Build: ISCC.exe /DAppVersion=0.1.0 installer\orbit.iss  (run from the repository root after
; `cargo build --release`). Output: target\installer\orbit-<version>-setup.exe

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{7E0C1A52-4B8F-4D51-9C3E-0B5F3F6A2D17}
AppName=Orbit
AppVersion={#AppVersion}
AppVerName=Orbit {#AppVersion}
AppPublisher=Vladimir Strycek
AppPublisherURL=https://github.com/VladoPortos/Icorbit
AppSupportURL=https://github.com/VladoPortos/Icorbit/issues
AppUpdatesURL=https://github.com/VladoPortos/Icorbit/releases
DefaultDirName={localappdata}\Programs\Orbit
DefaultGroupName=Orbit
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
MinVersion=10.0
SourceDir=..
OutputDir=target\installer
OutputBaseFilename=orbit-{#AppVersion}-setup
SetupIconFile=assets\orbit.ico
UninstallDisplayIcon={app}\orbit.exe
UninstallDisplayName=Orbit
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Files]
Source: "target\release\orbit.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Orbit"; Filename: "{app}\orbit.exe"
Name: "{userprograms}\Orbit Settings"; Filename: "{app}\orbit.exe"; Parameters: "--settings"

[Registry]
; Orbit writes this value itself (Settings > Desktop > Launch at sign-in). Remove it on uninstall
; so Windows doesn't try to start a deleted program.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Orbit"; Flags: uninsdeletevalue dontcreatekey

[Run]
Filename: "{app}\orbit.exe"; Description: "Start Orbit"; Flags: nowait postinstall skipifsilent

[Code]
// Ask a running Orbit to quit the normal way (WM_CLOSE), so it saves and puts back the desktop
// icons it may have hidden, then wait for it to exit.
procedure CloseOrbit();
var
  ResultCode, I: Integer;
begin
  for I := 1 to 20 do
  begin
    if not Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM orbit.exe', '', SW_HIDE,
      ewWaitUntilTerminated, ResultCode) then
      Exit;
    // taskkill returns 128 when no process matches: Orbit is gone.
    if ResultCode = 128 then
      Exit;
    Sleep(250);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  CloseOrbit();
  Result := '';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    CloseOrbit();
end;
