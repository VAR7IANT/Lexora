# 2026-12-05 主线开发交接

本轮完成两个实际开发批次；整体产品任务仍在 P0，不能视为十阶段全部完成。

| 项目 | 起点 / 实现提交 | 分支 / PR |
| --- | --- | --- |
| Alpha.2 隐私与持久化修复 | `90b861d` → `e533720ae7f3bbd86340e9a2794ed8ccad4e9cc3` | codex/alpha2-privacy-hardening · [#20](https://github.com/VAR7IANT/Lexora/pull/20) |
| 算法/模型清单契约 | `90b861d` → `a354bb76dce99c0512f107e6dd19cde6ff07ce89` | codex/algorithm-contract-v1 · [#21](https://github.com/VAR7IANT/Lexora/pull/21) |

后续文档提交不改变上述已验证代码。当前提交 SHA 以 PR head 为准。main 未改；无强推、无生产发布；未使用 Colab、付费资源、私人数据或生产签名密钥。工作副本位于 D 盘；两个阶段各自保留分支。

## 完成内容与文件

#20：Windows learning_log / pending_learning / tip / settings、构建与独立回归脚本，desktop 的共享常用词策略与 ABI 回归，以及安全审计、架构、基准/进度更新。随机字母串/混合大小写秘密串与截断文件的旧实现失败已复现；修复真实编辑确认、读失败禁止覆盖、随机临时文件、刷盘和清除代次的跨进程互斥。

#21：core/engine 下新增 algorithm.rs、model.rs、对应集成测试；lib.rs 仅导出模块；新增算法接口、模型格式、并行交接文档；复用 #14 的同名无网络依赖脚本并接入 CI。未改 Cargo.toml/Cargo.lock、排序/训练、Rime 或通用词库实现。完整文件清单由各 PR diff 提供。

## 本地验证

两个 PR 的无冲突合并树 `8fbbbde5a5d4509d0c628005e7930d4bfdfa4fcc` 在独立工作树验证：129 项 Rust 单元/集成测试通过，1 项生成夹具的测试按既有设置忽略；fmt、Clippy -D warnings、Release 构建、凭据扫描、core 全平台/特性无网络依赖检查通过。Windows DPAPI 的隔离回归通过。单独阶段也运行了 cargo-deny；advisories / bans / licenses / sources 均通过（存在既有重复版本和未用许可证白名单警告）。

Windows TSF DLL 和设置 EXE 的本地 MSVC /W4 /WX 编译通过。没有在用户真实应用中安装/操作输入法。对组合树的测试不是把两个 PR 合入 main。

## 远端验证（记录时快照）

#20 桌面 [47398188978](https://github.com/VAR7IANT/Lexora/actions/runs/47398188978) 成功：Windows 自动安装/注册/离线 ABI/卸载、macOS 构建。核心 [47398188981](https://github.com/VAR7IANT/Lexora/actions/runs/47398188981) 中 Linux/Windows Rust、Linux 原生 Rime、Go（含 race）、供应链与凭据成功；macOS Rust **queued**，所以整体 CI 尚未全绿。

#21 核心 [47400122041](https://github.com/VAR7IANT/Lexora/actions/runs/47400122041) 同样仅剩 macOS Rust **queued**，其余六项成功。没有把排队当作通过，也没有为它创建定时提醒。继续开发前重新查询最新状态。

PR #14 保持开放：其语义合并模拟未覆盖 Alpha.2 桌面源码，但其既有 CI 有取消的 macOS Rust 任务，耐久出站队列、信封压缩、恢复与纪元、桌面 IPC 集成尚需独立开发/验收。

## 风险、未验证和下一阶段

- 英文自动学习现保守忽略未知词和未确认的最后一词；普通词充当秘密、未标记敏感作用域、TSF 范围跟踪仍需真实应用测试。隐私模式/未知作用域下不确认学习。加密文件损坏时保留原文件而拒绝写回，用户恢复 UI 仍待实现。
- #21 只是独立接入基础设施；未挂入桌面、未装载模型。签名/实际哈希认证未实现；模型驻留估算不是硬内存限制，超时不会强杀线程。Neon 仍需确认接口与故障/性能验收。
- Windows 10/11 应用矩阵、密码框、焦点/撤销、混合 DPI、macOS/移动端/VPS、P95/空闲内存仍未实测。CI 构建与安装冒烟不能替代这些场景。
- 更新器还缺独立可信签名和防回滚，不生成生产私钥。
- 下一批：收敛 CI/真实 TSF 风险；把已有 UserDictionary + 加密 SQLite + 系统密钥库接入 Windows 个人词库管理；补备份/恢复和暂停/清除一致性。然后在单独 PR 处理 #14 的耐久 outbox 和恢复/撤销测试、再接桌面代理。现有导入导出/CRDT 无需重复开发。

共享文件责任和待 Neon 确认项见 [并行开发](parallel-development.md)。未向 Neon 的分支提交，不推定双方已经确认接口。
