param(
    [Parameter(Mandatory)] [string] $BuildRoot,
    [switch] $Smoke
)
$ErrorActionPreference = 'Stop'

function Exec([string] $Program, [string[]] $Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program exited with code $LASTEXITCODE" }
}
function Download($Pin, [string] $To) {
    Invoke-WebRequest -Uri $Pin.url -OutFile $To
    if ((Get-FileHash -LiteralPath $To -Algorithm SHA256).Hash -ne $Pin.sha256) {
        throw "SHA-256 mismatch for $([IO.Path]::GetFileName($To))"
    }
}

$Repo = (Resolve-Path "$PSScriptRoot\..\..").Path
$BuildRoot = [IO.Path]::GetFullPath($BuildRoot)
if (Test-Path -LiteralPath $BuildRoot) { throw 'Select a new, empty build path.' }
$null = New-Item -ItemType Directory -Path $BuildRoot
$Payload = "$BuildRoot\payload"
$Release = "$BuildRoot\release"
$Data = "$Payload\rime"
$Source = "$BuildRoot\source"
$Vendor = "$BuildRoot\vendor"
$Receipts = "$Payload\licenses"
$Work = "$BuildRoot\rime-work"
$null = New-Item -ItemType Directory -Path $Payload,$Release,$Data,$Source,$Vendor,$Receipts,$Work
$Pins = Get-Content -Raw "$Repo\dictionaries\rime\sources.json" | ConvertFrom-Json

Download $Pins.windows "$Vendor\rime.7z"
Download $Pins.windowsDeps "$Vendor\rime-deps.7z"
Download $Pins.openccLicense "$Receipts\OpenCC.txt"
Download $Pins.luna "$Vendor\luna.tar.gz"
Download $Pins.essay "$Vendor\essay.tar.gz"
Download $Pins.rimeLicense "$Receipts\librime.txt"
Exec "${env:ProgramFiles}\7-Zip\7z.exe" @('x', '-y', "-o$Vendor", "$Vendor\rime.7z")
Exec "${env:ProgramFiles}\7-Zip\7z.exe" @('x', '-y', "-o$Vendor\deps", "$Vendor\rime-deps.7z",
    'share/opencc/t2s.json', 'share/opencc/TSCharacters.ocd2', 'share/opencc/TSPhrases.ocd2')
$null = New-Item -ItemType Directory "$Data\opencc"
Copy-Item "$Vendor\deps\share\opencc\*" "$Data\opencc"
foreach ($Dict in @('luna','essay')) {
    $null = New-Item -ItemType Directory "$Vendor\$Dict"
    Exec 'tar.exe' @('-xzf', "$Vendor\$Dict.tar.gz", '-C', "$Vendor\$Dict", '--strip-components', '1')
    Copy-Item "$Vendor\$Dict\LICENSE" "$Receipts\$Dict.txt"
}
Copy-Item "$Vendor\luna\luna_pinyin.dict.yaml" "$Source\luna_pinyin.dict.yaml"
Copy-Item "$Vendor\essay\essay.txt" "$Source\essay.txt"
Copy-Item "$Repo\dictionaries\rime\*.yaml" $Source
Copy-Item "$Repo\dictionaries\rime\NOTICE.md" $Receipts
Copy-Item "$Repo\LICENSE-MIT","$Repo\LICENSE-APACHE" $Receipts
Copy-Item "$Vendor\version-info.txt" "$Receipts\Rime-build.txt"
Copy-Item "$Vendor\dist\lib\rime.dll" $Payload

$OldPath = $env:PATH
$env:PATH = "$Vendor\dist\lib;$OldPath"
try {
    Exec "$Vendor\dist\bin\rime_deployer.exe" @('--build', $Work, $Source, $Data)
} finally { $env:PATH = $OldPath }
foreach ($Name in @('default.yaml','lexora_pinyin.schema.yaml','lexora_pinyin.prism.bin','lexora_pinyin.reverse.bin','lexora_pinyin.table.bin')) {
    if (!(Test-Path -LiteralPath "$Data\$Name" -PathType Leaf)) { throw "Missing deployed asset $Name" }
}
$SourceFiles = @("$Vendor\luna.tar.gz", "$Vendor\essay.tar.gz",
    "$Repo\dictionaries\rime\default.yaml", "$Repo\dictionaries\rime\lexora_pinyin.schema.yaml",
    "$Repo\dictionaries\rime\lexora_pinyin.dict.yaml", "$Repo\dictionaries\rime\NOTICE.md")
Compress-Archive -LiteralPath $SourceFiles -DestinationPath "$Release\Lexora-Rime-Sources.zip"

$VsWhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$VS = & $VsWhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$VS) { throw 'Visual C++ x64 build tools are required.' }
$Environment = & cmd.exe /d /c ('call "{0}\Common7\Tools\VsDevCmd.bat" -no_logo -arch=amd64 -host_arch=amd64 >nul && set' -f $VS)
if ($LASTEXITCODE -ne 0) { throw 'Could not initialize the Visual C++ x64 environment.' }
foreach ($Line in $Environment) {
    if ($Line -match '^([^=]+)=(.*)$') { [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2]) }
}
$env:LEXORA_RIME_INCLUDE = "$Vendor\dist\include"
$env:LEXORA_RIME_LIB = "$Vendor\dist\lib"
$env:CARGO_TARGET_DIR = "$BuildRoot\target"
$env:RUSTFLAGS = '-D warnings -C target-feature=+crt-static'
Exec 'rustup' @('toolchain','install','1.89.0','--profile','minimal','--target','x86_64-pc-windows-msvc')
Push-Location $Repo
try {
    Exec 'cargo' @('+1.89.0','build','--target','x86_64-pc-windows-msvc','-p','lexora-desktop','--features','native','--release','--locked')
} finally { Pop-Location }
Copy-Item "$env:CARGO_TARGET_DIR\x86_64-pc-windows-msvc\release\lexora_desktop.dll" $Payload

$Cxx = @('/nologo','/std:c++17','/utf-8','/EHsc','/O2','/MT','/W4','/WX','/DUNICODE','/D_UNICODE',
         "/I$Repo\core\desktop\include", "/I$PSScriptRoot\src")
$Library = @('ole32.lib','oleaut32.lib','uuid.lib','advapi32.lib','user32.lib','gdi32.lib')
Push-Location $BuildRoot
try {
    Exec 'rc.exe' @('/nologo', "/fo$BuildRoot\lexora.res", "$PSScriptRoot\res\lexora.rc")
    Exec 'cl.exe' ($Cxx + @('/LD', "$PSScriptRoot\src\tip.cpp", "$PSScriptRoot\src\register.cpp",
        '/link', "/DEF:$PSScriptRoot\src\tip.def", "/OUT:$Payload\LexoraTip.dll", "$BuildRoot\lexora.res") + $Library)
    Exec 'cl.exe' ($Cxx + @("$PSScriptRoot\src\settings.cpp",
        '/link','/SUBSYSTEM:WINDOWS',"/OUT:$Payload\LexoraSettings.exe", "$BuildRoot\lexora.res") + $Library)
    Exec 'cl.exe' ($Cxx + @("$PSScriptRoot\tests\probe.cpp",
        '/link',"/OUT:$BuildRoot\LexoraProbe.exe") + $Library)
    Exec 'cl.exe' ($Cxx + @("$PSScriptRoot\tests\learning_privacy.cpp",
        '/link',"/OUT:$BuildRoot\LexoraLearningPrivacy.exe") + $Library)
    Exec "$BuildRoot\LexoraLearningPrivacy.exe" @("$BuildRoot\learning-test-data")
} finally { Pop-Location }
Copy-Item "$PSScriptRoot\README.md" $Payload
Exec "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" @("/DOutputDir=$Release","/DPayloadDir=$Payload","/DIconFile=$PSScriptRoot\res\lexora.ico","$PSScriptRoot\Lexora.iss")

$Installer = "$Release\Lexora-0.1.0-alpha.2-windows-x64.exe"
if ($Smoke) {
    $Install = "$env:ProgramFiles\Lexora Alpha"
    if (Test-Path -LiteralPath $Install) { throw 'Smoke test requires a fresh runner.' }
    $Setup = Start-Process -FilePath $Installer -ArgumentList '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -Wait -PassThru
    if ($Setup.ExitCode -ne 0) { throw "Installer exited with $($Setup.ExitCode)" }
    try {
        Exec "$BuildRoot\LexoraProbe.exe" @($Install)
        if (Test-Path -LiteralPath "$Install\rime\.lexora-no-user-data") {
            throw 'The runtime wrote a user data directory.'
        }
    } finally {
        $Removal = Start-Process -FilePath "$Install\unins000.exe" -ArgumentList '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -Wait -PassThru
        if ($Removal.ExitCode -ne 0) { throw "Uninstaller exited with $($Removal.ExitCode)" }
    }
    Exec "$BuildRoot\LexoraProbe.exe" @('--uninstalled')
    if (Test-Path -LiteralPath "$Install\LexoraTip.dll") { throw 'Tip DLL survived uninstall.' }
    @('PASS installer', 'PASS TSF registration and COM activation', 'PASS offline ABI composition',
      'PASS uninstall and COM unregistration', 'PENDING interactive host input and candidate UI') |
        Set-Content -Encoding utf8NoBOM "$Release\Windows-smoke.txt"
}
Copy-Item "$PSScriptRoot\README.md" "$Release\Windows-install.md"
Get-ChildItem -File $Release | Sort-Object Name | ForEach-Object {
    $Hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    "$Hash  $($_.Name)"
} | Set-Content -Encoding utf8NoBOM "$Release\SHA256SUMS.txt"
