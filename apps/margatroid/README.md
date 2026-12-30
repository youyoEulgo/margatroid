# Margatroid 应用入口

[main.rs](src/main.rs) 负责初始化应用目录、启动 [Compose](../../crates/margatroid/compose/README.md) 和处理退出信号。安装和更新方法见[安装指南](../../doc/zh-CN/install.md)。

## 构建与运行

从仓库根目录构建工作台和服务：

```sh
(cd ui/margatroid && bun install --frozen-lockfile && bun run build)
cargo build --locked --release -p margatroid
./target/release/margatroid
```

源码版的 `MARGATROID_HOME` 默认为 `~/.margatroid`，`MARGATROID_DATA` 默认跟随资源根。Windows 发行版分别默认使用安装目录和 `%APPDATA%\Margatroid`。

## 安装

[install.sh](../../install.sh) 先用 Bun 构建三个 UI，再用 Cargo 编译 release。主程序安装到 `~/.margatroid/bin/margatroid`，工作台嵌入主程序。其余路径相对于 `$MARGATROID_HOME`：

| 产物 | 安装位置 |
| --- | --- |
| `tool_runner`、`shell-client`、Landstrip | `bin/` |
| `mcp-client` | `tools/margatroid/mcp-register/dev/bin/` |
| `ui/driver/dist/index.html` | `agent-drivers/margatroid/assistant/dev/ui/index.html` |
| `ui/subagent/dist/index.html` | `agent-drivers/margatroid/assistant/dev/subagent-ui/index.html` |

每次安装更新四个可执行文件和两个 Driver 页面，保留其他同名资源。

- `--update-resources`：用仓库版本覆盖同名资源。
- `--skip-build`：使用 `target/release/` 和两个 Driver 的 `dist/index.html`。

安装脚本复用版本匹配的 Landstrip 0.22.5，下载时校验 SHA-256。自行管理 Landstrip 时使用 `--skip-landstrip`。
