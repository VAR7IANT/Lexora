# lexora-sync-agent

Lexora 同步代理：架构中**唯一允许联网**的组件（见 [架构设计](../docs/architecture.md)）。输入法进程与 `core/*` 不链接任何网络代码（`scripts/check-core-no-network.sh` 在 CI 中检查）。

代理与自托管同步服务器（[`server/`](../server/README.md)）通信，只发送：

- 设备日志条目（公开数据与签名）；
- 封装后的纪元密钥；
- 加密信封（XChaCha20-Poly1305，设备签名，按 256 字节填充）。

明文只在本进程内存中由 `lexora-sync` 解密后合并进本地词库。可持久化的 `AgentState` 只含公开元数据与本设备签发的密文信封，不含任何密钥。

## 传输安全

- rustls + ring，信任操作系统证书库（不捆绑 webpki-roots）；
- 只接受 `https://` 服务器地址，`http://` 仅限回环地址（本地测试）；
- 不跟随重定向，令牌不会被转发到其他主机；
- 服务器地址同时写入认证签名消息（§6），一台服务器无法把挑战转发给另一台。

## 主要接口

| 接口 | 说明 |
| --- | --- |
| `SyncAgent::create_account` | 首台设备创建账户，返回只显示一次的恢复密钥 |
| `SyncAgent::open` | 用保存的 `AgentState` 重新打开（设备日志必须延续已保存的链头） |
| `SyncAgent::sync` | 一轮同步，返回 `SyncReport`（合并数、上传数、拒绝数、服务器回滚、疑似隐藏数据等） |
| `pair_qr_begin` / `pair_qr_finish`，`PendingJoin::join_qr` | 二维码配对（配对秘密只在二维码中） |
| `pair_sas_*`，`SasJoin` | 配对码 + 带承诺的 SAS |
| `SyncAgent::recover` | 所有设备丢失时用恢复密钥加入 |
| `revoke` / `rotate_epoch` / `rotate_recovery` | 撤销设备、轮换纪元、更换恢复密钥 |

## 端到端测试

```sh
scripts/e2e-sync.sh        # 构建 Go 服务器并运行 agent/tests/e2e.rs
```

每个测试启动独立的 `lexora-server` 进程（回环地址、临时 SQLite），覆盖协议 §12 场景，并在服务器落盘数据中搜索测试词条明文（应为零命中）。未设置 `LEXORA_SERVER_BIN` 时 `cargo test` 会跳过这些测试。
