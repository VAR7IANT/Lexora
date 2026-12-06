param(
    [Parameter(Mandatory)] [string] $BuildRoot,
    [string] $ModelPath = '',
    [string] $ManifestPath = '',
    [switch] $UseInstalledCargo,
    [switch] $Smoke
)
$ErrorActionPreference = 'Stop'

function Resolve-Tool([string[]] $Candidates, [string] $Name) {
    foreach ($c in $Candidates) {
        if ($c -and (Test-Path -LiteralPath $c -PathType Leaf)) { return $c }
    }
    $cmd = Get-Command $Name -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    throw "Required tool not found: $Name"
}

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
$ModelsDir = "$Payload\models"
$Source = "$BuildRoot\source"
$Vendor = "$BuildRoot\vendor"
$Receipts = "$Payload\licenses"
$Work = "$BuildRoot\rime-work"
$null = New-Item -ItemType Directory -Path $Payload,$Release,$Data,$ModelsDir,$Source,$Vendor,$Receipts,$Work
$Pins = Get-Content -Raw "$Repo\dictionaries\rime\sources.json" | ConvertFrom-Json

$SevenZip = Resolve-Tool @("${env:ProgramFiles}\7-Zip\7z.exe", 'D:\7-Zip\7z.exe', "${env:ProgramFiles(x86)}\7-Zip\7z.exe") '7z.exe'
$Iscc = Resolve-Tool @(
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 7\ISCC.exe",
    "${env:LOCALAPPDATA}\Programs\Inno Setup 7\ISCC.exe",
    "${env:LOCALAPPDATA}\Programs\Inno Setup 6\ISCC.exe"
) 'ISCC.exe'

Download $Pins.windows "$Vendor\rime.7z"
Download $Pins.windowsDeps "$Vendor\rime-deps.7z"
Download $Pins.openccLicense "$Receipts\OpenCC.txt"
Download $Pins.luna "$Vendor\luna.tar.gz"
Download $Pins.essay "$Vendor\essay.tar.gz"
Download $Pins.rimeLicense "$Receipts\librime.txt"
Exec $SevenZip @('x', '-y', "-o$Vendor", "$Vendor\rime.7z")
Exec $SevenZip @('x', '-y', "-o$Vendor\deps", "$Vendor\rime-deps.7z",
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
Push-Location $Repo
try {
    if ($UseInstalledCargo) {
        Exec 'cargo' @('build','--target','x86_64-pc-windows-msvc','-p','lexora-desktop','--features','native','--release','--locked')
    } else {
        Exec 'rustup' @('toolchain','install','1.89.0','--profile','minimal','--target','x86_64-pc-windows-msvc')
        Exec 'cargo' @('+1.89.0','build','--target','x86_64-pc-windows-msvc','-p','lexora-desktop','--features','native','--release','--locked')
    }
} finally { Pop-Location }
Copy-Item "$env:CARGO_TARGET_DIR\x86_64-pc-windows-msvc\release\lexora_desktop.dll" $Payload

# Bundle verified offline LXMD v1 Context LM + Manifest + SHA-256 + third-party corpus license notice
if (!$ManifestPath) {
    $V3Manifest = "$Repo\models\manifests\lexora-context-lm-v3.json"
    $V2Manifest = "$Repo\models\manifests\lexora-context-lm-v2.json"
    if ($ModelPath -and ([IO.Path]::GetFileName($ModelPath) -ieq 'lexora-context-lm-v2.lxmd') -and (Test-Path -LiteralPath $V2Manifest -PathType Leaf)) {
        $ManifestPath = $V2Manifest
    } elseif (Test-Path -LiteralPath $V3Manifest -PathType Leaf) {
        $ManifestPath = $V3Manifest
    } elseif (Test-Path -LiteralPath $V2Manifest -PathType Leaf) {
        $ManifestPath = $V2Manifest
    } else {
        $ManifestPath = "$Repo\models\manifests\lexora-context-lm-v1.json"
    }
}
if (Test-Path -LiteralPath $ManifestPath -PathType Leaf) {
    $ManifestObj = Get-Content -Raw $ManifestPath | ConvertFrom-Json
    $ExpectedSha = $ManifestObj.artifact.sha256.ToLowerInvariant()
    if (!$ModelPath) {
        $ModelPath = Join-Path "$Repo\models\weights" $ManifestObj.artifact.filename
    }
    if (Test-Path -LiteralPath $ModelPath -PathType Leaf) {
        $ActualSha = (Get-FileHash -LiteralPath $ModelPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($ActualSha -ne $ExpectedSha) {
            throw "Bundled model SHA-256 mismatch! expected=$ExpectedSha actual=$ActualSha"
        }
        Copy-Item $ModelPath "$ModelsDir\lexora-context-lm.lxmd"
        [IO.File]::WriteAllText("$ModelsDir\lexora-context-lm.sha256", $ActualSha, [Text.UTF8Encoding]::new($false))
        Copy-Item $ManifestPath "$ModelsDir\manifest.json"
        Copy-Item $ManifestPath "$Release\lexora-context-lm-manifest.json"
        Copy-Item "$Repo\training\datasets\LICENSES.md" "$Receipts\Model-Corpus-Licenses.md"
    } else {
        Write-Warning "Model weight not found at $ModelPath; packaging without bundled neural model (native Rime fallback)."
        [IO.File]::WriteAllText("$ModelsDir\README.txt", "Offline neural model optional; native Rime + traditional algorithms active.`r`n", [Text.UTF8Encoding]::new($false))
    }
}

# Short commit for the developer-mode version line (src/version.h); empty without a git checkout.
$Commit = ''
try { $Commit = [string](& git -C $Repo rev-parse --short=7 HEAD 2>$null) } catch { $Commit = '' }
if ($Commit -notmatch '^[0-9a-f]{7,40}$') { $Commit = '' }
$BuildInclude = "$BuildRoot\include"
$null = New-Item -ItemType Directory -Force -Path $BuildInclude
[IO.File]::WriteAllText("$BuildInclude\build_info.h",
    "#pragma once`r`n#define LEXORA_BUILD_COMMIT_W L`"$Commit`"`r`n", [Text.UTF8Encoding]::new($false))

$Cxx = @('/nologo','/std:c++17','/utf-8','/EHsc','/O2','/MT','/W4','/WX','/DUNICODE','/D_UNICODE',
         "/I$Repo\core\desktop\include", "/I$PSScriptRoot\src", "/I$BuildInclude")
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
    Exec 'cl.exe' ($Cxx + @('/wd4100', "$PSScriptRoot\tests\commit_learning.cpp",
        '/link',"/OUT:$BuildRoot\LexoraCommitLearning.exe") + $Library)
    Exec "$BuildRoot\LexoraCommitLearning.exe" @("$BuildRoot\commit-test-data", $Payload)
    Exec 'cl.exe' ($Cxx + @("$PSScriptRoot\tests\settings_learning.cpp",
        '/link','/SUBSYSTEM:CONSOLE',"/OUT:$BuildRoot\LexoraSettingsLearning.exe") + $Library)
    Exec "$BuildRoot\LexoraSettingsLearning.exe" @("$BuildRoot\settings-test-data")
    Exec 'cl.exe' ($Cxx + @("$PSScriptRoot\tests\dev_mode.cpp",
        '/link',"/OUT:$BuildRoot\LexoraDevMode.exe") + $Library)
    Exec "$BuildRoot\LexoraDevMode.exe" @("$PSScriptRoot\Lexora.iss")
} finally { Pop-Location }
Copy-Item "$PSScriptRoot\README.md" $Payload
Exec $Iscc @("/DOutputDir=$Release","/DPayloadDir=$Payload","/DIconFile=$PSScriptRoot\res\lexora.ico","$PSScriptRoot\Lexora.iss")

$DesktopVersion = [regex]::Match([IO.File]::ReadAllText("$PSScriptRoot\Lexora.iss"), '(?m)^#define AlphaVersion "([^"]+)"').Groups[1].Value
$Installer = "$Release\Lexora-$DesktopVersion-windows-x64.exe"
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
    $SmokeLines = @('PASS installer', 'PASS TSF registration and COM activation', 'PASS offline ABI composition',
      'PASS uninstall and COM unregistration', 'PENDING interactive host input and candidate UI') -join "`r`n"
    [IO.File]::WriteAllText("$Release\Windows-smoke.txt", "$SmokeLines`r`n", [Text.UTF8Encoding]::new($false))
}
Copy-Item "$Repo\docs\windows-install-alpha10.md" "$Release\Windows-install.md"
$SumLines = Get-ChildItem -File $Release | Where-Object { $_.Name -ne 'SHA256SUMS.txt' } | Sort-Object Name | ForEach-Object {
    $Hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    "$Hash  $($_.Name)"
}
[IO.File]::WriteAllText("$Release\SHA256SUMS.txt", (($SumLines -join "`r`n") + "`r`n"), [Text.UTF8Encoding]::new($false))
