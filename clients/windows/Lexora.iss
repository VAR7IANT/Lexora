#define AlphaVersion "0.1.0-alpha.1"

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
CloseApplications=yes
RestartApplications=no
ChangesAssociations=yes

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "{#PayloadDir}\LexoraTip.dll"; DestDir: "{app}"; Flags: ignoreversion regserver 64bit
Source: "{#PayloadDir}\lexora_desktop.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PayloadDir}\rime.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PayloadDir}\LexoraSettings.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PayloadDir}\rime\*"; DestDir: "{app}\rime"; Flags: ignoreversion recursesubdirs
Source: "{#PayloadDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs
Source: "{#PayloadDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Lexora Settings"; Filename: "{app}\LexoraSettings.exe"
