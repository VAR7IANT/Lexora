<#
.SYNOPSIS
  Lexora 个人习惯模型实时后台自动同步守护进程（独立于输入法核心，零弹窗静默运行）。
.DESCRIPTION
  每隔 PollSeconds 秒检查：
  1. 本机 DPAPI 加密学习日志 (%LOCALAPPDATA%\Lexora\learning_log.dat) 是否有新词增量；
     若有（且未开启隐私模式），在内存中解密并仅提取自上次同步以来的增量事件，
     加密通过 SSH(scp) 推入 VPS inbox/ 并立即清理临时文件。
  2. VPS 上 /var/lib/lexora-trainer/artifacts/current.sig.json 的 adapter_sha256 是否更新；
     若有新版本，自动调用 pull-personal-adapter.ps1 完成 Ed25519 验签、原子安装与热重载。
#>
[CmdletBinding()]
param(
    [int]$PollSeconds = 30,
    [int]$MinPushIntervalSeconds = 90,
    [int]$MinDeltaEvents = 5,
    [int]$PullCheckSeconds = 45,
    [switch]$Once,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

Add-Type -AssemblyName System.Security

$ConfigPath    = Join-Path $env:USERPROFILE ".lexora\personal-trainer.json"
$WatermarkPath = Join-Path $env:USERPROFILE ".lexora\sync-watermark.json"
$LocalDataDir  = Join-Path $env:LOCALAPPDATA "Lexora"
$LearningDat   = Join-Path $LocalDataDir "learning_log.dat"
$LocalShaPath  = Join-Path $LocalDataDir "models\personal-adapter.sha256"
$LogPath       = Join-Path $LocalDataDir "auto-sync.log"
$PullScript    = Join-Path $PSScriptRoot "pull-personal-adapter.ps1"

function Write-SyncLog([string]$msg) {
    $line = "[$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')] $msg"
    if ($Once -or $DryRun) { Write-Host $line }
    try {
        if (!(Test-Path $LocalDataDir)) { New-Item -ItemType Directory -Force -Path $LocalDataDir | Out-Null }
        if ((Test-Path $LogPath) -and ((Get-Item $LogPath).Length -gt 1048576)) {
            Move-Item -Force $LogPath "$LogPath.1" -ErrorAction SilentlyContinue
        }
        Add-Content -Path $LogPath -Value $line -Encoding UTF8
    } catch {}
}

function Test-PrivacyMode {
    try {
        $v = Get-ItemPropertyValue -Path "HKCU:\Software\Lexora\Alpha" -Name "Private" -ErrorAction Stop
        return ([int]$v) -ne 0
    } catch {
        return $false
    }
}

# 与 clients/windows/src/learning_log.h 完全一致的 DPAPI 解密与 LXLG v1/v2 二进制解析
function Read-LocalLearningEntries {
    if (!(Test-Path $LearningDat)) { return @() }
    $cipher = [IO.File]::ReadAllBytes($LearningDat)
    if ($cipher.Length -eq 0) { return @() }
    $entropy = [Text.Encoding]::UTF8.GetBytes("Lexora.LearningLog.v1")
    $plain = [System.Security.Cryptography.ProtectedData]::Unprotect(
        $cipher,
        $entropy,
        [System.Security.Cryptography.DataProtectionScope]::CurrentUser
    )
    if ($plain.Length -lt 20) { return @() }

    $pos = 0
    $magic   = [BitConverter]::ToUInt32($plain, $pos); $pos += 4
    $version = [BitConverter]::ToUInt32($plain, $pos); $pos += 4
    $count   = [BitConverter]::ToUInt32($plain, $pos); $pos += 4
    $resv    = [BitConverter]::ToUInt64($plain, $pos); $pos += 8
    if ($magic -ne 0x474C584C -or ($version -ne 1 -and $version -ne 2) -or $resv -ne 0) {
        throw "learning_log.dat 格式头校验失败"
    }

    $entries = New-Object System.Collections.Generic.List[object]
    for ($i = 0; $i -lt $count; $i++) {
        if ($pos + 2 -gt $plain.Length) { break }
        $codeLen = [BitConverter]::ToUInt16($plain, $pos); $pos += 2
        if ($pos + $codeLen + 2 -gt $plain.Length) { break }
        $code = [Text.Encoding]::UTF8.GetString($plain, $pos, $codeLen); $pos += $codeLen

        $wordLen = [BitConverter]::ToUInt16($plain, $pos); $pos += 2
        if ($pos + $wordLen + 20 -gt $plain.Length) { break }
        $word = [Text.Encoding]::UTF8.GetString($plain, $pos, $wordLen); $pos += $wordLen

        $cnt       = [BitConverter]::ToUInt32($plain, $pos); $pos += 4
        $firstMs   = [BitConverter]::ToUInt64($plain, $pos); $pos += 8
        $lastMs    = [BitConverter]::ToUInt64($plain, $pos); $pos += 8
        $corr      = [uint32]0
        if ($version -eq 2) {
            if ($pos + 4 -gt $plain.Length) { break }
            $corr = [BitConverter]::ToUInt32($plain, $pos); $pos += 4
        }
        $entries.Add([pscustomobject]@{
            code        = $code
            word        = $word
            count       = $cnt
            last_seen   = $lastMs
            corrections = $corr
        })
    }
    [Array]::Clear($plain, 0, $plain.Length)
    return $entries
}

function Load-Watermark {
    $map = @{}
    if (Test-Path $WatermarkPath) {
        try {
            $obj = Get-Content $WatermarkPath -Raw -Encoding UTF8 | ConvertFrom-Json
            foreach ($prop in $obj.PSObject.Properties) {
                $map[$prop.Name] = @{
                    count       = [uint32]$prop.Value.count
                    corrections = [uint32]$prop.Value.corrections
                }
            }
        } catch {}
    }
    return $map
}

function Save-Watermark($map) {
    $dir = Split-Path $WatermarkPath -Parent
    if (!(Test-Path $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    ($map | ConvertTo-Json -Depth 4 -Compress) | Set-Content -Encoding UTF8 "$WatermarkPath.tmp"
    Move-Item -Force "$WatermarkPath.tmp" $WatermarkPath
}

function Format-JsonString([string]$s) {
    $sb = New-Object System.Text.StringBuilder
    foreach ($ch in $s.ToCharArray()) {
        switch ($ch) {
            '"'  { [void]$sb.Append('\"') }
            '\'  { [void]$sb.Append('\\') }
            "`n" { [void]$sb.Append('\n') }
            "`r" { [void]$sb.Append('\r') }
            "`t" { [void]$sb.Append('\t') }
            default { [void]$sb.Append($ch) }
        }
    }
    return $sb.ToString()
}

function Build-DeltaJsonl($entries, $watermark) {
    $lines = New-Object System.Collections.Generic.List[string]
    $nextMap = @{}
    foreach ($k in $watermark.Keys) {
        $nextMap[$k] = @{ count = $watermark[$k].count; corrections = $watermark[$k].corrections }
    }

    foreach ($e in $entries) {
        if ([string]::IsNullOrWhiteSpace($e.word) -or [string]::IsNullOrWhiteSpace($e.code)) { continue }
        $key = "$($e.code)|$($e.word)"
        $prevCnt  = [uint32]0
        $prevCorr = [uint32]0
        if ($watermark.ContainsKey($key)) {
            $prevCnt  = [uint32]$watermark[$key].count
            $prevCorr = [uint32]$watermark[$key].corrections
        }
        $deltaCnt  = if ($e.count -gt $prevCnt) { [int]($e.count - $prevCnt) } else { 0 }
        $deltaCorr = if ($e.corrections -gt $prevCorr) { [int]($e.corrections - $prevCorr) } else { 0 }
        if ($deltaCnt -le 0) { continue }

        $emit = [Math]::Min($deltaCnt, 10)
        $tsSec = [uint64]([Math]::Floor($e.last_seen / 1000.0))
        $wEsc = Format-JsonString $e.word
        $cEsc = Format-JsonString $e.code
        for ($i = 0; $i -lt $emit; $i++) {
            $isCorr = if ($i -lt $deltaCorr) { "true" } else { "false" }
            $lines.Add("{`"prefix`":`"`",`"committed`":`"$wEsc`",`"code`":`"$cEsc`",`"prev_word`":null,`"domain`":`"local`",`"was_correction`":$isCorr,`"timestamp_sec`":$tsSec}")
        }
        $nextMap[$key] = @{ count = $e.count; corrections = $e.corrections }
    }
    return @{ lines = $lines; next_watermark = $nextMap }
}

function Get-VpsConfig {
    if (!(Test-Path $ConfigPath)) { return $null }
    return (Get-Content $ConfigPath -Raw -Encoding UTF8 | ConvertFrom-Json)
}

function Get-SshBaseArgs($cfg) {
    $port = if ($cfg.vps_port) { [int]$cfg.vps_port } else { 22 }
    $sshArgs = @("-p", "$port", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10")
    $scpArgs = @("-P", "$port", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10")
    if ($cfg.ssh_key -and (Test-Path $cfg.ssh_key)) {
        $sshArgs += @("-i", $cfg.ssh_key)
        $scpArgs += @("-i", $cfg.ssh_key)
    }
    return @{ ssh = $sshArgs; scp = $scpArgs; target = "$($cfg.vps_user)@$($cfg.vps_host)"; remote_dir = if ($cfg.remote_dir) { $cfg.remote_dir } else { "/var/lib/lexora-trainer" } }
}

# 单实例互斥锁（避免重复启动多个后台同步进程）
$createdNew = $false
$mutex = New-Object System.Threading.Mutex($true, "Local\LexoraPersonalAutoSyncMutex", [ref]$createdNew)
if (-not $createdNew -and -not $Once -and -not $DryRun) {
    exit 0
}

try {
    Write-SyncLog "auto-sync started (poll=${PollSeconds}s, min_delta=${MinDeltaEvents}, once=$Once, dry_run=$DryRun)"
    $lastPushAt = [DateTime]::MinValue
    $lastPullCheckAt = [DateTime]::MinValue
    $lastDatWrite = [DateTime]::MinValue

    while ($true) {
        try {
            $cfg = Get-VpsConfig
            if (-not $cfg -or [string]::IsNullOrWhiteSpace($cfg.vps_host)) {
                Write-SyncLog "waiting for VPS config at $ConfigPath"
                if ($Once -or $DryRun) { break }
                Start-Sleep -Seconds $PollSeconds
                continue
            }

            $conn = Get-SshBaseArgs $cfg
            $now = Get-Date

            # 1. 检测本地学习日志是否有新增量（隐私模式下暂停上传）
            if ((Test-Path $LearningDat) -and -not (Test-PrivacyMode)) {
                $datWrite = (Get-Item $LearningDat).LastWriteTimeUtc
                $elapsedPush = ($now - $lastPushAt).TotalSeconds
                if ($Once -or $DryRun -or ($datWrite -ne $lastDatWrite -and $elapsedPush -ge $MinPushIntervalSeconds)) {
                    $entries = Read-LocalLearningEntries
                    $wm = Load-Watermark
                    $delta = Build-DeltaJsonl $entries $wm
                    $nLines = $delta.lines.Count

                    if ($DryRun) {
                        Write-SyncLog "DRY-RUN: decrypted $($entries.Count) entries, pending delta events=$nLines"
                        break
                    }

                    if ($nLines -ge $MinDeltaEvents -or ($Once -and $nLines -gt 0)) {
                        $stamp = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
                        $tmpFile = Join-Path $env:TEMP "lexora-delta-$stamp.jsonl"
                        try {
                            [IO.File]::WriteAllLines($tmpFile, $delta.lines, [Text.UTF8Encoding]::new($false))
                            $remotePath = "$($conn.remote_dir)/inbox/auto-$stamp.jsonl"
                            $scpA = $conn.scp
                            & scp @scpA $tmpFile "$($conn.target):$remotePath" 2>&1 | Out-Null
                            if ($LASTEXITCODE -eq 0) {
                                if ($cfg.vps_user -eq "root") {
                                    $sshA = $conn.ssh
                                    & ssh @sshA $conn.target "chown lexora-trainer:lexora-trainer '$remotePath'" 2>&1 | Out-Null
                                }
                                Save-Watermark $delta.next_watermark
                                $lastPushAt = $now
                                $lastDatWrite = $datWrite
                                Write-SyncLog "pushed $nLines delta habit events -> $remotePath"
                            } else {
                                Write-SyncLog "scp push failed (exit=$LASTEXITCODE), will retry next cycle"
                            }
                        } finally {
                            Remove-Item -Force -ErrorAction SilentlyContinue $tmpFile
                        }
                    } else {
                        $lastDatWrite = $datWrite
                    }
                }
            }

            # 2. 检测 VPS 是否有新的已签名 PersonalAdapter，有则自动验签拉取并热加载
            if ($Once -or (($now - $lastPullCheckAt).TotalSeconds -ge $PullCheckSeconds)) {
                $lastPullCheckAt = $now
                $sshA = $conn.ssh
                $sigRaw = & ssh @sshA $conn.target "cat '$($conn.remote_dir)/artifacts/current.sig.json' 2>/dev/null" 2>$null
                if ($LASTEXITCODE -eq 0 -and -not [string]::IsNullOrWhiteSpace(($sigRaw -join ""))) {
                    $sigObj = ($sigRaw -join "`n") | ConvertFrom-Json
                    $remoteSha = ($sigObj.adapter_sha256).Trim().ToLowerInvariant()
                    $localSha = ""
                    if (Test-Path $LocalShaPath) {
                        $localSha = (Get-Content $LocalShaPath -Raw).Trim().ToLowerInvariant()
                    }
                    if ($remoteSha.Length -eq 64 -and $remoteSha -ne $localSha) {
                        Write-SyncLog "new remote adapter detected ($($sigObj.version), sha=$($remoteSha.Substring(0,12))), pulling..."
                        $pullOut = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $PullScript 2>&1
                        if ($LASTEXITCODE -eq 0) {
                            Write-SyncLog "updated & hot-reloaded adapter $($sigObj.version)"
                        } else {
                            Write-SyncLog "pull failed: $($pullOut -join ' | ')"
                        }
                    }
                }
            }
        } catch {
            Write-SyncLog "cycle error: $($_.Exception.Message)"
        }

        if ($Once -or $DryRun) { break }
        Start-Sleep -Seconds ([Math]::Max($PollSeconds, 10))
    }
} finally {
    if ($createdNew) { try { $mutex.ReleaseMutex() } catch {} }
    $mutex.Dispose()
}
