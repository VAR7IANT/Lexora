param([Parameter(Mandatory)] [string] $BuildRoot)
$ErrorActionPreference = 'Stop'
$BuildRoot = [IO.Path]::GetFullPath($BuildRoot)
if (Test-Path -LiteralPath $BuildRoot) { throw 'Select a new empty test directory.' }
$null = New-Item -ItemType Directory -Path $BuildRoot
$Repo = (Resolve-Path "$PSScriptRoot\..\..").Path
$VsWhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$VS = & $VsWhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$VS) { throw 'Visual C++ x64 build tools are required.' }
$Environment = & cmd.exe /d /c ('call "{0}\Common7\Tools\VsDevCmd.bat" -no_logo -arch=amd64 -host_arch=amd64 >nul && set' -f $VS)
if ($LASTEXITCODE -ne 0) { throw 'Could not initialize Visual C++.' }
foreach ($Line in $Environment) {
    if ($Line -match '^([^=]+)=(.*)$') { [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2]) }
}
Push-Location $BuildRoot
try {
    & cl.exe /nologo /std:c++17 /utf-8 /EHsc /O2 /MT /W4 /WX /DUNICODE /D_UNICODE `
        "/I$PSScriptRoot\src" "/I$Repo\core\desktop\include" "$PSScriptRoot\tests\learning_privacy.cpp" `
        /link "/OUT:$BuildRoot\LexoraLearningPrivacy.exe" user32.lib advapi32.lib ole32.lib
    if ($LASTEXITCODE -ne 0) { throw 'Privacy regression compilation failed.' }
    & "$BuildRoot\LexoraLearningPrivacy.exe" "$BuildRoot\isolated-data"
    if ($LASTEXITCODE -ne 0) { throw 'Privacy regression failed.' }
} finally { Pop-Location }
