#!/usr/bin/env bash
# Lexora 本地输入法一键拉取并验签个人习惯模型（Linux / macOS）
# 首次运行：
#   bash scripts/pull-personal-adapter.sh --host <VPS_IP> --user <SSH_USER> --pubkey <64-hex>
# 之后直接零参数运行：
#   bash scripts/pull-personal-adapter.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
CFG_DIR="${HOME}/.lexora"
CFG_FILE="${CFG_DIR}/personal-trainer.env"

VPS_HOST=""
VPS_USER=""
VPS_PORT="22"
PUBKEY=""
REMOTE_DIR="/var/lib/lexora-trainer"
BASE_MODEL=""
PUSH_HABITS=""
TRIGGER_TRAIN="0"

[[ -f "$CFG_FILE" ]] && source "$CFG_FILE"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --host) VPS_HOST="$2"; shift 2 ;;
    --user) VPS_USER="$2"; shift 2 ;;
    --port) VPS_PORT="$2"; shift 2 ;;
    --pubkey) PUBKEY="$2"; shift 2 ;;
    --remote-dir) REMOTE_DIR="$2"; shift 2 ;;
    --base-model) BASE_MODEL="$2"; shift 2 ;;
    --push-habits) PUSH_HABITS="$2"; shift 2 ;;
    --trigger-train) TRIGGER_TRAIN="1"; shift ;;
    -h|--help) sed -n '2,6p' "$0"; exit 0 ;;
    *) echo "Unknown arg: $1" >&2; exit 1 ;;
  esac
done

if [[ -z "$VPS_HOST" || -z "$VPS_USER" || -z "$PUBKEY" ]]; then
  echo "首次运行请传入 --host、--user 和 --pubkey" >&2
  exit 1
fi

if [[ -z "$BASE_MODEL" ]]; then
  BASE_MODEL="$REPO_DIR/models/weights/v3_gru_6m_kd_20261206_113634.lxmd"
fi
if [[ ! -f "$BASE_MODEL" ]]; then
  echo "未找到基座模型，请通过 --base-model 指定" >&2
  exit 1
fi

mkdir -p "$CFG_DIR"
cat >"$CFG_FILE" <<EOF
VPS_HOST=$(printf '%q' "$VPS_HOST")
VPS_USER=$(printf '%q' "$VPS_USER")
VPS_PORT=$(printf '%q' "$VPS_PORT")
PUBKEY=$(printf '%q' "$PUBKEY")
REMOTE_DIR=$(printf '%q' "$REMOTE_DIR")
BASE_MODEL=$(printf '%q' "$BASE_MODEL")
EOF
chmod 600 "$CFG_FILE"

TRAINER_BIN="$REPO_DIR/target/release/lexora-personal-trainer"
if [[ ! -x "$TRAINER_BIN" ]]; then
  (cd "$REPO_DIR" && cargo build --release -p lexora-personal-trainer)
fi

if [[ -n "$PUSH_HABITS" ]]; then
  STAMP="$(date +%s)"
  scp -P "$VPS_PORT" "$PUSH_HABITS" "${VPS_USER}@${VPS_HOST}:${REMOTE_DIR}/inbox/client-${STAMP}.jsonl"
fi
if [[ "$TRIGGER_TRAIN" == "1" ]]; then
  ssh -p "$VPS_PORT" "${VPS_USER}@${VPS_HOST}" "sudo systemctl start lexora-personal-trainer.service"
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

scp -P "$VPS_PORT" "${VPS_USER}@${VPS_HOST}:${REMOTE_DIR}/artifacts/current.lxmd" "$TMP_DIR/current.lxmd"
scp -P "$VPS_PORT" "${VPS_USER}@${VPS_HOST}:${REMOTE_DIR}/artifacts/current.sig.json" "$TMP_DIR/current.sig.json"

VERIFY_OUT="$("$TRAINER_BIN" verify \
  --adapter "$TMP_DIR/current.lxmd" \
  --sig "$TMP_DIR/current.sig.json" \
  --pubkey "$PUBKEY" \
  --base-model "$BASE_MODEL")"
ADAPTER_SHA="$(printf '%s' "$VERIFY_OUT" | sed -n 's/.*"adapter_sha256": *"\([0-9a-fA-F]\{64\}\)".*/\1/p')"

DEST_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/lexora/models"
mkdir -p "$DEST_DIR"
cp "$TMP_DIR/current.lxmd" "$DEST_DIR/personal-adapter.lxmd.tmp"
mv "$DEST_DIR/personal-adapter.lxmd.tmp" "$DEST_DIR/personal-adapter.lxmd"
printf '%s' "$ADAPTER_SHA" > "$DEST_DIR/personal-adapter.sha256"
cp "$TMP_DIR/current.sig.json" "$DEST_DIR/personal-adapter.sig.json"

echo "✅ 已验签并安装到 $DEST_DIR/personal-adapter.lxmd"
echo "$VERIFY_OUT"
