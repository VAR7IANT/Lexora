# ADR-0006：客户端本地存储——SQLite + 记录级 AEAD

## 决定
- 使用 SQLite（`rusqlite`，bundled 编译，不依赖系统库）保存本地个人数据。
- 每条记录以 `(id, kind, nonce, ciphertext, updated_hlc)` 存储，内容用本地数据密钥 LK 做 XChaCha20-Poly1305 加密，AAD = `kind ‖ id`。
- 启动时解密并构建内存索引（个人词库规模通常在 10 万条以内）；写入采用后台批量提交，不阻塞按键处理。
- LK 由系统安全存储保护：Windows DPAPI、macOS/iOS Keychain、Android Keystore、Linux Secret Service；无安全存储时由用户口令经 Argon2id 派生的密钥封装。LK 不与数据库存放在一起。

## 备选方案
- **SQLCipher**：整库透明加密，成熟；但引入 OpenSSL/平台加密依赖与额外构建复杂度，且无法让我们控制 AAD 绑定。可作为未来选项。
- **整库文件加密**：每次写入需重写整个文件，大词库性能差。

## 后果
- SQLite 中可见的元数据：记录数量、记录类型、更新时间戳。威胁模型中已记录。
- 词条明文只在内存中；需要注意进程内存被转储的风险（属于终端被控制，范围外）。

## 实现进度
- 模块 2：`core/storage` 实现了表结构、WAL、`secure_delete`、架构版本检查与 `RecordCodec` 抽象；暂时只有用于开发与测试的明文编解码器 `PlainCodec`。
- 模块 5：加入 `XChaChaCodec`（XChaCha20-Poly1305，AAD = `kind ‖ 0 ‖ id`）。记录密钥 = HKDF(LK, info="lexora/local-records/v1")；LK 由 `KeyStore` 提供，无系统安全存储时用口令经 Argon2id 封装后写入 `local-root.lexkey`（Unix 权限 0600，原子写入）。数据库中保存一条加密的密钥校验标记，密钥错误在打开时即报 `WrongKey`。`rekey` 在单个事务中重新加密全部记录（失败整体回滚），随后 `VACUUM` 清除残留。正式客户端只允许使用加密编解码器；系统安全存储实现见模块 8。

## Windows DPAPI 适配

`DpapiKeyStore` 以当前 Windows 用户身份封装根密钥，禁止 DPAPI 交互提示。每个密钥名称绑定到独立的关联熵，文件创建使用同卷原子发布。通过真实 Windows API 验收密钥往返、并发初始化、绑定名称和加密 SQLite 密钥轮换。桌面应用的持久化设置、跨进程队列及密钥轮换后的恢复流程独立验收。
