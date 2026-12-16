; Febeco Browser — Windows Setup Installer (Inno Setup 6)
#ifndef AppVersion
  #define AppVersion "0.8.9"
#endif

#define AppName "Febeco Browser"
#define AppPublisher "Febeco"
#define AppExeName "febeco-browser.exe"

[Setup]
AppId={{8F5E3A2D-9C41-4F7B-A319-FEBEC0000222}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL=https://febeco.app
AppSupportURL=https://febeco.app
AppUpdatesURL=https://febeco.app
DefaultDirName={autopf}\Febeco
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
; Always install machine-wide into Program Files, even over a legacy per-user install.
UsePreviousPrivileges=no
OutputDir=..\releases
OutputBaseFilename=FebecoSetup-{#AppVersion}-x64
SetupIconFile=..\assets\febeco.ico
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\assets\febeco.ico
Compression=lzma2/fast
SolidCompression=no
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ChangesEnvironment=yes
CloseApplications=yes
RestartApplications=yes

[Languages]
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "addtopath"; Description: "Add Febeco CLI (febeco.exe) to PATH"; GroupDescription: "CLI & MCP Integration"
Name: "telemetryoptin"; Description: "익명 성능·모드 개선 참여 (개인정보·URL·계정 정보 미수집)"; GroupDescription: "품질 개선 (선택)"; Flags: unchecked

[Files]
Source: "..\target\release\febeco.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\febeco-browser.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\febeco.ico"; DestDir: "{app}\assets"; Flags: ignoreversion
Source: "..\runtime\*"; DestDir: "{app}\runtime"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\extension\*"; DestDir: "{app}\extension"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\skills\febeco\SKILL.md"; DestDir: "{app}\skills\febeco"; Flags: ignoreversion
Source: "..\crates\febeco-accel\ABI.md"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Dirs]
Name: "{localappdata}\febeco\plugins"

[InstallDelete]
; One launcher only: Pure is picked inside the browser, Pro GPU follows the subscription.
Type: files; Name: "{group}\{#AppName} (Pro GPU).lnk"
Type: files; Name: "{group}\{#AppName} (Pure Mode).lnk"
; The runtime ships as febeco-runtime.exe since 0.8.5.
Type: files; Name: "{app}\runtime\chrome.exe"

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\assets\febeco.ico"; WorkingDir: "{app}"
Name: "{group}\{cm:UninstallProgram,{#AppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\assets\febeco.ico"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\febeco.exe"; Parameters: "settings --telemetry-opt-in true"; Flags: runhidden waituntilterminated; Tasks: telemetryoptin
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[Code]
const
  UserEnvKey = 'Environment';
  SystemEnvKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';

procedure GetEnvTarget(out RootKey: Integer; out SubKey: string);
begin
  if IsAdminInstallMode() then
  begin
    RootKey := HKEY_LOCAL_MACHINE;
    SubKey := SystemEnvKey;
  end
  else
  begin
    RootKey := HKEY_CURRENT_USER;
    SubKey := UserEnvKey;
  end;
end;

procedure AddToPath(Dir: string);
var
  RootKey: Integer;
  SubKey, Paths: string;
begin
  GetEnvTarget(RootKey, SubKey);
  if not RegQueryStringValue(RootKey, SubKey, 'Path', Paths) then
    Paths := '';
  if Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Paths) + ';') = 0 then
  begin
    if (Paths <> '') and (Paths[Length(Paths)] <> ';') then
      Paths := Paths + ';';
    Paths := Paths + Dir;
    RegWriteExpandStringValue(RootKey, SubKey, 'Path', Paths);
  end;
end;

procedure RemoveFromPath(Dir: string);
var
  RootKey: Integer;
  SubKey, Paths, UpperPaths, Target: string;
  P: Integer;
begin
  GetEnvTarget(RootKey, SubKey);
  if not RegQueryStringValue(RootKey, SubKey, 'Path', Paths) then
    Exit;
  UpperPaths := ';' + Uppercase(Paths) + ';';
  Target := ';' + Uppercase(Dir) + ';';
  P := Pos(Target, UpperPaths);
  if P > 0 then
  begin
    Delete(Paths, P, Length(Dir) + 1);
    if (Length(Paths) > 0) and (Paths[Length(Paths)] = ';') then
      Delete(Paths, Length(Paths), 1);
    RegWriteExpandStringValue(RootKey, SubKey, 'Path', Paths);
  end;
end;

function LegacyUserDir(): string;
begin
  Result := ExpandConstant('{localappdata}\Febeco');
end;

function IsLegacyUserDir(Dir: string): Boolean;
begin
  Result := CompareText(RemoveBackslashUnlessRoot(Dir), RemoveBackslashUnlessRoot(LegacyUserDir())) = 0;
end;

procedure InitializeWizard();
begin
  // 0.6.x was installed per-user into %LOCALAPPDATA%\Febeco under the same AppId, so
  // Inno's UsePreviousAppDir would put an admin install back into the user's data
  // folder (profile, vault, settings). Move admin installs to Program Files instead;
  // this also runs for the updater's /SILENT installs.
  if IsAdminInstallMode() and IsLegacyUserDir(WizardForm.DirEdit.Text) then
    WizardForm.DirEdit.Text := ExpandConstant('{autopf}\Febeco');
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
begin
  if (CurStep = ssPostInstall) then
  begin
    if WizardIsTaskSelected('addtopath') then
      AddToPath(ExpandConstant('{app}'));
    // Clean up legacy per-user binaries/runtime, uninstaller and its Apps & features
    // entry (it would list Febeco Browser twice) when installing into Program Files,
    // while strictly preserving user profile, vault, settings.json, and plugins.
    // Never run it when {app} itself is the legacy folder: it would delete the
    // binaries that were just installed (0.8.3 "CreateProcess failed; code 2").
    if IsAdminInstallMode() and not IsLegacyUserDir(ExpandConstant('{app}')) then
      Exec('powershell.exe',
        '-NoProfile -WindowStyle Hidden -Command "$d = Join-Path $env:LOCALAPPDATA ''febeco''; if (Test-Path $d) { Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $d ''febeco.exe''),(Join-Path $d ''febeco-browser.exe''); Remove-Item -Recurse -Force -ErrorAction SilentlyContinue (Join-Path $d ''runtime''); Remove-Item -Recurse -Force -ErrorAction SilentlyContinue (Join-Path $env:APPDATA ''Microsoft\Windows\Start Menu\Programs\Febeco Browser''); Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path ([Environment]::GetFolderPath(''Desktop'')) ''Febeco Browser.lnk''); Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $d ''unins000.exe''),(Join-Path $d ''unins000.dat''),(Join-Path $d ''unins000.msg''); Remove-Item -Force -ErrorAction SilentlyContinue ''HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{8F5E3A2D-9C41-4F7B-A319-FEBEC0000222}_is1'' }"',
        '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end;
end;

function IsFebecoRunning(): Boolean;
var
  ResultCode: Integer;
begin
  Result := False;
  if Exec('powershell.exe',
    '-NoProfile -WindowStyle Hidden -Command "if ((Get-Process febeco,febeco-browser,febeco-runtime -ErrorAction SilentlyContinue) -or (Get-CimInstance Win32_Process -Filter ''Name=''''chrome.exe'''' OR Name=''''msedge.exe'''''' -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -match ''febeco\\profile'' })) { exit 0 } else { exit 1 }"',
    '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
  begin
    Result := (ResultCode = 0);
  end;
end;

procedure StopRunningFebeco();
var
  ResultCode: Integer;
begin
  Exec('powershell.exe',
    '-NoProfile -WindowStyle Hidden -Command "Get-Process febeco,febeco-browser,febeco-runtime -ErrorAction SilentlyContinue | Stop-Process -Force; Get-CimInstance Win32_Process -Filter ''Name=''''chrome.exe'''' OR Name=''''msedge.exe'''''' -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -match ''febeco\\profile'' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }"',
    '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function InitializeSetup(): Boolean;
var
  Msg: string;
begin
  Result := True;
  if IsFebecoRunning() then
  begin
    if WizardSilent() then
    begin
      StopRunningFebeco();
    end
    else
    begin
      Msg := 'Febeco Browser가 현재 실행 중입니다.' + #13#10 + #13#10 +
             '기존 브라우저를 종료하고 업데이트를 진행할까요?' + #13#10 +
             '(설치 완료 후 Febeco Browser를 바로 다시 시작할 수 있습니다.)';
      if MsgBox(Msg, mbConfirmation, MB_YESNO) = IDYES then
        StopRunningFebeco()
      else
        Result := False;
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveFromPath(ExpandConstant('{app}'));
end;
