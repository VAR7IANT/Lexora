# Codex / Neon 并行开发交接

更新：2026-12-05（Asia/Singapore）。主线接管起点 `90b861d20ae852e2bbccb132b31a93ee53a98279`。此文件记录主线提案及实际修改范围，不代表 Neon 已同意或已完成其工作。

## 已完成的独立阶段

- `codex/alpha2-privacy-hardening`，提交 `e533720ae7f3bbd86340e9a2794ed8ccad4e9cc3`，[PR #20](https://github.com/VAR7IANT/Lexora/pull/20)：英文自动学习白名单、真实编辑确认、DPAPI 损坏恢复和清除/写盘一致性。审计在该分支 `security/audits/2026-12-05-alpha2.md`。
- `codex/algorithm-contract-v1`：从同一最新 main 独立开发，不依赖 #20。新增 algorithm/model 模块、兼容测试及本交接文件；当前 SHA 与 PR 以本文件所在提交/PR 为准。没有训练、权重或桌面排序切换。复用 PR #14 的同名无网络依赖检查脚本，避免另造重复检查；CI 仅启用该 Linux 检查。
- PR #14 未合并，需耐久 outbox、恢复/撤销与跨平台验证。其自动合并结果保留 Alpha.2 桌面源码，但不能据此认定产品集成完成。

## 文件责任与修改协调

| 范围 | 主负责 | 本轮约束 |
| --- | --- | --- |
| clients/*、存储/密钥库、同步、server、admin、deploy、CI | Codex 产品主线 | 不重复已有导入导出/CRDT；每阶段单独 PR 与验证 |
| 排序、拼音/简拼/纠错、长句、混输、语料、训练/量化/离线推理 | Neon 算法支线 | 不消耗其 Colab 预算；主线不大规模重构这些模块 |
| core/engine/src/algorithm.rs、model.rs 与对应 tests | Codex 提出契约，双方审查 | Neon 先实现外部适配器/fixtures，不改宿主选择链 |
| core/desktop/src/session.rs、english.rs；core/rime；core/dictionary | 共享 | 先声明文件与接口，再作小范围补丁；禁止两侧同时大改 |
| core/engine/src/lib.rs | 共享 | 本轮只增加两个 public module；既有 Engine/Candidate 不变 |
| Cargo.toml、Cargo.lock | 共享 | 本轮完全不改；引入框架/密码学升级需独立 PR，重跑 --locked、安全和隔离检查 |

每次开工 fetch main、列开放 PR/远端分支、确认共同文件和未提交改动；建立自己的 codex/* 或 Neon feature/* 分支。跨边界改动先在交接文件/PR 描述列明负责人、版本、兼容样例与提交 SHA，待另一方 review 后再切换生产路径。无法联系另一方时只实现独立模块和 mock，不宣称已协调完成，不向其分支提交，不强推。

开始算法阶段时 main 仍为 `90b861d`，开放 #14/#20，查询远端未见 intelligence 分支；这不能排除 Neon 的本地工作。当前模块没有修改其训练、排序、Rime 或词库实现。

## 接口与下一步

见 [算法接口](algorithm-interface.md) 和 [模型格式](model-format.md)。请 Neon 重点确认：候选 ID 的请求生命周期、绝对原生索引、未知分段范围 None、完整评分表/置信度、ASCII 拼音与受限上下文、提案选择语义、CPU 指令集与张量/量化约定、离线适配器的可取消性与资源测量、模型许可/签名交付。

本轮 runtime 已有无模型、模拟模型与超时/Busy 原样回退。提案仅定义/校验；模型清单只校验结构；尚未实现真实权重装载、可信签名认证、硬内存隔离或桌面挂接。不得将这些边界当成已交付推理产品。

后续顺序：先收敛 #20 的 CI/实机风险，再完善现有个人词库的加密持久化产品接线和 Windows 管理；同步代理另开 PR 解决耐久队列；模型接入以小 PR 逐步加入。真实 Windows 应用/安装卸载、macOS/移动端/VPS、P95/内存仍需相应环境验收。

## 本阶段验证记录

本地工具链 Rust 1.99.1；10 项算法契约与 3 项清单测试通过，原有 engine 测试通过。fmt、Clippy、工作区测试、Release、安全/凭据和网络边界检查结果在 PR 验证记录中更新；CI 必须继续覆盖最低 Rust 1.89 的原生 Rime 路径。无实际模型性能数据，5ms/64MiB 是预算。修改文件清单以 PR diff 为准。未更改生产密钥、私人数据、正式发布或付费资源。
