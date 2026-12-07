#!/usr/bin/env bash
# Lexora 1C2G VPS 一键部署脚本（Ubuntu / Debian x86_64/arm64）
# 用法示例：
#   sudo bash deploy/personal-trainer/install-vps.sh \
#     --base-model /tmp/v3_gru_6m_kd_20261206_113634.lxmd
# 可选参数：
#   --bin <prebuilt-binary>   使用已编译好的二进制（跳过在 1C2G 上编译）
#   --repo <dir>              本地 Lexora 仓库路径（默认自动定位脚本所在仓库）
#   --replay <replay.txt>     通用中文回放文本（可选，推荐 500~2000 行）
#   --gate-tsv <tsv>          通用困难同音门禁集（默认使用仓库内 homophone_context.tsv）
#   --base-sha256 <64-hex>    校验冻结基座 SHA-256（默认校验 v3_gru_6m_kd 官方哈希）

set -euo pipefail

DEFAULT_BASE_SHA="da784f6ec3d0164a9e294d0a18ba15c63826fef43ece3015995348f564ab26bf"
DATA_DIR="/var/lib/lexora-trainer"
BIN_DEST="/usr/local/bin/lexora-personal-trainer"
SVC_USER="lexora-trainer"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
PREBUILT_BIN=""
BASE_MODEL=""
BASE_SHA="$DEFAULT_BASE_SHA"
GATE_TSV=""
REPLAY_TXT=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --bin) PREBUILT_BIN="$2"; shift 2 ;;
    --repo) REPO_DIR="$2"; shift 2 ;;
    --base-model) BASE_MODEL="$2"; shift 2 ;;
    --base-sha256) BASE_SHA="$2"; shift 2 ;;
    --gate-tsv) GATE_TSV="$2"; shift 2 ;;
    --replay) REPLAY_TXT="$2"; shift 2 ;;
    -h|--help)
      sed -n '2,12p' "$0"
      exit 0
      ;;
    *) echo "Unknown option: $1" >&2; exit 1 ;;
  esac
done

if [[ "${EUID:-$(id -u)}" -ne 0 ]]; then
  echo "请使用 sudo 运行本脚本：sudo bash $0 ..." >&2
  exit 1
fi

if [[ -z "$BASE_MODEL" ]]; then
  CAND="$REPO_DIR/models/weights/v3_gru_6m_kd_20261206_113634.lxmd"
  if [[ -f "$CAND" ]]; then
    BASE_MODEL="$CAND"
  else
    echo "错误：未找到冻结基座模型，请通过 --base-model 指定 v3_gru_6m_kd_20261206_113634.lxmd 路径" >&2
    exit 1
  fi
fi

if [[ -z "$GATE_TSV" ]]; then
  GATE_TSV="$REPO_DIR/benchmarks/quality/homophone_context.tsv"
fi

echo "==> [1/6] 校验基座模型 SHA-256..."
ACTUAL_SHA="$(sha256sum "$BASE_MODEL" | awk '{print $1}')"
if [[ -n "$BASE_SHA" && "${ACTUAL_SHA,,}" != "${BASE_SHA,,}" ]]; then
  echo "错误：基座 SHA-256 不匹配！期望 $BASE_SHA，实际 $ACTUAL_SHA" >&2
  exit 1
fi
echo "    OK: $ACTUAL_SHA"

echo "==> [2/6] 准备 lexora-personal-trainer 二进制..."
if [[ -n "$PREBUILT_BIN" ]]; then
  install -m 0755 "$PREBUILT_BIN" "$BIN_DEST"
else
  # 1C2G 保护：如果总内存+swap 小于 3GB，自动创建 2G swap 防止 rustc OOM
  TOTAL_MEM_MB="$(free -m | awk '/Mem:/ {print $2}')"
  TOTAL_SWAP_MB="$(free -m | awk '/Swap:/ {print $2}')"
  if (( TOTAL_MEM_MB + TOTAL_SWAP_MB < 3000 )) && [[ ! -f /swapfile ]]; then
    echo "    检测到低运存环境 (${TOTAL_MEM_MB}MB RAM + ${TOTAL_SWAP_MB}MB Swap)，创建 2G 临时 Swap..."
    fallocate -l 2G /swapfile && chmod 600 /swapfile && mkswap /swapfile && swapon /swapfile
  fi

  if ! command -v cc >/dev/null 2>&1; then
    apt-get update -y && apt-get install -y build-essential pkg-config curl
  fi
  if ! command -v cargo >/dev/null 2>&1; then
    if [[ -x "$HOME/.cargo/bin/cargo" ]]; then
      export PATH="$HOME/.cargo/bin:$PATH"
    else
      echo "    安装 Rust 工具链..."
      curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
      export PATH="$HOME/.cargo/bin:$PATH"
    fi
  fi

  echo "    单线程安全编译 Release 二进制 (CARGO_BUILD_JOBS=1)..."
  (cd "$REPO_DIR" && CARGO_BUILD_JOBS=1 cargo build --release -p lexora-personal-trainer)
  install -m 0755 "$REPO_DIR/target/release/lexora-personal-trainer" "$BIN_DEST"
fi

echo "==> [3/6] 初始化系统用户与数据目录 ($DATA_DIR)..."
if ! id -u "$SVC_USER" >/dev/null 2>&1; then
  useradd --system --home "$DATA_DIR" --shell /usr/sbin/nologin "$SVC_USER"
fi
mkdir -p "$DATA_DIR"/{base,inbox/processed,keys,artifacts}
install -m 0644 "$BASE_MODEL" "$DATA_DIR/base/base.lxmd"
if [[ -f "$GATE_TSV" ]]; then
  install -m 0644 "$GATE_TSV" "$DATA_DIR/base/homophone_context.tsv"
fi
if [[ -n "$REPLAY_TXT" && -f "$REPLAY_TXT" ]]; then
  install -m 0644 "$REPLAY_TXT" "$DATA_DIR/base/replay.txt"
fi
chown -R "$SVC_USER:$SVC_USER" "$DATA_DIR"

echo "==> [4/6] 初始化 Ed25519 签名密钥对（如已存在则保留）..."
if [[ ! -f "$DATA_DIR/keys/adapter_signing.key" ]]; then
  sudo -u "$SVC_USER" "$BIN_DEST" keygen --out-dir "$DATA_DIR/keys" >/dev/null
fi
PUBKEY_HEX="$(tr -d '[:space:]' < "$DATA_DIR/keys/adapter_verifying.pub")"

echo "==> [5/6] 写入并启用 1C2G 限流 systemd 定时任务..."
REPLAY_ARG=""
if [[ -f "$DATA_DIR/base/replay.txt" ]]; then
  REPLAY_ARG="--replay $DATA_DIR/base/replay.txt"
fi
GATE_ARG=""
if [[ -f "$DATA_DIR/base/homophone_context.tsv" ]]; then
  GATE_ARG="--gate-tsv $DATA_DIR/base/homophone_context.tsv"
fi

cat >/etc/systemd/system/lexora-personal-trainer.service <<EOF
[Unit]
Description=Lexora Personal Habit Archiver & Frozen-Base Adapter Trainer (1C2G Polite Worker)
After=network-online.target

[Service]
Type=oneshot
User=$SVC_USER
Group=$SVC_USER
WorkingDirectory=$DATA_DIR
Nice=19
IOSchedulingClass=idle
CPUQuota=60%
MemoryMax=512M
MemoryHigh=384M
NoNewPrivileges=yes
PrivateTmp=yes
ProtectSystem=strict
ProtectHome=yes
ReadWritePaths=$DATA_DIR

ExecStartPre=/bin/sh -c 'for f in $DATA_DIR/inbox/*.jsonl; do [ -e "\$f" ] || continue; $BIN_DEST ingest --db $DATA_DIR/habits.sqlite3 --input "\$f" && mv "\$f" "$DATA_DIR/inbox/processed/\$(date +%s)-\$(basename "\$f")"; done'
ExecStart=$BIN_DEST train \\
  --db $DATA_DIR/habits.sqlite3 \\
  --base-model $DATA_DIR/base/base.lxmd \\
  --base-sha256 $ACTUAL_SHA \\
  --out-dir $DATA_DIR/artifacts \\
  $GATE_ARG \\
  $REPLAY_ARG \\
  --signing-key $DATA_DIR/keys/adapter_signing.key \\
  --steps 200 \\
  --batch-size 16 \\
  --bottleneck 64 \\
  --lr 0.0008 \\
  --lambda-kl 1.5 \\
  --ema-decay 0.70 \\
  --max-seconds 600
EOF

cp "$SCRIPT_DIR/lexora-personal-trainer.timer" /etc/systemd/system/lexora-personal-trainer.timer
systemctl daemon-reload
systemctl enable --now lexora-personal-trainer.timer

echo "==> [6/6] 部署完成！"
echo "----------------------------------------------------------------"
echo "Ed25519 公钥 (请固定到客户端):"
echo "  $PUBKEY_HEX"
echo ""
echo "本地 Windows 一键拉取指令（首次会保存配置，之后直接无参运行）:"
echo "  .\\scripts\\pull-personal-adapter.ps1 -VpsHost <你的VPS_IP或域名> -VpsUser <SSH用户名> -PubKey $PUBKEY_HEX"
echo ""
echo "本地 Linux/macOS 一键拉取指令:"
echo "  bash scripts/pull-personal-adapter.sh --host <你的VPS_IP或域名> --user <SSH用户名> --pubkey $PUBKEY_HEX"
echo "----------------------------------------------------------------"
