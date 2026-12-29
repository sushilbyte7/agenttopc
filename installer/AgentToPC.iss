; AgentToPC per-user Windows installer (Inno Setup 6)
; No admin rights required. Preserves user config (%APPDATA%\AgentToPC)
; and approved files (%USERPROFILE%\AgentToPCFiles or legacy MuseConnectFiles) on uninstall.

#define MyAppName "AgentToPC"
#define MyAppVersion "1.2.1"
#define MyAppPublisher "AgentToPC"
#define MyAppURL "https://github.com/sushilbyte7/agenttopc"
#define MyAppExeName "AgentToPC.exe"

[Setup]
AppId={{8F6D8D42-5C27-4E91-B8C3-7A5E31249F10}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
DefaultDirName={localappdata}\Programs\AgentToPC
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=.
OutputBaseFilename=AgentToPC-Setup
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Messages]
WelcomeLabel1=Welcome to {#MyAppName} Setup
WelcomeLabel2=Installs for you only. No admin needed.%n%nClick Next to continue, or Cancel to exit Setup.
FinishedHeadingLabel=Setup complete
FinishedLabelNoIcons=Setup has finished installing {#MyAppName} on your computer.
FinishedLabel=Setup has finished installing {#MyAppName} on your computer. The application may be launched by selecting the installed shortcuts.
ConfirmUninstall=Are you sure you want to completely remove %1 and all of its components?%n%nYour config and files are kept.

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; Remove legacy Muse Connect shortcuts and old binary when upgrading so no duplicates remain.
Type: files; Name: "{userprograms}\Muse Connect.lnk"
Type: files; Name: "{userdesktop}\Muse Connect.lnk"
Type: files; Name: "{app}\MuseConnect.exe"
Type: files; Name: "{localappdata}\Programs\MuseConnect\MuseConnect.exe"
Type: files; Name: "{localappdata}\Programs\MuseConnect\icon.ico"
Type: dirifempty; Name: "{localappdata}\Programs\MuseConnect"

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\icon.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\icon.ico"
Name: "{userdesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\icon.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\reg.exe"; Parameters: "delete ""HKCU\Software\Microsoft\Windows\CurrentVersion\Run"" /v AgentToPCAgent /f"; Flags: runhidden; RunOnceId: "RemoveAgentToPCAutostart"
Filename: "{sys}\reg.exe"; Parameters: "delete ""HKCU\Software\Microsoft\Windows\CurrentVersion\Run"" /v MuseConnectAgent /f"; Flags: runhidden; RunOnceId: "RemoveMuseConnectAutostart"
Filename: "{sys}\reg.exe"; Parameters: "delete ""HKCU\Software\Microsoft\Windows\CurrentVersion\Run"" /v UniversalBridgeAgent /f"; Flags: runhidden; RunOnceId: "RemoveLegacyAutostart"

[Code]
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then
  begin
    // Remove legacy Run entries on upgrade; AgentToPC migrates autostart if it was enabled.
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'UniversalBridgeAgent');
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'AgentToPCAgent');
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'MuseConnectAgent');
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'UniversalBridgeAgent');
    if IsWin64 then
    begin
      RegDeleteValue(HKCU64, 'Software\Microsoft\Windows\CurrentVersion\Run', 'AgentToPCAgent');
      RegDeleteValue(HKCU64, 'Software\Microsoft\Windows\CurrentVersion\Run', 'MuseConnectAgent');
      RegDeleteValue(HKCU64, 'Software\Microsoft\Windows\CurrentVersion\Run', 'UniversalBridgeAgent');
    end;
  end;
end;
