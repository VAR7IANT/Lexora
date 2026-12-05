param([Parameter(Mandatory)] [string] $BuildRoot, [string] $NativeDir = '')
$ErrorActionPreference = 'Stop'
$BuildRoot = [IO.Path]::GetFullPath($BuildRoot)
$null = New-Item -ItemType Directory -Force -Path $BuildRoot
$Repo = (Resolve-Path "$PSScriptRoot\..\..").Path
$VsWhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$VS = & $VsWhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
$Environment = & cmd.exe /d /c ('call "{0}\Common7\Tools\VsDevCmd.bat" -no_logo -arch=amd64 -host_arch=amd64 >nul && set' -f $VS)
foreach ($Line in $Environment) { if ($Line -match '^([^=]+)=(.*)$') { [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2]) } }
Push-Location $BuildRoot
try {
    & cl.exe /nologo /std:c++17 /utf-8 /EHsc /O2 /MT /W4 /WX /wd4100 /DUNICODE /D_UNICODE `
        "/I$PSScriptRoot\src" "/I$Repo\core\desktop\include" "$PSScriptRoot\tests\commit_learning.cpp" `
        /link /SUBSYSTEM:CONSOLE "/OUT:$BuildRoot\LexoraCommitLearning.exe" user32.lib gdi32.lib advapi32.lib ole32.lib oleaut32.lib uuid.lib
    if ($LASTEXITCODE -ne 0) { throw 'TIP regression compilation failed.' }
    $TestArgs = @("$BuildRoot\isolated-data")
    if ($NativeDir) { $TestArgs += $NativeDir }
    & "$BuildRoot\LexoraCommitLearning.exe" @TestArgs
    if ($LASTEXITCODE -ne 0) { throw 'TIP regression failed.' }
    foreach ($Test in @('settings_learning','dev_mode')) {
        & cl.exe /nologo /std:c++17 /utf-8 /EHsc /O2 /MT /W4 /WX /DUNICODE /D_UNICODE `
            "/I$PSScriptRoot\src" "/I$Repo\core\desktop\include" "$PSScriptRoot\tests\$Test.cpp" `
            /link /SUBSYSTEM:CONSOLE "/OUT:$BuildRoot\$Test.exe" user32.lib gdi32.lib advapi32.lib ole32.lib oleaut32.lib uuid.lib
        if ($LASTEXITCODE -ne 0) { throw "$Test compilation failed." }
        $Argument = if ($Test -eq 'settings_learning') { "$BuildRoot\settings-data" } else { "$PSScriptRoot\Lexora.iss" }
        & "$BuildRoot\$Test.exe" $Argument
        if ($LASTEXITCODE -ne 0) { throw "$Test failed." }
    }
} finally { Pop-Location }
