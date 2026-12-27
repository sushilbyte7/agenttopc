; Muse Connect per-user Windows installer (Inno Setup 6)
; No admin rights required. Preserves user config (%APPDATA%\MuseConnect)
; and approved files (%USERPROFILE%\MuseConnectFiles) on uninstall.

#define MyAppName "Muse Connect"
#define MyAppVersion "1.2.0"
#define MyAppPublisher "Muse Connect"
#define MyAppURL "https://github.com/sushilbyte7/muse-connect"
#define MyAppExeName "MuseConnect.exe"

[Setup]
AppId={{8F6D8D42-5C27-4E91-B8C3-7A5E31249F10}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
DefaultDirName={localappdata}\Programs\MuseConnect
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=.
OutputBaseFilename=MuseConnect-Setup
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

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\icon.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\icon.ico"
Name: "{userdesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\icon.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{sys}\reg.exe"; Parameters: "delete ""HKCU\Software\Microsoft\Windows\CurrentVersion\Run"" /v MuseConnectAgent /f"; Flags: runhidden; RunOnceId: "RemoveMuseConnectAutostart"
Filename: "{sys}\reg.exe"; Parameters: "delete ""HKCU\Software\Microsoft\Windows\CurrentVersion\Run"" /v UniversalBridgeAgent /f"; Flags: runhidden; RunOnceId: "RemoveLegacyAutostart"

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'MuseConnectAgent');
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'UniversalBridgeAgent');
    if IsWin64 then
    begin
      RegDeleteValue(HKCU64, 'Software\Microsoft\Windows\CurrentVersion\Run', 'MuseConnectAgent');
      RegDeleteValue(HKCU64, 'Software\Microsoft\Windows\CurrentVersion\Run', 'UniversalBridgeAgent');
    end;
  end;
end;
