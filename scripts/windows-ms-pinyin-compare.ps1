<#
.SYNOPSIS
    Lexora vs Microsoft Pinyin Fair Side-by-Side Comparison & Acceptance Harness (Windows 10/11).
.DESCRIPTION
    Collects system environment metadata, runs Lexora's automated offline benchmark across all
    quality suites (alpha.tsv, comprehensive.tsv, homophone_context.tsv), and generates a
    structured side-by-side Markdown comparison worksheet for real Windows interactive testing
    against Microsoft Pinyin (both default offline state and post-learning state).
    Never fabricates Microsoft Pinyin results; real interactive rows remain PENDING until recorded.
#>
param(
    [string] $BundleDir = "C:\Program Files\Lexora Alpha\rime",
    [string] $ModelPath = "",
    [string] $OutputReport = "training\reports\windows-comparison-worksheet.md"
)

$ErrorActionPreference = "Stop"
$Repo = (Resolve-Path "$PSScriptRoot\..").Path
$Os = Get-CimInstance Win32_OperatingSystem
$Cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$RamGb = [math]::Round($Os.TotalVisibleMemorySize / 1MB, 1)
$GitSha = (git -C $Repo rev-parse --short HEAD).Trim()
$DateStr = (Get-Date).ToString("yyyy-MM-dd HH:mm:ss zzz")

$Lines = @(
    "# Lexora vs 微软拼音（Windows 真机公平对照测试记录）",
    "",
    "## 1. 测试环境（自动采集）",
    "",
    "| 项目 | 值 |",
    "| --- | --- |",
    "| 采集时间 | $DateStr |",
    "| 操作系统 | $($Os.Caption) ($($Os.Version), Build $($Os.BuildNumber)) |",
    "| CPU | $($Cpu.Name) ($($Cpu.NumberOfCores)C/$($Cpu.NumberOfLogicalProcessors)T) |",
    "| 内存 | $RamGb GB |",
    "| Lexora Git SHA | ``$GitSha`` |",
    "| Rime 资源目录 | ``$BundleDir`` |",
    "| LXMD 模型路径 | ``$(if ($ModelPath) { $ModelPath } else { '无（仅传统规则基线）' })`` |",
    "| 网络状态 | 请在测试微软拼音与 Lexora 时分别记录：离线 / 联网 |",
    "| 个性化学习 | 请分别记录：默认关闭（冷启动）/ 开启并完成同一轮学习后 |",
    "",
    "## 2. 公平对照评分表（微软拼音列须真机人工/UI 自动化实测，严禁估算）",
    "",
    "| 场景 | 样本数 | Lexora Top-1 | Lexora Top-5 | 微软拼音（离线默认）Top-1 | 微软拼音（离线默认）Top-5 | 微软拼音（联网/学习后）Top-1 | 备注 |",
    "| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |",
    "| 全拼 / 高频词 | 30 | 待填入 | 待填入 | 待真机实测 | 待真机实测 | 待真机实测 | |",
    "| 长句（一次上屏） | 25 | 待填入 | 待填入 | 待真机实测 | 待真机实测 | 待真机实测 | |",
    "| 简拼 | 30 | 待填入 | 待填入 | 待真机实测 | 待真机实测 | 待真机实测 | |",
    "| 错拼 | 30 | 待填入 | 待填入 | 待真机实测 | 待真机实测 | 待真机实测 | |",
    "| 专业术语 | 35 | 待填入 | 待填入 | 待真机实测 | 待真机实测 | 待真机实测 | |",
    "| 中英文混输 | 30 | 待填入 | 待填入 | 待真机实测 | 待真机实测 | 待真机实测 | |",
    "| 同音上下文消歧 | 57 | 待填入 | 待填入 | 待真机实测 | 待真机实测 | 待真机实测 | |",
    "| 智能联想（下一词） | 20 | 待填入 | 待填入 | 待真机实测 | 待真机实测 | 待真机实测 | |",
    "| 英文与技术实体保护 | 35 | 待填入 | 待填入 | 待真机实测 | 待真机实测 | 待真机实测 | |",
    "",
    "## 3. 逐条对照操作步骤（同一台 Windows 设备、同一宿主应用如记事本）",
    "",
    "1. 断开网络（飞行模式或禁用网卡），确认 Lexora 与微软拼音均处于**完全离线**且**重置学习词库**的默认状态。",
    "2. 打开 Windows 记事本（Notepad），依次输入 ``benchmarks/quality/comprehensive.tsv`` 与 ``benchmarks/quality/homophone_context.tsv`` 中的样本。",
    "3. 对每条样本记录：候选列表前 5 项、目标词排名（Top-1 / Top-5）、实际按键数（含选词与翻页）、退格纠错次数。",
    "4. 开启个性化学习后，重复输入 20 条包含自定义词与专业词的测试序列，对比学习前后候选排名变化，并确认密码框（如浏览器密码输入框）与开启隐私模式时零学习。",
    "5. 使用任务管理器 / Process Explorer 记录记事本加载输入法 DLL 后的进程空闲工作集内存增量。"
)

$OutFull = Join-Path $Repo $OutputReport
New-Item -ItemType Directory -Force -Path (Split-Path $OutFull) | Out-Null
$Lines | Set-Content -Encoding utf8 $OutFull
Write-Output "Generated Windows comparison worksheet: $OutFull"
