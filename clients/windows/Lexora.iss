#define AlphaVersion "0.1.0-alpha.2"

[Setup]
AppId={{D3E34EB1-B1FB-42D6-9CA1-EA85B892FC71}
AppName=Lexora Alpha
AppVersion={#AlphaVersion}
AppPublisher=Lexora
DefaultDirName={autopf}\Lexora Alpha
DisableDirPage=yes
DisableProgramGroupPage=yes
DefaultGroupName=Lexora Alpha
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.19045
PrivilegesRequired=admin
OutputDir={#OutputDir}
OutputBaseFilename=Lexora-{#AlphaVersion}-windows-x64
Compression=lzma2
SolidCompression=yes
UninstallDisplayName=Lexora Alpha
SetupIconFile={#IconFile}
UninstallDisplayIcon={app}\LexoraSettings.exe,0
; TSF DLLs load into Explorer, Settings, browsers, and editors.
; Never ask Restart Manager to terminate host processes during upgrade.
CloseApplications=no
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "{#PayloadDir}\LexoraTip.dll"; DestDir: "{app}"; Flags: ignoreversion restartreplace regserver 64bit
Source: "{#PayloadDir}\lexora_desktop.dll"; DestDir: "{app}"; Flags: ignoreversion restartreplace
Source: "{#PayloadDir}\rime.dll"; DestDir: "{app}"; Flags: ignoreversion restartreplace
Source: "{#PayloadDir}\LexoraSettings.exe"; DestDir: "{app}"; Flags: ignoreversion restartreplace
Source: "{#PayloadDir}\rime\*"; DestDir: "{app}\rime"; Flags: ignoreversion restartreplace recursesubdirs
Source: "{#PayloadDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs
Source: "{#PayloadDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Lexora Settings"; Filename: "{app}\LexoraSettings.exe"

[Code]
procedure CleanStaleOldFiles(const Dir: string);
var
  FindRec: TFindRec;
begin
  if FindFirst(Dir + '\*.old', FindRec) then
  begin
    try
      repeat
        DeleteFile(Dir + '\' + FindRec.Name);
      until not FindNext(FindRec);
    finally
      FindClose(FindRec);
    end;
  end;
end;

procedure MoveAsideIfLocked(const FilePath: string);
var
  BackupPath: string;
  Attempt: Integer;
begin
  if not FileExists(FilePath) then
    Exit;
  if DeleteFile(FilePath) then
    Exit;
  for Attempt := 0 to 15 do
  begin
    BackupPath := FilePath + '.' + IntToStr(Attempt) + '.old';
    if (not FileExists(BackupPath)) or DeleteFile(BackupPath) then
    begin
      if RenameFile(FilePath, BackupPath) then
      begin
        RestartReplace(BackupPath, '');
        Exit;
      end;
    end;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): string;
var
  AppDir: string;
begin
  Result := '';
  AppDir := ExpandConstant('{app}');
  if DirExists(AppDir) then
  begin
    CleanStaleOldFiles(AppDir);
    MoveAsideIfLocked(AppDir + '\LexoraTip.dll');
    MoveAsideIfLocked(AppDir + '\lexora_desktop.dll');
    MoveAsideIfLocked(AppDir + '\rime.dll');
    MoveAsideIfLocked(AppDir + '\LexoraSettings.exe');
    if DirExists(AppDir + '\rime') then
    begin
      CleanStaleOldFiles(AppDir + '\rime');
      MoveAsideIfLocked(AppDir + '\rime\lexora_pinyin.table.bin');
      MoveAsideIfLocked(AppDir + '\rime\lexora_pinyin.prism.bin');
      MoveAsideIfLocked(AppDir + '\rime\lexora_pinyin.reverse.bin');
    end;
  end;
end;
