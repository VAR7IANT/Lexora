<#
.SYNOPSIS
  一键启用/卸载 Lexora 个人习惯模型后台实时自动同步（开机静默自启，无窗口弹窗）。
.EXAMPLE
  # 开启开机自启并立即在后台运行：
  .\scripts\install-auto-sync.ps1

  # 卸载并停止后台同步：
  .\scripts\install-auto-sync.ps1 -Uninstall
#>
[CmdletBinding()]
param(
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"

$TaskName    = "LexoraPersonalAdapterAutoSync"
$SyncScript  = (Resolve-Path (Join-Path $PSScriptRoot "auto-sync-adapter.ps1")).Path
$LauncherDir = Join-Path $env:LOCALAPPDATA "Lexora"
$VbsPath     = Join-Path $LauncherDir "auto-sync-hidden.vbs"

if ($Uninstall) {
    try {
        Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction SilentlyContinue
    } catch {}
    Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -like "*auto-sync-adapter.ps1*" } |
        ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Remove-Item -Force -ErrorAction SilentlyContinue $VbsPath
    Write-Host "✅ 已停止并卸载后台自动同步任务 ($TaskName)。" -ForegroundColor Green
    exit 0
}

$ConfigPath = Join-Path $env:USERPROFILE ".lexora\personal-trainer.json"
if (!(Test-Path $ConfigPath)) {
    Write-Error "未找到 VPS 配置 ($ConfigPath)，请先运行一次 pull-personal-adapter.ps1 完成首次绑定。"
    exit 1
}

New-Item -ItemType Directory -Force -Path $LauncherDir | Out-Null

# 使用 3 行 VBScript 包装启动 PowerShell，彻底消除计划任务拉起时的控制台黑框闪烁
$vbsContent = @"
Set sh = CreateObject("WScript.Shell")
sh.Run "powershell.exe -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File ""$SyncScript""", 0, False
"@
Set-Content -Path $VbsPath -Value $vbsContent -Encoding ASCII

$action   = New-ScheduledTaskAction -Execute "wscript.exe" -Argument "//B //NoLogo `"$VbsPath`""
$trigger  = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -MultipleInstances IgnoreNew `
    -RestartCount 3 `
    -RestartInterval (New-TimeSpan -Minutes 2)

Register-ScheduledTask `
    -TaskName $TaskName `
    -Action $action `
    -Trigger $trigger `
    -Settings $settings `
    -Description "Lexora 个人习惯增量同步与 PersonalAdapter 自动验签热更新守护进程" `
    -Force | Out-Null

Start-ScheduledTask -TaskName $TaskName

Write-Host "✅ 已启用 Lexora 实时后台自动同步（开机静默自启，无弹窗）！" -ForegroundColor Green
Write-Host "   计划任务 : $TaskName"
Write-Host "   日志文件 : $LauncherDir\auto-sync.log"
Write-Host "   停用卸载 : $PSScriptRoot\install-auto-sync.ps1 -Uninstall"
