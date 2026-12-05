# 架构设计

## 1. 总体结构

```
┌──────────────── 平台原生前端（薄壳，不含业务逻辑）────────────────┐
│ Windows TSF │ macOS IMK │ iOS Keyboard Ext │ Android IMS │ Fcitx5 │
└──────┬──────────────────────────────────────────────────────────────┘
       │ C ABI（core/desktop，include/lexora.h）
┌──────▼──────────── Rust 共享核心（无网络依赖）─────────────────────┐
│ engine   引擎抽象层：Engine trait，librime 后端 / 内置 Lite 后端    │
│ pinyin   拼音切分、简拼、双拼（含自定义方案）、模糊音、纠错         │
│ ranking  个性化重排序：用户词频、上下文、置顶、黑名单               │
│ dictionary 个人词库：词条、分类、短语、导入导出、敏感内容过滤      │
│ crypto   密码学组合层：AEAD、KDF、密钥封装、签名（只组合成熟库）   │
│ sync     同步数据模型（CRDT）、操作日志、加密信封、回滚检测         │
└──────┬──────────────────────────────────────────────────────────────┘
       │ 本地 IPC（仅桌面端；移动端由管理 App 进程承担）
┌──────▼──────────── 同步代理（独立进程，唯一允许联网的组件）────────┐
│ 负责与服务器通信、离线队列、指数退避；只传输已加密的信封          │
└──────┬──────────────────────────────────────────────────────────────┘
       │ HTTPS（TLS 1.3 优先）
┌──────▼──────────── 自托管同步服务器（Go + SQLite WAL）─────────────┐
│ 密文存储 · 设备管理 · 认证 · 配对 · 备份 · 管理后台（独立端口）   │
└─────────────────────────────────────────────────────────────────────┘
```

### 进程与权限隔离

| 组件 | 网络 | 读取输入内容 | 说明 |
| --- | --- | --- | --- |
| 输入法进程（前端 + 核心） | **禁止** | 是 | 宿主应用进程内（TSF/IMK）或系统 IME 进程。核心库不链接任何网络代码。 |
| 同步代理 | 是（仅配置的服务器） | 否，只处理已加密信封 | 桌面端独立进程；可被用户完全关闭。 |
| 管理应用 | 否（同步通过代理） | 只读写个人词库 | 词库管理、设置、导入导出。 |
| 同步服务器 | 是 | 否 | 只见密文和必要的元数据（见威胁模型）。 |

核心库在 CI 中通过依赖审计确认不包含 HTTP/socket 相关 crate（`scripts/check-core-no-network.sh`，Phase 1 加入）。

## 2. 核心技术栈

| 层 | 选型 | 理由 / ADR |
| --- | --- | --- |
| 共享核心 | Rust（stable，`#![forbid(unsafe_code)]`，FFI crate 除外） | 内存安全、跨平台、可编译为静态库/动态库。 |
| 基础输入引擎 | librime 1.x，通过 C ABI 动态加载 | 成熟、BSD-3 许可证、多平台验证。[ADR-0002](adr/0002-input-engine.md) |
| 测试/降级引擎 | 内置 Lite 引擎（Rust） | 不依赖 librime 即可做单元测试与移动端降级。 |
| 密码学 | RustCrypto（`chacha20poly1305`、`argon2`、`hkdf`、`sha2`、`hmac`）、dalek（`x25519-dalek`、`ed25519-dalek`）、`getrandom` | 广泛使用并接受过公开审计。[ADR-0003](adr/0003-cryptography.md) |
| 同步数据模型 | 字段级 LWW 寄存器（HLC 时间戳）+ 墓碑 + 按设备计数器 | [ADR-0004](adr/0004-sync-data-model.md) |
| 客户端本地存储 | SQLite（rusqlite，bundled）+ 记录级 AEAD 加密，数据密钥存于系统安全存储 | [ADR-0006](adr/0006-local-storage.md) |
| Windows | C++（TSF COM 接口）+ Rust 静态库 | TSF 是 Windows 官方输入法框架。 |
| macOS | Swift + InputMethodKit + Rust 静态库（xcframework） | |
| iOS | Swift Keyboard Extension + 主 App 负责同步 | 扩展默认无网络。 |
| Android | Kotlin InputMethodService + Rust（JNI，cargo-ndk） | |
| Linux | Fcitx5 插件（C++），评估 IBus | |
| 同步服务器 | Go 1.24 + `modernc.org/sqlite`（纯 Go，无 cgo） | 交叉编译 amd64/arm64 简单，单二进制。[ADR-0005](adr/0005-sync-server.md) |
| 管理后台 | React + TypeScript，构建后由服务器内嵌静态文件提供，无外部 CDN | |
| API | REST + OpenAPI 3.1（`protocol/openapi.yaml`） | |
| 部署 | Docker Compose / systemd，Caddy 自动 HTTPS | |
| CI/CD | GitHub Actions（最小权限、第三方 Action 固定到提交 SHA） | |

## 3. 平台支持矩阵

图例：✅ 计划支持 ⚠️ 受限支持 ❌ 系统不允许 / 不计划

| 能力 | Windows 10/11 | macOS | iOS/iPadOS | Android | Linux (Fcitx5) |
| --- | --- | --- | --- | --- | --- |
| 架构 | x64、ARM64 | Apple Silicon、Intel | arm64 | arm64-v8a、x86_64（模拟器） | x86_64、aarch64 |
| 输入框架 | TSF | InputMethodKit | Keyboard Extension | InputMethodService | Fcitx5（评估 IBus） |
| 完全离线输入 | ✅ | ✅ | ✅ | ✅ | ✅ |
| 识别密码框 | ✅ `InputScope` / `GUID_COMPARTMENT_KEYBOARD_DISABLED` 等 | ⚠️ 安全输入模式下系统直接切换到英文键盘，输入法通常收不到按键 | ✅ 系统对 `secureTextEntry` 强制使用系统键盘 | ✅ `EditorInfo.inputType` 的 password 变体 | ⚠️ 依赖 `CapabilityFlag::Password`，取决于前端程序 |
| 应用独立中英文状态 | ✅ | ✅ | ⚠️ 只能按 `textDocumentProxy` 上下文推断 | ✅ `EditorInfo.packageName` | ⚠️ 依赖 Fcitx5 program 信息 |
| 读取光标前上下文 | ✅（TSF 文本存储，限制读取长度） | ⚠️ 依赖应用实现 `IMKTextInput` | ⚠️ `documentContextBeforeInput` 有长度限制 | ✅ `getTextBeforeCursor` | ⚠️ SurroundingText 依赖应用 |
| 候选窗跟随光标 | ✅ | ✅ | ❌ 候选在键盘顶部栏内 | ❌ 候选在键盘内 | ✅ |
| 键盘进程联网 | 不需要（由同步代理负责） | 不需要 | ❌ 未开启“完全访问”时禁止；我们也**不要求**开启 | 不需要 | 不需要 |
| 同步承担者 | 同步代理进程 | 同步代理进程（LaunchAgent） | 主 App（App Group 共享加密数据） | 管理 App（独立进程） | 同步代理（systemd user service） |
| 安全存储 | DPAPI（`CryptProtectData`）/ Credential Manager | Keychain | Keychain（App Group 共享） | Android Keystore | Secret Service（libsecret）；不可用时用户口令 + Argon2id |
| 内存约束 | 宽松 | 宽松 | **严格**（键盘扩展有系统内存上限，需实测） | 中等 | 宽松 |
| 安装与签名 | 需要 Authenticode 证书 | 需要 Developer ID + 公证 | 需要 Apple 开发者账号 | 需要签名密钥 | 发行版打包 |

### 已知平台限制（无法实现或只能部分实现）

- **iOS**：键盘扩展无法在密码框、电话号码框中使用（系统强制系统键盘）；未开启“完全访问”时扩展不能写共享容器以外的数据，也不能联网——Lexora 设计为不需要“完全访问”即可完成输入，个性化数据由扩展写入 App Group 后由主 App 同步。候选窗不能浮动到光标处。
- **macOS**：当应用启用安全输入（Secure Event Input）时，第三方输入法无法工作，这是系统行为。
- **Windows**：以管理员权限运行的程序、部分全屏游戏、UAC 安全桌面上的输入行为受系统限制；UWP/沙盒应用中输入法 DLL 运行在 AppContainer 低权限下，不能访问用户目录——词库需放在可被 AppContainer 读取的位置或通过 IPC 获取。
- **Android**：部分厂商 ROM 会限制后台进程，同步可能被延迟；不同 ROM 对 `inputType` 的标记不一致。
- **Linux Wayland**：候选窗定位依赖合成器与 Fcitx5 的 `text-input` / `input-method` 协议支持程度。

## 4. 引擎抽象

当前 Rust 接口接受整段组字查询，并定义候选、上屏通知与会话重置。平台按键事件映射及 C ABI 在桌面 MVP 阶段实现。

```rust
pub trait Engine: Send {
    fn info(&self) -> EngineInfo;
    fn candidates(&mut self, query: &Query<'_>) -> Result<Vec<Candidate>, EngineError>;
    fn on_commit(&mut self, _commit: &Commit, _ctx: &InputContext) {}
    fn reset(&mut self) {}
}
```

- `RimeEngine` 通过 librime 的 C API（`rime_get_api()`）实现。原生会话负责分段选词及候选翻页。
- `LiteEngine`：Rust 实现的拼音切分 + 词典检索 + 二元语言模型，用于测试与降级。
- `PersonalizedEngine<E: Engine>`：包装任意引擎，对候选做个性化重排序、注入用户词和快捷短语、执行黑名单，并在**非敏感上下文**中学习。

## 5. 数据流与隐私边界

1. 按键 → 前端 → `lexora_process_key()` → 引擎生成候选 → 个性化重排 → 前端绘制候选窗。
2. 用户上屏一个词：
   - 若上下文为敏感（系统标记、隐私模式、敏感内容识别器命中）→ **不记录任何东西**。
   - 否则：更新本地词频计数（内存），异步合并写入加密的本地存储，并生成同步操作（仅词条与计数，不含上下文句子）。
3. 同步代理读取待同步操作 → 加密签名为信封 → 上传。服务器只存信封。

**从不持久化的数据**：原始按键流、完整句子历史、聊天内容、光标前上下文文本。上下文二元关系只在用户明确开启“上下文学习”后，以“词 → 词”对的形式保存，且受敏感检测约束。

## 6. 架构决策记录

见 [docs/adr/](adr/)。每个关键决策记录背景、决定、替代方案与后果；调整技术选型需要新增 ADR。

### Alpha.2 学习持久化的当前边界

Windows 目前由 TSF 适配器确认有限词条后写入 DPAPI 记录文件，再通过 C ABI 注入离线会话；没有把完整输入历史接入 SQLite 或同步代理。通用 `UserDictionary` / 加密 SQLite / 系统密钥库已存在，但产品接线与 UI 尚未完成。2026-12-05 加固将实际编辑确认与可重复按键探测分离，并在读取/解密/格式失败时禁止覆盖学习文件，见 [审计](../security/audits/2026-12-05-alpha2.md)。
