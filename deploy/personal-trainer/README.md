# Lexora 1C2G VPS 个人习惯归档与动态 Adapter 训练节点部署说明

> **隐私信任边界声明**：与零知识同步服务器（仅存密文）不同，本训练节点需要读取脱敏后的短上下文习惯信号才能计算冻结基座特征与梯度。**仅限本人自托管、显式开启的私有节点使用**，切勿作为多用户公共服务对外开放。

## 资源实测画像（1C2G VPS）

- **二进制体积**：单文件纯 Rust 二进制（Release 约 5–10 MB），零 Python / PyTorch 依赖。
- **运存占用**：训练峰值约 **60–120 MB RAM**（`systemd` 限额 `MemoryMax=512M`、`CPUQuota=60%`、`Nice=19`），不抢占同机运行的其他服务。
- **产物体积**：每次更新导出的 `current.lxmd`（`PersonalAdapter` + 个人归档 Bigram）仅约 **100–200 KiB**。

## 一键部署与一键拉取（推荐）

### 1. 1C2G VPS 一键部署
在 VPS 上执行（自动检测低运存补 swap、单线程编译、建低权用户、生成 Ed25519 密钥并启用 `systemd` 夜间限流任务）：
```bash
sudo bash deploy/personal-trainer/install-vps.sh \
  --base-model /path/to/v3_gru_6m_kd_20261206_113634.lxmd
```
> 若已在其他机器编好 Linux 二进制，追加 `--bin /tmp/lexora-personal-trainer` 可秒装跳过编译；若有通用中文回放文本，追加 `--replay /path/to/replay.txt`。

部署完成后终端会直接输出你的 **Ed25519 公钥** 和对应的本地一键拉取命令。

### 2. 本地输入法一键拉取（自动验签 + 原子安装）
- **Windows（PowerShell）**：
  ```powershell
  # 首次带参数运行（自动保存配置到 ~\.lexora\personal-trainer.json）
  .\scripts\pull-personal-adapter.ps1 -VpsHost <VPS_IP> -VpsUser <SSH用户> -PubKey <64位公钥>

  # 以后每天直接零参数一键拉取：
  .\scripts\pull-personal-adapter.ps1

  # 可选：顺便推送本地习惯 JSONL 并触发 VPS 立刻训练一轮再拉回：
  .\scripts\pull-personal-adapter.ps1 -PushHabits .\my-habits.jsonl -TriggerTrain
  ```
- **Linux / macOS**：
  ```bash
  # 首次运行
  bash scripts/pull-personal-adapter.sh --host <VPS_IP> --user <SSH用户> --pubkey <64位公钥>
  # 以后直接零参数一键拉取
  bash scripts/pull-personal-adapter.sh
  ```

拉取脚本会强制执行 **Ed25519 签名 + 基座 SHA-256 绑定校验**，通过后写入 `%LOCALAPPDATA%\Lexora\models\personal-adapter.lxmd`（Linux/macOS 为 `~/.local/share/lexora/models/`），桌面输入法核心在加载基座模型时会自动探测并挂载。

---

## 手动部署步骤（Ubuntu / Debian x86_64）

### 1. 编译单二进制
```bash
cargo build --release -p lexora-personal-trainer
sudo install -m 0755 target/release/lexora-personal-trainer /usr/local/bin/
```

### 2. 初始化目录与 Ed25519 签名密钥
```bash
sudo useradd --system --home /var/lib/lexora-trainer --shell /usr/sbin/nologin lexora-trainer
sudo mkdir -p /var/lib/lexora-trainer/{base,inbox/processed,keys,artifacts}
sudo chown -R lexora-trainer:lexora-trainer /var/lib/lexora-trainer

# 生成 Ed25519 签名密钥对（记录输出中的 public_key_hex 固定到客户端配置）
sudo -u lexora-trainer lexora-personal-trainer keygen --out-dir /var/lib/lexora-trainer/keys
```

### 3. 放入冻结基座与通用防退化门禁集
将 `v3_gru_6m_kd_20261206_113634.lxmd` 与 `benchmarks/quality/homophone_context.tsv` 复制到 `/var/lib/lexora-trainer/base/`。
可选：放入一份通用中文回放文本（每行一句常见中文，如 500–2000 行）并在 service 中添加 `--replay /var/lib/lexora-trainer/base/replay.txt`。

### 4. 启用夜间定时任务
```bash
sudo cp deploy/personal-trainer/lexora-personal-trainer.service /etc/systemd/system/
sudo cp deploy/personal-trainer/lexora-personal-trainer.timer /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now lexora-personal-trainer.timer

# 手动试跑一次并查看状态
sudo systemctl start lexora-personal-trainer.service
sudo -u lexora-trainer lexora-personal-trainer status --db /var/lib/lexora-trainer/habits.sqlite3
```

### 5. 客户端拉取与验签
客户端只需拉取 `artifacts/current.lxmd` 和 `artifacts/current.sig.json`，先用固定的 `public_key_hex` 验签，再调用 `IntelligencePipeline::load_personal_adapter_file()` 热加载；若基座版本更新或验签失败，自动回退至纯基座模型。

---

## 互联网热词持续学习（词形成 + 推荐词语联动优化）

云端节点支持从公开热门榜（`baidu`、`bilibili`、`zhihu`、`toutiao` 或自定义 `file:`/`url:https://...`）定期抓取热词、通过隐私/简体汉字过滤器清洗生成拼音索引与搭配 bigram，并与个人习惯一起打包签发到 `current.lxmd`（客户端依然 100% 离线）：

```bash
# 手动抓取一轮热词写入 SQLite 热词库（默认 14 天半衰期，最多保留 3000 条）
sudo -u lexora-trainer lexora-personal-trainer fetch-hotwords \
  --db /var/lib/lexora-trainer/habits.sqlite3 \
  --sources baidu,bilibili,zhihu,toutiao

# daemon 模式下追加 --hotwords 即可自动每 4 小时拉取并增量打包更新（详见 lexora-personal-trainer-daemon.service）
```
