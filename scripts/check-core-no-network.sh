#!/usr/bin/env bash
# 确认 core/* 不链接任何网络代码（docs/architecture.md §1「进程与权限隔离」）。
# 只有同步代理（agent/）允许联网；输入法进程链接的核心库必须完全离线。
set -euo pipefail
cd "$(dirname "$0")/.."

# HTTP / TLS / 套接字 / 异步运行时相关 crate。
banned='^(ureq|ureq-proto|reqwest|hyper|hyper-util|h2|h3|http|http-body|rustls|rustls-platform-verifier|tokio-rustls|native-tls|openssl|openssl-sys|tokio|mio|socket2|curl|curl-sys|isahc|tungstenite|quinn|async-std|smol|lexora-sync-agent)$'
status=0

for manifest in core/*/Cargo.toml; do
  pkg=$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$manifest" | head -n1)
  # 所有目标平台、所有特性下的普通依赖与构建依赖。
  deps=$(cargo tree --locked -p "$pkg" --all-features --target all -e normal,build \
    --prefix none --format '{p}' | awk '{print $1}' | sort -u)
  hits=$(grep -E "$banned" <<<"$deps" || true)
  if [[ -n "$hits" ]]; then
    echo "错误：$pkg 依赖网络相关 crate：" >&2
    sed 's/^/  /' <<<"$hits" >&2
    status=1
  fi
done

# 源码中直接使用标准库网络接口。
if grep -rnE 'std::net|TcpStream|TcpListener|UdpSocket' core/*/src; then
  echo "错误：core/* 源码使用了网络接口" >&2
  status=1
fi

if [[ $status -eq 0 ]]; then
  echo "core/* 无网络依赖"
fi
exit $status
