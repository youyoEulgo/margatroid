# Margatroid 应用入口

[main.rs](src/main.rs) 负责初始化应用目录、启动 [Compose](../../crates/margatroid/compose/README.md) 和处理退出信号。源码安装见[项目 README](../../README.md)。

## 构建与运行

从仓库根目录构建工作台和服务：

```sh
(cd ui/margatroid && bun install --frozen-lockfile && bun run build)
cargo build --locked --release -p margatroid
./target/release/margatroid
```

`MARGATROID_HOME` 默认为 `~/.margatroid`。服务启动时补齐目录和配置，将解析后的绝对路径传给子进程。

监听地址、允许的来源和日志配置见 [config.example.toml](config.example.toml)。端口设为 `0` 时，启动日志显示系统分配的端口。

Linux/glibc 下，服务默认使用 2 个分配区，mmap 阈值为 256 KiB。`MALLOC_*`、`LD_PRELOAD` 或 `GLIBC_TUNABLES` 中的 `glibc.malloc.*` 配置优先。

收到 SIGINT 或 SIGTERM 后，服务唤醒运行循环，调用 `compose::shutdown_app`，等待任务和子进程退出。完整时序见[关停测试](tests/shutdown.rs)。

## 工具进程

`ApplicationOptions.runner_path` 指向当前可执行文件。`--margatroid-tool-supervisor` 和 `--margatroid-tool-worker` 将入口切换到 `tool_plugin::runner_main`。监督进程按宿主平台使用包装器：Linux 和 macOS 选择 `main.sh`，Windows 选择 `main.cmd`。Windows 的工具进程树由宿主 Job Object 管理。

- [进程监督与通信协议](../../crates/margatroid/tool/plugin/src/handler.rs)
- [独立 tool_runner 入口](../../crates/margatroid/tool/plugin/src/bin/tool_runner.rs)

## 安装

[install.sh](../../install.sh) 先用 Bun 构建三个 UI，再用 Cargo 编译 release。主程序安装到 `~/.local/bin/margatroid`，工作台嵌入主程序。其余路径相对于 `$MARGATROID_HOME`：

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

## 集成测试

- [shutdown.rs](tests/shutdown.rs)：服务关停和子进程回收。
- [lifecycle.rs](tests/lifecycle.rs)：默认与自定义主目录、最简配置补齐和已有内容保留。
- [bundled_drivers.rs](tests/bundled_drivers.rs)：随包 Driver、资源及模型文件 API。
- [mcp_update.rs](tests/mcp_update.rs)：MCP 注册更新与初始化指令保存。
- [web_tools.rs](tests/web_tools.rs)：随包 Web 工具请求与结果处理。
- [extensions.mjs](tests/extensions.mjs)：用临时主目录和本地 stdio 回显服务验证中文 Skill、MCP 注册、更新和 Agent 重启恢复。构建 `margatroid` 和 `mcp-client` 后，从仓库根运行 `bun apps/margatroid/tests/extensions.mjs`，可追加二进制目录（默认 `target/release`）。测试仅在临时配置中关闭 Wrapper，无需模型或外部 MCP 服务。
