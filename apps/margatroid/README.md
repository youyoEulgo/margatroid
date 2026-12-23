# margatroid 应用入口

`margatroid` 包把 Compose 装配结果作为服务进程运行。
维护应用启动和信号处理时，从本包进入；安装由项目根目录的独立Bash脚本执行。领域装配见
[compose](../../crates/margatroid/compose/README.md)，使用与安装步骤见[项目 README](../../README.md)。

## 可执行入口

[Cargo.toml](Cargo.toml) 声明服务binary `margatroid`，负责定位数据目录、补齐启动所需目录和最简配置、调用 `build_app`，持续推进应用运行与关停。

服务入口优先读取绝对路径 `MARGATROID_HOME`，省略时使用用户主目录下的 `.margatroid`，并将当前可执行文件路径交给 `ApplicationOptions.runner_path`。
启动创建线程前，把解析后的 `MARGATROID_HOME` 传给后续子进程，PATH沿用启动环境。
启动时补齐 `bin`、`workspaces`、`agent-drivers`、`messages`、`wrappers` 和 `tools` 目录；
缺失的config.toml初始化为 `[server]` 下 `bind = "127.0.0.1:3939"`，缺失的models.toml初始化为 `models = []`。已有文件继续按原内容读取，配置由Compose装配的领域校验。相对根目录、默认用户主目录缺失、配置读取失败或装配失败时返回错误。
[config.example.toml](config.example.toml) 展示监听地址、来源和日志等级配置。

## 一次服务运行

从 workspace 根目录构建并启动：

```sh
cargo build --release -p margatroid
./target/release/margatroid
```

准备好的数据目录包含 `config.toml`、`models.toml` 以及所需资源定义。
Linux/glibc 的 daemon 在启动线程前将分配区上限设为 2、大块分配的 mmap 阈值设为 256 KiB，以减少多线程短时大请求结束后的内存滞留。这不是 RSS 上限，不定时执行 `malloc_trim`。若已有 `MALLOC_*`、`LD_PRELOAD` 或 `GLIBC_TUNABLES` 中的 `glibc.malloc.*`，则沿用部署环境配置。其他平台和工具 Runner 不做此调整。

`run` 创建 App、取得 `AxumHandle` 与 `RuntimeHandle`，随后进入 `run_until`。
Axum 成功绑定后，启动提示通过 tracing 输出实际监听地址、Web UI 和 `/ws` 地址。
监听端口为 `0` 时提示使用实际分配端口；通配监听地址的浏览器链接使用相应回环地址。

Unix 的 SIGINT、SIGTERM，以及其他平台的 Ctrl+C，设置停止标记并唤醒运行循环。
退出循环后，入口反复等待 `compose::shutdown_app` 完成领域清理；清理期间继续监听信号。
领域清理错误进入诊断与继续监督流程，Axum 最终错误在领域收口后作为进程错误返回。
完整时序见 [main.rs](src/main.rs) 与[关停测试](tests/shutdown.rs)。

## 工具 runner 模式

首个参数为 `--margatroid-tool-supervisor` 或 `--margatroid-tool-worker` 时，
入口创建单线程 Tokio runtime 并交给 `tool_plugin::runner_main`，以其返回值作为退出码。
Linux与macOS的supervisor接受 `--margatroid-tool-supervisor --sandbox <main.sh>`，
worker 使用 `--margatroid-tool-worker`；参数解析、JSON 协议和子进程监督见
[tool handler](../../crates/margatroid/tool/plugin/src/handler.rs)。
服务通过同一可执行文件承载这些模式，独立工具入口另见
[tool_runner.rs](../../crates/margatroid/tool/plugin/src/bin/tool_runner.rs)。

## 安装脚本职责

从checkout根目录调用独立脚本：

```sh
./install.sh --help
./install.sh [--build-ui] [--skip-build] [--skip-landstrip] [--update-resources]
```

脚本支持Bash 3及以上版本。编译阶段使用Cargo构建margatroid、tool_runner、shell-client和mcp-client；`--skip-build`选择已有release产物。脚本始终检查这四个可执行文件，以及主UI、Assistant UI和Subagent UI的预编译入口。

主程序margatroid安装到用户可执行目录 `$HOME/.local/bin/margatroid`。应用数据与依赖使用MARGATROID_HOME规则；共用辅助程序tool_runner、shell-client与Landstrip位于应用主目录bin，mcp-client作为专用依赖位于mcp-register资源的dev/bin。脚本准备目录、部署程序和资源，首次配置由服务启动入口补齐。

Landstrip检查先运行私有bin/landstrip的 `--version`，精确匹配 `landstrip 0.22.5` 且退出成功时保留现有文件。其余情况通过curl下载官方归档和SHA256摘要，用sha256sum或shasum校验，提取并部署到私有bin后验证版本，再执行doctor检查。下载阶段使用curl、tar及一种SHA256命令；Linux选择container后端，macOS使用平台后端。`--skip-landstrip`选择直接部署本地构建产物。

脚本对失败退出输出红色ERROR和英文详情，列出阶段、编译状态、主程序替换状态及退出码；主程序已替换而后续失败时标明部分安装，成功时输出实际更新位置与最终完成提示。

资源复制默认保留已有文件，`--update-resources`选择覆盖；共享shell-client与MCP专用helper均刷新为构建产物。写入通过同目录临时文件及rename完成，路径校验对符号链接返回错误。脚本实现见 [install.sh](../../install.sh)。

## 源码与测试导航

- [main.rs](src/main.rs)：服务启动、runner 分派、监听地址提示与信号处理。
- [lifecycle.rs](tests/lifecycle.rs)：默认与自定义主目录、最简配置补齐和已有内容保留。
- [shutdown.rs](tests/shutdown.rs)：真实进程、失败启动、重复信号和后代回收。
- [bundled_drivers.rs](tests/bundled_drivers.rs)：随包 Driver、资源及模型文件 API。
- [mcp_update.rs](tests/mcp_update.rs)：MCP 注册更新与初始化指令保存。
- [web_tools.rs](tests/web_tools.rs)：随包 Web 工具请求与结果处理。
