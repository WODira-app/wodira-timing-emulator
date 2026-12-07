; Per-user installer: no administrator rights, adds the command to the user's PATH.
#define Name "wodira-timing-emulator"

[Setup]
AppId={#Name}
AppName=WODira Timing Emulator
AppVersion={#Version}
AppPublisher=WODira
DefaultDirName={autopf}\{#Name}
DefaultGroupName=WODira Timing Emulator
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ChangesEnvironment=yes
Compression=lzma2
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename={#Name}-windows-x86_64-setup

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: recursesubdirs

[Icons]
; A command-line tool: the shortcut opens a terminal showing its help.
Name: "{group}\WODira Timing Emulator"; Filename: "{cmd}"; Parameters: "/K ""{app}\{#Name}.exe"" --help"; WorkingDir: "{userdocs}"

[Code]
const EnvKey = 'Environment';

function UserPath: string;
begin
  if not RegQueryStringValue(HKCU, EnvKey, 'Path', Result) then Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var Path, Dir: string;
begin
  if CurStep <> ssPostInstall then exit;
  Path := UserPath;
  Dir := ExpandConstant('{app}');
  if Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') > 0 then exit;
  if (Path <> '') and (Path[Length(Path)] <> ';') then Path := Path + ';';
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Path + Dir);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var Path: string; P: Integer;
begin
  if Step <> usPostUninstall then exit;
  Path := ';' + UserPath + ';';
  P := Pos(';' + Uppercase(ExpandConstant('{app}')) + ';', Uppercase(Path));
  if P = 0 then exit;
  Delete(Path, P, Length(ExpandConstant('{app}')) + 1);
  RegWriteExpandStringValue(HKCU, EnvKey, 'Path', Copy(Path, 2, Length(Path) - 2));
end;
