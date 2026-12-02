# 贡献指南

## 基本规则

1. **隐私第一**：任何代码不得在日志、错误信息、崩溃报告、测试快照中写入用户输入内容。测试数据只能使用公开、虚构的词语。
2. **不得引入网络请求**到 `core/` 与输入法前端。网络只允许出现在同步代理与服务器中。
3. **不自创密码学**：只能调用 `core/crypto` 中已有的组合函数；新增密码学用法需要 ADR 与威胁模型复审。
4. **不提交密钥**：不得提交任何真实密钥、令牌、证书私钥或用户数据。CI 会进行凭据扫描。
5. **许可证**：新增依赖必须与 `MIT OR Apache-2.0` 兼容，并在 `deny.toml` 中通过检查；新增词库必须在 `dictionaries/SOURCES.md` 记录来源与许可证。
6. **不夸大**：无法运行或未验证的功能不能写成“已完成”。更新 `docs/development-status.md`。

## 开发环境

- Rust stable（见 `rust-toolchain.toml`）
- Go ≥ 1.24
- Node.js ≥ 22（管理后台）

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd server && go vet ./... && go test ./...
```

## 提交与 PR

- 提交信息使用约定式提交（`feat:`、`fix:`、`docs:`、`test:`、`chore:`、`security:`）。
- 每个 PR 说明改动、测试方式、安全影响（是否新增持久化字段 / 网络请求 / 依赖）。
- 涉及架构变更时新增 `docs/adr/NNNN-标题.md`。
