# 端到端加密同步协议（LXS v1）

状态：**v1**。客户端协议实现位于 `core/crypto`（本地加密）与 `core/sync`（模块 6）；服务器见 `server/`（模块 7）。
本协议只组合成熟原语，不发明新的密码学构造。

## 1. 目标与非目标

**目标**
- 服务器（及其管理员、数据库窃取者）无法读取词库、短语、词频、设置的明文。
- 服务器无法伪造、篡改、重放或静默回滚数据而不被客户端发现（冻结攻击只能部分检测，见 §9）。
- 本地优先：离线可完整使用，网络恢复后增量同步；合并确定、幂等、无数据膨胀。
- 支持设备配对、撤销、密钥轮换与恢复。

**非目标**：隐藏元数据（设备数、时间、密文大小、IP）；防御已被完全控制的终端；保证可用性。

## 2. 原语

| 用途 | 算法 | 库 |
| --- | --- | --- |
| 对称加密 | XChaCha20-Poly1305（24 字节随机 nonce） | `chacha20poly1305` |
| 密钥派生 | HKDF-SHA256 | `hkdf`、`sha2` |
| 口令派生（本地备份、无安全存储时） | Argon2id（m=64 MiB, t=3, p=1，可上调） | `argon2` |
| 密钥协商 | X25519 | `x25519-dalek` |
| 签名 | Ed25519 | `ed25519-dalek` |
| 哈希 | SHA-256 | `sha2` |
| 随机数 | 操作系统 CSPRNG | `getrandom` / `rand_core::OsRng` |
| 传输 | TLS 1.3 优先（TLS 1.2 仅作兼容下限） | 平台 TLS / Go `crypto/tls` |

选择 XChaCha20-Poly1305 而非 AES-256-GCM 的原因见 [ADR-0003](adr/0003-cryptography.md)：随机 nonce 碰撞概率可忽略，且在无 AES 硬件加速的 ARM 设备上仍为常数时间。

## 3. 标识与密钥层级

```
恢复密钥 RK (32B 随机，只向用户展示一次)
 └─ HKDF(info="lexora/recovery-wrap/v1") → 恢复封装密钥 RWK
        └─ 封装每个纪元密钥（用于恢复）

纪元密钥 EK_e (32B 随机，每次轮换 e+1)
 ├─ 封装给每台有效设备的 X25519 公钥（§4.2）
 ├─ 封装给 RWK
 └─ HKDF(EK_e, info="lexora/envelope/v1") → 信封加密密钥 DK_e

设备 d：Ed25519 签名密钥对 (SK_d, PK_d)，X25519 密钥协商密钥对 (XSK_d, XPK_d)
        本地数据密钥 LK_d（32B 随机，由系统安全存储保护，从不上传）
```

- `account_id`：16 字节随机数，由首台设备生成。
- `device_id`：`SHA-256("lexora/device-id/v1" ‖ PK_d)` 前 16 字节。
- 设备私钥与 LK 存储在系统安全存储（DPAPI / Keychain / Keystore / Secret Service），**不与密文存放在同一数据库中**。
- RK 不在任何设备上长期保存；首台设备生成后展示给用户（Crockford Base32，52 字符，分 13 组），用户确认已保存后从内存清除。

## 4. 加密构造

### 4.1 信封（Envelope）

所有同步数据（增量操作、快照、链头声明）都封装在信封中。二进制布局（大端序）：

| 偏移 | 长度 | 字段 |
| --- | --- | --- |
| 0 | 4 | 魔数 `LXE1` |
| 4 | 1 | 协议版本 `0x01` |
| 5 | 1 | 类型：`1`=增量操作 `2`=快照 `3`=链头声明 |
| 6 | 16 | `account_id` |
| 22 | 16 | `device_id`（发送方） |
| 38 | 4 | `epoch` |
| 42 | 8 | `seq`（该设备严格递增，从 1 开始） |
| 50 | 32 | `prev_hash`（该设备上一信封的哈希；`seq=1` 时全 0） |
| 82 | 24 | `nonce` |
| 106 | n+16 | 密文（含 Poly1305 标签） |
| 末尾 | 64 | Ed25519 签名 |

- 加密：`XChaCha20-Poly1305(DK_epoch, nonce, plaintext, aad = bytes[0..106])`。
- 签名：`Ed25519(SK_d, bytes[0..签名前])`。
- 信封哈希：`SHA-256(完整信封字节)`。
- 明文：`u32 实际长度 ‖ JSON 载荷 ‖ 0 填充`，总长度向上取整到 256 字节的倍数，减少长度泄露。

接收方验证顺序：魔数/版本 → `account_id` → 发送设备在设备日志中有效且未在该 `seq` 之前被撤销 → 签名 → `seq` 连续且 `prev_hash` 匹配 → 解密。任何一步失败都丢弃信封并记录不含内容的诊断。

### 4.2 密钥封装（向设备）

封装纪元密钥给设备 `r`：
1. 生成临时 X25519 密钥对 `(esk, epk)`；`ss = X25519(esk, XPK_r)`。
2. `k = HKDF-SHA256(salt = epk ‖ XPK_r, ikm = ss, info = "lexora/wrap/v1")`。
3. `ctx = account_id ‖ epoch(u32) ‖ device_id_r`；输出 `epk ‖ nonce ‖ XChaCha20-Poly1305(k, nonce, EK_e, aad = ctx)`。

封装给恢复密钥：`XChaCha20-Poly1305(RWK, nonce, EK_e, aad = account_id ‖ epoch ‖ "recovery")`。

### 4.3 本地加密

本地数据库中每条记录：`XChaCha20-Poly1305(LK, nonce, 记录明文, aad = 记录类型 ‖ 记录 ID)`。见 [ADR-0006](adr/0006-local-storage.md)。

## 5. 设备日志（Device Log）

账户的设备集合由一条**只追加、带哈希链、由设备签名**的日志定义，服务器只负责存储，无法伪造：

```json
{ "account_id": "…", "index": 3, "prev": "<上一条 SHA-256>",
  "action": "add" | "revoke" | "recovery-rotate",
  "device_id": "…", "sign_pk": "…", "kx_pk": "…",   // add 时
  "issuer": "<签发设备 device_id>", "issued_at": 1764643200000,
  "sig": "<issuer 的 Ed25519 签名>" }
```

- 第 0 条为首台设备的自签名 `add`（创世），并包含恢复签名公钥 `recovery_pk`（§7.2）。
- 第 n 条必须由在第 n−1 条之后仍有效的设备签名；`add` 条目也可以由当前有效的恢复身份签名（§7.2）。
- 客户端缓存已验证的日志头（`index`, 哈希），服务器返回更短或分叉的日志即视为回滚/篡改。
- 设备名称等描述信息不进入设备日志，而是作为加密数据同步。
- 签名覆盖规范化二进制编码（不依赖 JSON 细节）：`"lexora/device-log/v1" ‖ 0 ‖ account_id ‖ index(u64) ‖ prev ‖ 动作字节(1=add 2=revoke 3=recovery-rotate) ‖ 动作字段 ‖ issuer ‖ issued_at(u64)`；add 的动作字段为 `sign_pk ‖ kx_pk ‖ recovery_pk（非创世为 32 个 0）`。条目哈希 = `SHA-256(签名字节 ‖ sig)`。
- 已撤销的设备 ID 不能再次添加。客户端得知撤销时，把该设备冻结在当时已见的 `seq`，之后它的信封一律拒绝。不同客户端得知撤销的时机可能相差几个信封；为消除这一差异，发起撤销的设备在轮换纪元后上传一份快照（类型 2），其余设备合并快照即可收敛（合并幂等）。

## 6. 认证

1. `POST /v1/auth/challenge {account_id, device_id}` → `{challenge (32B 随机), expires_at}`（60 秒有效，单次使用）。
2. `POST /v1/auth/token {account_id, device_id, challenge, sig}`，`sig = Ed25519(SK_d, "lexora/auth/v1" ‖ 0 ‖ server_origin ‖ 0 ‖ challenge)`。
3. 服务器用设备日志中该设备的公钥验证，签发不透明访问令牌（默认 1 小时），只保存令牌的 SHA-256。
4. 失败计数按 IP 与设备限速；撤销设备立即使其所有令牌失效。

账户创建需要服务器管理员生成的一次性**注册邀请码**，防止陌生人注册占用存储。

## 7. 配对

### 7.1 已有设备授权新设备（推荐）

配对的核心要求：恶意服务器不能把自己的**签名公钥或密钥协商公钥**替换进来。新设备的 `sign_pk` 与 `kx_pk` 必须都被认证，否则服务器可以只替换 `kx_pk`，骗取被封装的纪元密钥。

**方式 A：扫描二维码（首选）**
1. 设备 A（已信任）调用 `POST /v1/pairing` 得到 `pairing_id`，本地生成 32 字节随机**配对秘密** `ps`（只出现在二维码中，从不发给服务器）。二维码内容：`lexora://pair?s=<服务器地址>&p=<pairing_id>&k=<ps>&a=<account_id>&g=<设备日志头哈希>&sa=<sign_pk_A>&xa=<kx_pk_A>`。
2. 新设备 B 扫码后生成自己的密钥，计算 `mac = HMAC-SHA256(HKDF(ps, info="lexora/pair-mac/v1"), T)`，其中 `T = "lexora/pair/v1" ‖ pairing_id ‖ g ‖ sign_pk_A ‖ kx_pk_A ‖ sign_pk_B ‖ kx_pk_B`，提交 `POST /v1/pairing/join {pairing_id, sign_pk_B, kx_pk_B, mac}`。
3. A 取回 B 的公钥，用 `ps` 验证 `mac`；验证失败立即作废该配对。
4. A 追加签名的 `add` 日志条目（同时写入 `sign_pk_B` 与 `kx_pk_B`），把当前纪元密钥封装给 `kx_pk_B`，提交 `POST /v1/pairing/{id}/approve`。
5. B 拉取设备日志，验证链头与二维码中的 `g`、`sa`、`xa` 一致，再取封装密钥、最新快照与后续增量。

**方式 B：手动输入配对码（无摄像头时）**

8 位配对码只用于定位配对会话（单次使用、10 分钟过期、错误 5 次作废），熵太低，不能作为认证秘密。认证依靠**带承诺的 SAS**，防止服务器离线穷举出相同的短码：
1. A 创建配对会话并显示配对码。
2. B 生成密钥与 32 字节随机数 `n_B`，提交承诺 `C_B = SHA-256("lexora/pair-commit/v1" ‖ sign_pk_B ‖ kx_pk_B ‖ n_B)`。
3. 服务器保存 `C_B` 后，A 才提交自己的 32 字节随机数 `n_A`、`sign_pk_A`、`kx_pk_A` 与日志头 `g`。
4. A 的数据到达后，B 才公开 `sign_pk_B`、`kx_pk_B`、`n_B`；A 验证与 `C_B` 一致。
5. 双方计算 `SAS = 前 6 位十进制(SHA-256("lexora/sas/v1" ‖ g ‖ sign_pk_A ‖ kx_pk_A ‖ sign_pk_B ‖ kx_pk_B ‖ n_A ‖ n_B))` 并同时显示，用户确认一致后 A 才签发日志条目并封装密钥。

由于 B 在看到 `n_A` 之前已承诺自己的公钥，而 A 的 `n_A` 在看到 B 的公钥之前已确定，中间人无法同时控制两边的 SAS，伪造成功概率约为 10⁻⁶ 且每次失败都会被用户看到。服务器按上述顺序强制各步骤，任何一步缺失则拒绝后续请求。

### 7.2 通过恢复密钥加入（所有设备丢失时）

恢复流程不依赖任何已有设备：

1. **恢复身份**：创世日志条目除首台设备公钥外，还写入**恢复签名公钥** `recovery_pk`，其私钥由 RK 派生：`Ed25519 种子 = HKDF(RK, info="lexora/recovery-sign/v1")`。恢复身份的 ID 为 `recovery_id = SHA-256("lexora/device-id/v1" ‖ recovery_pk)` 前 16 字节，它不是设备，不能上传信封。
2. **认证**：新设备输入 RK，派生恢复签名密钥，按 §6 用 `device_id = recovery_id` 申请挑战并签名。服务器用设备日志中当前有效的 `recovery_pk` 验证，签发**受限令牌**（15 分钟有效），只允许：读取设备日志、读取恢复封装的纪元密钥（`GET /v1/keys/{epoch}?recipient=recovery`）、追加一条由恢复身份签名的 `add` 条目。恢复认证同样限速，并在管理后台记录（不含任何密钥）。
3. **注册**：新设备生成自己的密钥，追加 `issuer = recovery_id` 的 `add` 条目（用恢复签名密钥签名）。客户端验证设备日志时，`issuer` 可以是任一有效设备，或当前有效的恢复身份。
4. **取回数据**：新设备用 RK 派生 RWK，解开所有纪元密钥，之后以自己的设备身份正常认证、拉取快照与增量。
5. **建议轮换**：恢复后应用提示撤销丢失的设备（触发纪元轮换，见 §10）。

更换恢复密钥时追加 `recovery-rotate` 日志条目（由有效设备签名，写入新的 `recovery_pk`），并用新 RWK 重新封装所有纪元密钥；旧 `recovery_pk` 随即失效。

## 8. 同步数据模型

增量操作即“部分状态”（delta-state CRDT），合并为逐字段求上确界，满足交换律、结合律、幂等性。详细字段见 [dictionary-model.md](dictionary-model.md)。

| 数据 | 合并规则 |
| --- | --- |
| 词条不可变部分（kind/text/code） | 由 `id` 决定，首次写入即固定 |
| 词条可变字段、分类、设置 | 字段级 LWW，比较 `(HLC, device_id)` |
| 删除 | `deleted` 字段 LWW 墓碑；旧设备的修改时间戳早于墓碑则不会复活；之后**有意**重新添加会写入更新的时间戳 |
| 词频 | 每台设备只递增自己的计数器，合并取各设备最大值，总数为求和——重复同步不会膨胀 |

墓碑回收：当所有有效设备的已确认版本向量都覆盖了墓碑，且墓碑已超过 180 天，快照中可删除该墓碑。

快照：任一设备可上传类型为 `2` 的快照信封，内容为完整状态 + 其覆盖的版本向量。新设备先取最新快照，再取其后的增量。快照的序号可以大于本地已见位置：客户端验证签名后，要求快照覆盖的版本向量中发送设备自身的位置恰为快照的上一序号且哈希等于 `prev_hash`，再把覆盖的各设备位置作为本地链头（已撤销设备不超过冻结序号），之后的增量按常规接续。缓存中的信封缺少纪元密钥时保留在队列中，客户端取回对应封装密钥后继续应用。

## 9. 防重放与防回滚

- **重放/重复提交**：`(device_id, seq)` 唯一；客户端忽略已见信封（幂等），服务器对相同哈希的重复上传返回成功、对不同内容的相同 `seq` 返回 409。
- **乱序/缺失**：`prev_hash` 哈希链保证同一设备的信封顺序；出现缺口时暂停应用该设备后续信封并重新拉取。
- **回滚**（服务器恢复旧备份）：客户端持久化已见版本向量 `{device_id → (seq, hash)}` 与设备日志头；服务器返回的信息低于已知值即判定为回滚，客户端拒绝回退并重新上传本地拥有的较新信封。
- **冻结**：每台设备在同步时上传类型 `3` 的链头声明（签名的 `(seq, hash, 时间)`）。设备看到其他设备更新的链头声明却取不到对应信封时提示“服务器可能隐藏了数据”。服务器若对所有人冻结则无法检测，属于可用性问题。

## 10. 密钥轮换与撤销

- 轮换：任一有效设备生成 `EK_{e+1}`，封装给所有有效设备与 RWK，上传后开始用新纪元加密。旧纪元密钥保留用于解密历史信封。
- 撤销：追加 `revoke` 日志条目 → 立即轮换纪元密钥（新密钥不封装给被撤销设备）→ 服务器吊销其令牌。
- 设备上不保存恢复密钥 RK，因此轮换纪元时只有用户提供 RK（或同时更换恢复密钥）才能把新纪元封装给 RWK；否则恢复身份只能解开轮换前的纪元。客户端在撤销设备时提示输入恢复密钥或生成新的恢复密钥。
- 被撤销设备在撤销前已获得的数据无法远程删除。若被撤销的是曾显示恢复密钥的设备，应重新生成恢复密钥（新 RK 重新封装所有纪元密钥并写入新的恢复签名公钥）。

## 11. HTTP API 概要

完整定义见 `protocol/openapi.yaml`（Phase 2）。所有请求体上限 4 MiB（快照 64 MiB），JSON 编码，二进制字段 Base64url。

| 方法 | 路径 | 认证 | 说明 |
| --- | --- | --- | --- |
| GET | `/v1/health` | 无 | 健康检查 |
| POST | `/v1/accounts` | 注册邀请码 | 创建账户：创世日志、恢复封装的纪元密钥 |
| POST | `/v1/auth/challenge` · `/v1/auth/token` | 无（限速） | §6；`device_id` 为恢复身份时签发受限令牌（§7.2） |
| GET/POST | `/v1/device-log` | 令牌 | 读取 / 追加设备日志 |
| GET/PUT | `/v1/keys/{epoch}` | 令牌 | 读取发给本设备（或恢复身份）的封装密钥 / 上传某纪元的封装密钥集合 |
| POST | `/v1/envelopes` | 令牌 | 批量上传信封（服务器检查 `seq` 连续） |
| GET | `/v1/envelopes?after=<cursor>&limit=` | 令牌 | 增量拉取，`cursor` 为服务器单调游标 |
| GET | `/v1/snapshots/latest` | 令牌 | 最新快照信封 |
| GET | `/v1/heads` | 令牌（含恢复令牌） | `{devices: {device_id → 最大 seq}, log_index, epoch}`：§9 回滚检测，以及确定需要取回的纪元密钥 |
| POST | `/v1/pairing` · `/v1/pairing/join` · `/v1/pairing/{id}/commit` · `/v1/pairing/{id}/reveal` · `/v1/pairing/{id}` · `/v1/pairing/{id}/approve` | 见 §7 | 设备配对（二维码 MAC 方式与带承诺的 SAS 方式） |

配对接口的调用顺序（服务器实现：`server/internal/api/pairing.go`）：

- 二维码：A `POST /v1/pairing {mode:"qr"}` → B `POST /v1/pairing/join {pairing_id, device, mac}` → A `GET /v1/pairing/{id}` 取 B 的公钥并验证 MAC → A 追加 `add` 日志、上传封装密钥 → A `POST /v1/pairing/{id}/approve`（服务器确认 B 已在设备日志中）。
- SAS：A `POST /v1/pairing {mode:"sas"}` 得到 8 位配对码 → B `POST /v1/pairing/join {code}` 得到 `pairing_id` → B `POST /{id}/commit {commit}` → A `POST /{id}/reveal {device, nonce, head}`（需设备令牌）→ B `POST /{id}/reveal {device, nonce}`（服务器核对承诺）→ 双方显示 SAS → A 追加日志后 `POST /{id}/approve`。

客户端同步代理（`agent/`）的一轮同步顺序：取回并验证设备日志（必须延续本地链头）→ `GET /v1/heads` 回滚检测 → 取回缺少的纪元密钥 → 从游标增量拉取并按 §4.1 验证、合并 → 上传服务器尚未保存的本设备信封（本地保留全部已签名信封，服务器回滚后按原样重传）与链头声明。信封被拒绝或留下缺口时，下一轮从当时的游标重新拉取（最多 3 轮），并尝试最新快照。

管理 API 使用独立监听地址/端口和独立管理员认证，只能看到元数据（设备、存储量、最后同步时间），看不到明文。

## 12. 必须覆盖的测试

见 `core/sync/tests`、`server/` 测试与 Rust 代理 ↔ Go 服务器端到端测试 `agent/tests/e2e.rs`（`scripts/e2e-sync.sh`）：多设备同时编辑同一词条、同时提升词频、一端删除一端修改、长期离线后重连、服务器恢复旧备份、同步中途断网、重复提交、数据损坏、密钥轮换、恶意服务器返回过期数据。
