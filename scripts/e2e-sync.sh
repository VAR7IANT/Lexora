#!/usr/bin/env bash
# 同步端到端联调：构建 Go 服务器，再运行 Rust 同步代理的端到端测试。
# 每个测试启动独立的服务器进程（回环地址、临时数据库），不访问外部网络。
set -euo pipefail
cd "$(dirname "$0")/.."
out="${TMPDIR:-/tmp}/lexora-e2e"
mkdir -p "$out"
(cd server && go build -o "$out/lexora-server" ./cmd/lexora-server)
LEXORA_SERVER_BIN="$out/lexora-server" LEXORA_E2E_REQUIRE=1 \
  cargo test --locked -p lexora-sync-agent --test e2e "$@"
