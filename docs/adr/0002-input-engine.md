# ADR-0002：基础输入引擎采用 librime，并设计可替换抽象层

## 背景
从零实现一个可与商业输入法竞争的拼音引擎（切分、词典、语言模型、整句解码）需要数年时间；输入准确率首先取决于词库和语言模型。

## 决定
1. 基础引擎使用 **librime**（BSD-3-Clause），通过其 C API（`rime_get_api()` 返回的函数表）调用。
2. Rust 核心定义 `Engine` trait，提供两个实现：
   - `RimeEngine`：librime 后端，用于桌面端正式使用；
   - `LiteEngine`：纯 Rust 实现的拼音切分 + 词典检索 + 二元模型，用于单元测试、无 librime 环境与移动端降级。
3. 个性化（用户词、词频、置顶、黑名单、快捷短语、敏感过滤）由 Lexora 在 `PersonalizedEngine` 包装层完成，与具体引擎无关。这样个人词库与同步不依赖 librime 的 userdb 格式。
4. 不使用 librime 的内置同步功能（基于共享目录、无加密）。

## 备选方案
- **完全自研引擎**：控制力最强，但短期内准确率不可能达到可用水平。
- **libpinyin / libgooglepinyin**：可选，但跨平台验证与生态不如 librime。后续可作为 `Engine` 的另一实现评估。

## 后果
- 需要处理 librime 的 C++ 运行时、Boost 等依赖在各平台的打包；iOS 上体积与内存需评估。
- librime 的部署目录（schema、词库编译结果）需要放在输入法进程可读、AppContainer 可访问的位置（Windows）。

## 实现进度

`core/rime` 用 C++ 保持 librime 版本化结构体的布局与原生库一致，Rust 仅接收候选和提交的 UTF-8 文本。第一版通过系统链接器加载 librime 共享库，以 `native` 特性和常规 Rust 构建隔离。运行时使用预编译数据与专用会话，不运行部署和用户词库同步。Windows、macOS 的库分发与平台装载待验证。
