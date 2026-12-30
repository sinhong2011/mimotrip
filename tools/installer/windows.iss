; Built by windows.ps1 from the same validated payload as the portable ZIP.
; Keep AppId stable across upgrades. Only install program files and shortcuts.
[Setup]
AppId=MimoTrip.Desktop
AppName=MimoTrip
AppVersion={#ReleaseVersion}
AppVerName=MimoTrip {#ReleaseVersion}
AppPublisher=MimoTrip
VersionInfoCompany=MimoTrip
VersionInfoDescription=MimoTrip Setup for Windows (x64)
VersionInfoProductName=MimoTrip
VersionInfoOriginalFileName=MimoTrip-Setup-x64.exe
VersionInfoVersion={#ReleaseVersion}.0
VersionInfoProductVersion={#ReleaseVersion}.0
VersionInfoTextVersion={#ReleaseVersion}
VersionInfoProductTextVersion={#ReleaseVersion}
SetupIconFile=..\..\assets\app.ico
OutputBaseFilename=MimoTrip-Setup-x64
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#if VER >= 0x07000000
SetupArchitecture=x64
#endif
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\MimoTrip
DisableDirPage=yes
DisableProgramGroupPage=yes
UninstallDisplayName=MimoTrip
UninstallDisplayIcon={app}\MimoTrip.exe
CloseApplications=no
RestartApplications=no
WizardStyle=modern
Compression=lzma2
SolidCompression=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
#if FileExists(CompilerPath + "Languages\ChineseTraditional.isl")
Name: "zhHant"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"
#endif
#if FileExists(CompilerPath + "Languages\ChineseSimplified.isl")
Name: "zhHans"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Payload}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\MimoTrip"; Filename: "{app}\MimoTrip.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\MimoTrip"; Filename: "{app}\MimoTrip.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Key, Command: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    Key := 'Software\Microsoft\Windows\CurrentVersion\Run';
    if RegQueryStringValue(HKCU, Key, 'MimoTrip', Command) and
       (Command = ExpandConstant('"{app}\MimoTrip.exe" --tray')) then
      RegDeleteValue(HKCU, Key, 'MimoTrip');
  end;
end;
