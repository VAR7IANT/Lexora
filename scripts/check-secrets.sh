#!/usr/bin/env bash
# 简单的凭据泄露检测：扫描已跟踪文件中常见的密钥/令牌格式。
# 这是一道基础防线，不能替代专业扫描工具与人工审查。
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

patterns=(
  '-----BEGIN ([A-Z]+ )?PRIVATE KEY-----'
  'AKIA[0-9A-Z]{16}'
  'gh[pousr]_[A-Za-z0-9]{36,}'
  'github_pat_[A-Za-z0-9_]{60,}'
  'xox[baprs]-[A-Za-z0-9-]{10,}'
  'sk-[A-Za-z0-9]{32,}'
  'AIza[0-9A-Za-z_-]{35}'
)

# 测试用例中故意构造的假凭据放在带有 allow-secret-fixture 标记的行或 fixtures 目录中。
status=0
for p in "${patterns[@]}"; do
  if matches=$(git ls-files -z | xargs -0 grep -nIE -e "$p" -- 2>/dev/null \
      | grep -v 'allow-secret-fixture' \
      | grep -v '^scripts/check-secrets.sh:' \
      | grep -v '/fixtures/'); then
    echo "可能的凭据泄露（模式：$p）："
    echo "$matches" | sed -E 's/(:[0-9]+:).*/\1 <内容已隐藏>/'
    status=1
  fi
done
if [ "$status" -ne 0 ]; then
  echo "请移除上述凭据并轮换已泄露的密钥。" >&2
fi
exit "$status"
