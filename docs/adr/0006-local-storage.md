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
- 模块 5：加入 XChaCha20-Poly1305 编解码器与系统安全存储中的 LK，正式客户端只允许使用加密编解码器。
