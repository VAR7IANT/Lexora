# ADR-0005：同步服务器使用 Go + 纯 Go SQLite（WAL）

## 决定
- 语言：Go（单二进制、交叉编译简单、标准库 `crypto/tls`、`net/http` 成熟）。
- 存储：SQLite WAL 模式，驱动使用 `modernc.org/sqlite`（纯 Go 转译，无需 cgo），从而可以 `CGO_ENABLED=0` 构建 amd64/arm64 静态二进制。
- 不依赖 Redis、PostgreSQL、消息队列；PostgreSQL 作为后续可选后端，通过存储接口扩展。
- 服务器不运行语言模型，不处理明文。
- 管理后台静态文件通过 `embed` 内嵌，不依赖外部 CDN。

## 备选方案
- `mattn/go-sqlite3`：成熟但需要 cgo，交叉编译复杂。
- Rust（axum）：可复用核心代码，但服务器不需要解密逻辑，Go 的部署与运维生态对 VPS 用户更友好，也符合需求建议。

## 后果
- `modernc.org/sqlite` 性能略低于 cgo 版本，对单用户/小团队场景足够；需在 256 MB VPS 上实测。
