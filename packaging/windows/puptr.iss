; Inno Setup 6 installer for puptr (Windows 11 x64, WinGet-compatible)
; Build via: ISCC.exe /DAppVersion=0.2.2 /DSourceDir=..\..\target\release /DOutputDir=..\..\dist packaging\windows\puptr.iss

#ifndef AppVersion
  #define AppVersion "0.2.2"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\target\release"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

[Setup]
AppId={{A7C9E6D4-4B8F-4E21-9A63-1D4E5C8B9F2A}
AppName=puptr
AppVersion={#AppVersion}
AppVerName=puptr {#AppVersion}
AppPublisher=dcnck
AppPublisherURL=https://github.com/dcnck/puptr
AppSupportURL=https://github.com/dcnck/puptr/issues
AppUpdatesURL=https://github.com/dcnck/puptr/releases
DefaultDirName={localappdata}\Programs\puptr
DisableDirPage=yes
DirExistsWarning=no
DefaultGroupName=puptr
DisableProgramGroupPage=yes
LicenseFile=..\..\LICENSE
; Строго пользовательская установка (%LOCALAPPDATA%\Programs\puptr): не требует UAC и совпадает с Scope: user в WinGet.
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=puptr-{#AppVersion}-windows-x64-setup
SetupIconFile=..\..\assets\puptr.ico
WizardSmallImageFile=..\..\assets\wizard-small.bmp
WizardImageFile=..\..\assets\wizard-banner.bmp
UninstallDisplayIcon={app}\puptrw.exe
UninstallDisplayName=puptr
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
ChangesEnvironment=yes

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "ukrainian"; MessagesFile: "compiler:Languages\Ukrainian.isl"

[CustomMessages]
russian.TaskAutostart=Запускать puptr при входе в Windows (в трее)
english.TaskAutostart=Launch puptr at Windows sign-in (in system tray)
ukrainian.TaskAutostart=Запускати puptr під час входу у Windows (у треї)

russian.TaskAddPath=Добавить CLI (puptr.exe) в пользовательский PATH
english.TaskAddPath=Add CLI (puptr.exe) to user PATH
ukrainian.TaskAddPath=Додати CLI (puptr.exe) до PATH користувача

russian.TaskDesktopIcon=Создать ярлык на рабочем столе
english.TaskDesktopIcon=Create a desktop shortcut
ukrainian.TaskDesktopIcon=Створити ярлик на робочому столі

russian.LaunchAfterInstall=Запустить puptr в системном трее
english.LaunchAfterInstall=Launch puptr in system tray
ukrainian.LaunchAfterInstall=Запустити puptr у системному треї

[Tasks]
Name: "autostart"; Description: "{cm:TaskAutostart}"; Flags: checkedonce
Name: "addpath"; Description: "{cm:TaskAddPath}"; Flags: checkedonce
Name: "desktopicon"; Description: "{cm:TaskDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\puptr.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\puptrw.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\puptr-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\puptr"; Filename: "{app}\puptrw.exe"; WorkingDir: "{app}"; Comment: "puptr — instant selection & screen translator"
Name: "{userprograms}\puptr Settings"; Filename: "{app}\puptr-gui.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\puptr"; Filename: "{app}\puptrw.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "puptr"; ValueData: """{app}\puptrw.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\puptrw.exe"; Description: "{cm:LaunchAfterInstall}"; Flags: nowait postinstall skipifsilent
; При тихом самообновлении из самой программы передаём /LAUNCHAFTERUPDATE,
; чтобы puptr сразу перезапустился в трее (для winget upgrade /VERYSILENT этот флаг не передаётся).
Filename: "{app}\puptrw.exe"; Flags: nowait skipifnotsilent; Check: ShouldLaunchAfterSilentUpdate

[Code]
function ShouldLaunchAfterSilentUpdate(): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
  begin
    if CompareText(ParamStr(I), '/LAUNCHAFTERUPDATE') = 0 then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

procedure StopRunningPuptr();
var
  ResultCode: Integer;
begin
  // Мягко закрываем запущенные копии перед обновлением/удалением (нужно и для winget upgrade).
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM puptr.exe /IM puptr-gui.exe /IM puptrw.exe', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Sleep(250);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunningPuptr();
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopRunningPuptr();
  Result := True;
end;

procedure AddDirToUserPath(const Dir: String);
var
  PathVal: String;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', PathVal) then
    PathVal := '';
  if Pos(';' + Lowercase(Dir) + ';', ';' + Lowercase(PathVal) + ';') > 0 then
    Exit;
  if (PathVal <> '') and (PathVal[Length(PathVal)] <> ';') then
    PathVal := PathVal + ';';
  PathVal := PathVal + Dir;
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', PathVal);
end;

procedure RemoveDirFromUserPath(const Dir: String);
var
  PathVal, LowerDir, Entry, OutPath: String;
  P: Integer;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', PathVal) then
    Exit;
  LowerDir := Lowercase(Dir);
  OutPath := '';
  while PathVal <> '' do
  begin
    P := Pos(';', PathVal);
    if P > 0 then
    begin
      Entry := Copy(PathVal, 1, P - 1);
      Delete(PathVal, 1, P);
    end
    else
    begin
      Entry := PathVal;
      PathVal := '';
    end;
    if (Entry <> '') and (Lowercase(Entry) <> LowerDir) then
    begin
      if OutPath <> '' then
        OutPath := OutPath + ';';
      OutPath := OutPath + Entry;
    end;
  end;
  RegWriteExpandStringValue(HKCU, 'Environment', 'Path', OutPath);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addpath') then
    AddDirToUserPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveDirFromUserPath(ExpandConstant('{app}'));
end;
