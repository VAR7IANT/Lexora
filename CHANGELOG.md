# 更新日志

格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循语义化版本。

## [未发布]

### 新增

- 桌面 Alpha 连续组字会话和 C ABI v1。提供分段选词、个人词候选重排、默认关闭的会话学习、隐私模式与清除统计。
- Windows x64 TSF、候选窗、设置程序及离线安装卸载。提供 macOS InputMethodKit 适配器和打包脚本。
- Lexora 应用图标：Windows 安装包、设置程序和 TSF 语言配置文件使用多尺寸 ICO；macOS 应用使用 ICNS，输入法菜单使用单色模板图标。源 SVG 在 `assets/brand/`。
- Windows 任务栏输入指示器显示 Lexora 单色图标，按任务栏深浅色自动切换黑白两版。
- Windows 候选窗改版：选中拼音下划线、首选高亮、隐私盾牌与翻页标记、英文候选“EN / 纠错”标签、Enter 原样上屏提示行，可调字号。设置程序改为左侧分页并带实时预览。密码/PIN 输入框和 Ctrl+空格切换时在光标旁短暂提示（切换提示默认关闭）。
- OpenCC 繁转简资源和 54 条 Alpha 输入质量样例与常见错拼纠正规则。
- Phase 0：可行性分析、架构与平台矩阵、威胁模型、个人词库数据模型、端到端加密同步协议草案、路线图、ADR-0001 至 ADR-0006。
- Monorepo 目录结构与基础 CI。
- 模块 1：Rust workspace；`lexora-dictionary`（词条与 CRDT 合并规则、HLC、存储接口）与 `lexora-engine`（引擎抽象、输入上下文与隐私策略）。
- 模块 2：`UserDictionary` 内存词库与导入导出（TXT / CSV / JSON / Rime，导入前预览）；`lexora-storage` SQLite 持久化（WAL、secure_delete、架构版本与损坏检测，记录编解码层可替换）。
- 模块 5：`lexora-crypto` 本地加密与密钥管理（XChaCha20-Poly1305、HKDF、Argon2id 口令封装、`KeyStore` 抽象）；`lexora-storage` 加入 `XChaChaCodec`、密钥校验、密钥轮换与明文库迁移。
- 模块 6：`lexora-sync` 端到端加密同步协议 LXS v1（信封、设备日志、纪元密钥、恢复密钥、配对、客户端状态机）。
- 模块 7：`lexora-server` 自托管同步服务器（设备日志与信封验证、挑战签名认证、恢复受限令牌、二维码与 SAS 配对、限速、管理接口、邀请码命令）。
- 模块 8（第一部分）：`lexora-keystore` 系统密钥库适配（Keychain、凭据管理器、Secret Service），无系统密钥库时由调用方退回口令封装文件存储。
- 同步代理 `lexora-sync-agent`（`agent/`）：LXS v1 HTTP 客户端与同步流程（账户创建、认证、拉取 / 推送、二维码与 SAS 配对、恢复、撤销与纪元轮换、回滚与冻结检测），以及对真实 Go 服务器进程的端到端测试（`scripts/e2e-sync.sh`，CI 新增“同步端到端联调”）。
- 服务器新增 `GET /v1/heads`（各设备最大序号、设备日志最大序号、最大纪元），供客户端检测回滚。
- `scripts/check-core-no-network.sh`：CI 确认 `core/*` 不依赖任何网络相关 crate。
- `UserDictionary` 新增待同步标记（`has_outbound` / `take_outbound` / `requeue_outbound`），只记录本地修改。

- 原生 librime 后端支持离线全拼、基础简拼、候选翻页与分段选词上屏，并提供开发基准与原生集成测试。

### 修复

- 同步时远端合并的改动不再被当作本地改动重新广播（此前设备之间会无限往复上传同一内容）。

- SQLite 原子初始化表、架构版本与编解码器元信息。读取词库时使用一致性快照，并校验记录键与数据是否一致。
- 数据库错误隐藏来自文件的原始内容。重复应用导入预览可保留现有词频与手动调整。
- 修正置顶位次上限的排序，并把 workspace 最低 Rust 版本更新到锁定的 SQLite 依赖要求的 1.89。
- 组字查询、候选和上屏对象的 Debug 输出隐藏输入内容。
