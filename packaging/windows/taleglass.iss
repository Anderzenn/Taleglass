; Windows installer for Taleglass (Inno Setup 6).
; The build passes the version and the folder with the files to install:
;   iscc /DVersion=1.2.3 /DSource=path\to\files packaging\windows\taleglass.iss

#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Source
  #define Source "..\..\dist\windows"
#endif

[Setup]
AppId={{D5E76A6B-B8CB-41E8-990A-072A59479C27}
AppName=Taleglass
AppVersion={#Version}
AppVerName=Taleglass {#Version}
AppPublisher=Anderzenn
AppPublisherURL=https://github.com/Anderzenn/Taleglass
AppSupportURL=https://github.com/Anderzenn/Taleglass/issues
VersionInfoVersion={#Version}
VersionInfoCompany=Anderzenn
VersionInfoDescription=Taleglass installer
VersionInfoProductName=Taleglass
VersionInfoProductTextVersion={#Version}
VersionInfoCopyright=Anderzenn. Not affiliated with Amazon or Audible.
AppComments=Taleglass is an independent project and isn't affiliated with, endorsed by or sponsored by Amazon or Audible.
DefaultDirName={autopf}\Taleglass
DefaultGroupName=Taleglass
DisableProgramGroupPage=yes
; Installs for the current user without asking for admin rights. Admins can still pick "all users".
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=Taleglass-{#Version}-windows-x64-setup
OutputDir=.
SetupIconFile=..\..\assets\taleglass.ico
UninstallDisplayIcon={app}\taleglass.exe
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
; Older versions came with a separate sign-in window. Signing in now uses Edge.
Type: files; Name: "{app}\taleglass-login.exe"

[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{group}\Taleglass"; Filename: "{app}\taleglass.exe"
Name: "{autodesktop}\Taleglass"; Filename: "{app}\taleglass.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\taleglass.exe"; Description: "{cm:LaunchProgram,Taleglass}"; Flags: nowait postinstall skipifsilent
; Taleglass updating itself runs this installer silently with /RELAUNCH to be started again afterwards.
Filename: "{app}\taleglass.exe"; Flags: nowait; Check: Relaunch

[Code]
function Relaunch: Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), '/RELAUNCH') = 0 then
      Result := True;
end;
