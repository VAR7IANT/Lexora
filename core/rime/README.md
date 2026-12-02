# librime 离线后端

`lexora-rime` 实现 `lexora-engine::Engine`。启用 `native` 时通过系统链接器使用 librime 1.13 或更新版本的共享库，构建需要 C++ 编译器、pkg-config 和 `rime.pc`。默认工作区构建无需安装 librime。

Debian 13 上安装 `librime-dev`、`librime-bin` 和 `pkg-config` 后，从仓库根目录执行以下命令。

```sh
cargo test --locked -p lexora-rime --features native

tmp="$(mktemp -d)"
mkdir "$tmp/prepare" "$tmp/bundle"
rime_deployer --build "$tmp/prepare" "$PWD/core/rime/tests/data" "$tmp/bundle"
cargo run --release --locked -p lexora-rime --features native --example native_quality -- \
  "$tmp/bundle" benchmarks/quality/rime-smoke.tsv
```

原生调用按进程序列化，各输入焦点使用独立的会话。给 `RimeEngine::new` 提供预编译、由安装包控制的只读资源目录。原生调用仅处理当前组字，最多接受 128 个 ASCII 字节，并取前 128 个候选。平台适配层换焦时调用 `Engine::reset`。未有平台 UI 接入。

| 操作 | API |
| --- | --- |
| 更新组字并获取首页 | `Engine::candidates` |
| 按零基偏移翻页 | `RimeEngine::candidate_page` |
| 选择最近一页的候选 | `RimeEngine::select_candidate`。返回 `None` 时继续读取剩余候选，返回文本时由前端上屏 |
| 取消或切换焦点 | `Engine::reset` |

开发资源采用 `lexora_pinyin` 方案。原生候选由 librime 管理选中范围，`Candidate::consumed` 为 0。选词时使用原生会话选择接口，保留分段选词行为。

发布前需要固定原生库和词库版本、验证资产完整性，并在各平台实测打包。发布构建需验证 `ENABLE_LOGGING=OFF` 和禁用外部插件的配置。方案部署工具仅在构建与测试阶段运行。
