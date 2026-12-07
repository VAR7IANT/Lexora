<#
.SYNOPSIS
  Lexora 本地输入法一键拉取并验签个人习惯模型（PersonalAdapter）。
.DESCRIPTION
  从自托管 1C2G VPS 拉取 current.lxmd + current.sig.json，执行强 Ed25519 验签与
  基座 SHA-256 绑定检查，通过后原子安装到 %LOCALAPPDATA%\Lexora\models\personal-adapter.lxmd
  （以及可选的安装目录 models\），桌面输入法下次加载模型时自动生效。

  首次带参数运行会自动保存配置到 ~\.lexora\personal-trainer.json，之后直接运行：
    .\scripts\pull-personal-adapter.ps1
#>
[CmdletBinding()]
param(
    [string]$VpsHost = "",
    [string]$VpsUser = "",
    [int]$VpsPort = 22,
    [string]$SshKey = "",
    [string]$PubKey = "",
    [string]$RemoteDir = "/var/lib/lexora-trainer",
    [string]$BaseModel = "",
    [string]$InstallDir = "",
    [string]$PushHabits = "",
    [switch]$TriggerTrain
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$ConfigDir = Join-Path $env:USERPROFILE ".lexora"
$ConfigPath = Join-Path $ConfigDir "personal-trainer.json"

# 加载已保存配置
$saved = $null
if (Test-Path $ConfigPath) {
    $saved = Get-Content $ConfigPath -Raw | ConvertFrom-Json
}

if ([string]::IsNullOrWhiteSpace($VpsHost) -and $saved) { $VpsHost = $saved.vps_host }
if ([string]::IsNullOrWhiteSpace($VpsUser) -and $saved) { $VpsUser = $saved.vps_user }
if ($VpsPort -eq 22 -and $saved -and $saved.vps_port) { $VpsPort = [int]$saved.vps_port }
if ([string]::IsNullOrWhiteSpace($SshKey) -and $saved -and $saved.ssh_key) { $SshKey = $saved.ssh_key }
if ([string]::IsNullOrWhiteSpace($PubKey) -and $saved) { $PubKey = $saved.pubkey_hex }
if ($RemoteDir -eq "/var/lib/lexora-trainer" -and $saved -and $saved.remote_dir) { $RemoteDir = $saved.remote_dir }
if ([string]::IsNullOrWhiteSpace($BaseModel) -and $saved -and $saved.base_model) { $BaseModel = $saved.base_model }
if ([string]::IsNullOrWhiteSpace($InstallDir) -and $saved -and $saved.install_dir) { $InstallDir = $saved.install_dir }

if ([string]::IsNullOrWhiteSpace($VpsHost) -or [string]::IsNullOrWhiteSpace($VpsUser) -or [string]::IsNullOrWhiteSpace($PubKey)) {
    Write-Error "首次运行请提供 -VpsHost、-VpsUser 和 -PubKey（部署 VPS 后会自动打印该命令）。"
    exit 1
}

if ([string]::IsNullOrWhiteSpace($BaseModel)) {
    $candidates = @(
        (Join-Path $RepoRoot "models\weights\v3_gru_6m_kd_20261206_113634.lxmd"),
        (Join-Path $env:LOCALAPPDATA "Lexora\models\lexora-context-lm.lxmd"),
        "C:\Program Files\Lexora\models\lexora-context-lm.lxmd"
    )
    foreach ($c in $candidates) {
        if (Test-Path $c) { $BaseModel = $c; break }
    }
}
if ([string]::IsNullOrWhiteSpace($BaseModel) -or !(Test-Path $BaseModel)) {
    Write-Error "未找到本地冻结基座模型，请通过 -BaseModel 指定 v3_gru_6m_kd .lxmd 路径。"
    exit 1
}

# 保存配置方便以后零参数一键拉取
New-Item -ItemType Directory -Force -Path $ConfigDir | Out-Null
@{
    vps_host    = $VpsHost
    vps_user    = $VpsUser
    vps_port    = $VpsPort
    ssh_key     = $SshKey
    pubkey_hex  = $PubKey.Trim()
    remote_dir  = $RemoteDir
    base_model  = $BaseModel
    install_dir = $InstallDir
} | ConvertTo-Json | Set-Content -Encoding UTF8 $ConfigPath

# 查找本地验签工具（优先 Release 单二进制，其次 Debug）
$TrainerBin = $null
foreach ($b in @(
    (Join-Path $RepoRoot "target\release\lexora-personal-trainer.exe"),
    (Join-Path $RepoRoot "target\debug\lexora-personal-trainer.exe")
)) {
    if (Test-Path $b) { $TrainerBin = $b; break }
}
if (-not $TrainerBin) {
    Write-Host "==> 首次编译本地验签工具 (lexora-personal-trainer)..."
    Push-Location $RepoRoot
    try {
        cargo build --release -p lexora-personal-trainer
        if ($LASTEXITCODE -ne 0) { throw "编译 lexora-personal-trainer 失败" }
    } finally {
        Pop-Location
    }
    $TrainerBin = Join-Path $RepoRoot "target\release\lexora-personal-trainer.exe"
}

$SshTarget = "${VpsUser}@${VpsHost}"
$ScpArgs = @("-P", "$VpsPort")
$SshArgs = @("-p", "$VpsPort")
if (-not [string]::IsNullOrWhiteSpace($SshKey)) {
    if (!(Test-Path $SshKey)) { throw "找不到 SSH 私钥文件: $SshKey" }
    $ScpArgs += @("-i", $SshKey)
    $SshArgs += @("-i", $SshKey)
}

# 可选：推送本地习惯 JSONL 到 VPS inbox
if (-not [string]::IsNullOrWhiteSpace($PushHabits)) {
    if (!(Test-Path $PushHabits)) { throw "找不到习惯文件: $PushHabits" }
    $stamp = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $remoteFile = "${RemoteDir}/inbox/client-${stamp}.jsonl"
    Write-Host "==> 推送本地脱敏习惯到 ${SshTarget}:${remoteFile} ..."
    & scp @ScpArgs $PushHabits "${SshTarget}:${remoteFile}"
    if ($LASTEXITCODE -ne 0) { throw "scp 推送失败" }
}

if ($TriggerTrain) {
    Write-Host "==> 触发 VPS 立即执行一轮归档与增量训练..."
    & ssh @SshArgs $SshTarget "chown -R lexora-trainer:lexora-trainer ${RemoteDir}/inbox && systemctl start lexora-personal-trainer.service"
    if ($LASTEXITCODE -ne 0) { throw "远程触发训练失败" }
}

# 拉取 current.lxmd + current.sig.json 到临时目录
$TmpDir = Join-Path $env:TEMP ("lexora-pull-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
try {
    $TmpAdapter = Join-Path $TmpDir "current.lxmd"
    $TmpSig = Join-Path $TmpDir "current.sig.json"

    Write-Host "==> 从 ${SshTarget} 拉取最新个人模型与签名..."
    & scp @ScpArgs "${SshTarget}:${RemoteDir}/artifacts/current.lxmd" $TmpAdapter
    if ($LASTEXITCODE -ne 0) { throw "拉取 current.lxmd 失败（请确认 VPS 至少已通过一次质检发布）" }
    & scp @ScpArgs "${SshTarget}:${RemoteDir}/artifacts/current.sig.json" $TmpSig
    if ($LASTEXITCODE -ne 0) { throw "拉取 current.sig.json 失败" }

    Write-Host "==> 执行 Ed25519 验签 + 基座 SHA-256 绑定核验..."
    $verifyJson = & $TrainerBin verify `
        --adapter $TmpAdapter `
        --sig $TmpSig `
        --pubkey $PubKey.Trim() `
        --base-model $BaseModel
    if ($LASTEXITCODE -ne 0) { throw "验签或基座绑定校验失败，已拒绝安装！" }
    $verifyInfo = $verifyJson | ConvertFrom-Json

    # 原子安装到本地用户目录 %LOCALAPPDATA%\Lexora\models\
    $TargetDirs = @((Join-Path $env:LOCALAPPDATA "Lexora\models"))
    if (-not [string]::IsNullOrWhiteSpace($InstallDir) -and (Test-Path $InstallDir)) {
        $TargetDirs += (Join-Path $InstallDir "models")
    }

    foreach ($dir in $TargetDirs) {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        $dstModel = Join-Path $dir "personal-adapter.lxmd"
        $dstSha   = Join-Path $dir "personal-adapter.sha256"
        $dstSig   = Join-Path $dir "personal-adapter.sig.json"
        Copy-Item -Force $TmpAdapter "$dstModel.tmp"
        Move-Item -Force "$dstModel.tmp" $dstModel
        Set-Content -NoNewline -Encoding ASCII $dstSha $verifyInfo.adapter_sha256
        Copy-Item -Force $TmpSig $dstSig
        Write-Host "    已安装 -> $dstModel"
    }

    # 递增 HKCU\Software\Lexora\Alpha\AdapterGen，触发正在运行的 LexoraTip.dll 自动热重载
    $regPath = "HKCU:\Software\Lexora\Alpha"
    if (!(Test-Path $regPath)) { New-Item -Path $regPath -Force | Out-Null }
    $curGen = 0
    try { $curGen = [int](Get-ItemPropertyValue -Path $regPath -Name "AdapterGen" -ErrorAction Stop) } catch { $curGen = 0 }
    New-ItemProperty -Path $regPath -Name "AdapterGen" -Value ($curGen + 1) -PropertyType DWord -Force | Out-Null

    Write-Host ""
    Write-Host "✅ 拉取并验签成功！" -ForegroundColor Green
    Write-Host "   版本   : $($verifyInfo.version)"
    Write-Host "   体积   : $([math]::Round($verifyInfo.bytes / 1024.0, 1)) KiB"
    Write-Host "   SHA256 : $($verifyInfo.adapter_sha256)"
    Write-Host "   说明   : 已通知运行中的应用在下一次按键/切焦点时自动热加载；以后直接运行 .\scripts\pull-personal-adapter.ps1 即可。"
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $TmpDir
}
