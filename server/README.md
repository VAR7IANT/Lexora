# lexora-server：自托管同步服务器

实现 [LXS v1 同步协议](../docs/sync-protocol.md) 的服务器端。服务器**只保存密文与公开元数据**：信封内容、封装密钥都是客户端加密后的字节，服务器没有任何解密密钥。它只负责：

- 验证设备日志的哈希链与 Ed25519 签名，维护有效设备集合；
- 用挑战-签名认证设备，签发不透明令牌（数据库只存令牌的 SHA-256）；
- 校验信封格式、发送设备签名与 `seq` / `prev_hash` 连续性，拒绝同序号不同内容（409）；
- 按顺序强制配对步骤（二维码 MAC 与带承诺的 SAS），并在批准前确认新设备已写入设备日志；
- 恢复身份只能拿到 15 分钟、只用一次的受限令牌。

## 运行

需要 Go 1.26+，纯 Go 实现（SQLite 使用 `modernc.org/sqlite`，无需 cgo）。

```sh
cd server
go build -o lexora-server ./cmd/lexora-server

# 生成一次性注册邀请码（默认 7 天有效），交给要注册的设备
./lexora-server invite -db /var/lib/lexora/lexora.db

# 启动；-origin 必须与客户端填写的服务器地址完全一致（写入认证签名消息）
LEXORA_ADMIN_TOKEN=<随机长字符串> ./lexora-server serve \
  -db /var/lib/lexora/lexora.db \
  -origin https://sync.example.org \
  -listen 127.0.0.1:8080 -admin-listen 127.0.0.1:8081
```

建议放在 TLS 反向代理（Caddy、nginx）之后，并只把 `/v1/` 暴露到公网；此时加 `-trust-proxy` 让限速按真实客户端 IP 计算。也可用 `-tls-cert` / `-tls-key` 直接提供 HTTPS。

管理接口在独立地址上，需要 `Authorization: Bearer $LEXORA_ADMIN_TOKEN`（未设置则全部拒绝），只能看到元数据：

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/admin/v1/accounts` | 账户、日志条目数、信封数、占用字节、最后同步时间 |
| POST | `/admin/v1/invites` | 生成邀请码 |

## 限制与默认值

| 项目 | 值 |
| --- | --- |
| 请求体 | 4 MiB；`POST /v1/envelopes` 64 MiB（仅快照信封可超过 4 MiB） |
| 挑战 | 60 秒、单次使用 |
| 令牌 | 设备 1 小时；恢复身份 15 分钟且追加一次日志后作废 |
| 配对 | 10 分钟过期；配对码单次使用；会话失败 5 次作废 |
| 限速 | 认证与配对读写每 IP 每分钟 20 次；按配对码加入每 IP 每 10 分钟 5 次 |

撤销设备时，该设备的全部令牌在同一事务中删除。

## 备份

数据库是单个 SQLite 文件（WAL 模式）。用 `sqlite3 lexora.db ".backup backup.db"` 做在线备份。从旧备份恢复后，客户端会按协议检测回滚并重新上传本地较新的信封（§9）。

## 开发

```sh
go vet ./... && go test -race ./...
```

`internal/protocol` 与 Rust `lexora-sync` 的 JSON 与签名字节格式必须一致（ID、公钥、签名均为小写十六进制，信封与封装密钥为 Base64url）。
