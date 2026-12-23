# Margatroid

Margatroid 是一个 Agent 运行框架。它提供 Workspace、Agent 生命周期、消息与存储、模型推理、工具进程、沙箱以及 WebSocket API；具体 Agent 如何组织上下文、推进回合、调用工具和压缩会话，由 Lua 驱动。

## 构建

要求安装Rust工具链（Cargo/rustc）。

```bash
git clone https://github.com/youyoEulgo/margatroid.git
cd margatroid
./install.sh --help  # 查看选项、安装路径和示例，不执行安装
./install.sh
"$HOME/.local/bin/margatroid"
```

安装脚本使用 Bash 3 及以上版本。默认直接使用仓库中的前端构建产物，**不需要 Bun 或 Node.js**。

只有修改前端并需要重新构建时，才运行 `./install.sh --build-ui`。需要 Bun 和符合 `ui/margatroid/package.json` 中 `engines.node` 的 Node.js。脚本先在 `ui/margatroid` 执行 `NODE_ENV=development bun install --frozen-lockfile` 为三个项目准备共享依赖（首次可能联网，不改锁文件），再依次运行工作台的 `bun run type-check` 和 `bun run build-only`，最后在 `ui/driver`、`ui/subagent` 各执行 `bun run build`。工作台分步执行，不依赖 `run-p` 并行调度，也不需要全局安装 `npm-run-all2`。

构建失败时，查看输出中的平台、工具版本和路径、失败阶段、退出码以及 `Reproduce` 后的命令。可单独重跑该步骤定位问题。如果直接运行工作台的 `bun run build` 遇到 `run-p: command not found`，请先在仓库根目录执行 `(cd ui/margatroid && NODE_ENV=development bun install --frozen-lockfile)`，检查是否跳过了开发依赖。

本次生成的 Driver 和 Subagent UI 文件会覆盖安装目录中的对应入口，其他已有资源仍由 `--update-resources` 控制。`--build-ui` 可与 `--skip-build` 组合：仍构建并安装 Driver/Subagent UI，但主界面嵌入旧 release 二进制，更新主界面需要重新编译 Rust。首次启动时，主程序补齐缺失目录、最简服务配置和空模型列表；已有内容继续保留。开始推理前，在模型配置中填写有效的API地址、模型与凭据。

### 数据目录

`MARGATROID_HOME` 指定应用主目录，采用绝对路径；省略时使用用户主目录下的 `.margatroid`。运行时创建缺失的bin与资源目录，将缺失的config.toml初始化为回环监听配置、models.toml初始化为 `models = []`，并向子进程传递解析后的 `MARGATROID_HOME`。构建、资源部署与依赖下载由独立安装脚本执行。

```text
$MARGATROID_HOME/
├── bin/
├── config.toml
├── models.toml
├── workspaces/
├── agent-drivers/
├── messages/
├── wrappers/
└── tools/
```

主程序安装到用户可执行目录 `~/.local/bin/margatroid`。四类资源目录对应仓库 `resources/` 中的同名目录。共用辅助程序tool_runner、Landstrip与shell-client位于应用主目录bin；MCP专用mcp-client位于mcp-register资源的dev/bin，由所属资源按自身路径调用。

服务配置示例，端口仅为示例值：

```toml
[server]
bind = "127.0.0.1:3939"
```

首次启动的 `models.toml` 使用空模型列表。开始推理前配置至少一个有效路由；以下展示添加路由的完整文件格式，使用前替换地址、模型和凭据：

```toml
[[models]]
id = "default"
provider = "openai"
api_type = "responses"
base_url = "https://api.openai.com/v1"
model = "YOUR_MODEL"
api_key = "..."
```

推理支持 DSH / pi-ai 1.8.0 的十种 `KnownApi` wire 协议，通过六种具体请求格式和十六种显式 provider/API 组合接入。`provider_config` 由各厂商边界以具体类型解释，Azure/Codex、Google/Vertex、Bedrock、Mistral 与 Pi 的端点及凭据配置见 [推理配置说明](crates/margatroid/inference/plugin/README.md)。应用提供有效凭据及显式模型能力；模型目录、ADC/profile 与 OAuth 登录、token 刷新由应用管理。

### 沙箱

可信supervisor在沙箱外管理子进程，选中沙箱后执行 `/bin/sh main.sh <worker命令及参数>`；脚本通过 `"$@"` 接收完整参数数组，并用 `exec` 交给自己的隔离程序。保持原始PATH；依赖私有二进制的脚本显式设置：

```sh
export PATH="${MARGATROID_HOME:?}/bin${PATH:+:$PATH}"
```

内置资源使用Landstrip 0.22.5，Linux选择container，macOS使用Seatbelt。资源自行读取同目录policy.json；宿主只认识main.sh入口。安装器将共享依赖放入 `$MARGATROID_HOME/bin`，版本匹配时保留现有Landstrip。沙箱选择为空时，supervisor直接运行原始worker命令。平台适配见[工具运行说明](crates/margatroid/tool/plugin/README.md)。

read-only资源允许读取应用bin与tools资源树，应用模型配置及Workspace数据继续按私有目录规则隔离。

## 前端开发

前端项目统一位于 `ui/`：

- `ui/margatroid/`：Margatroid 主界面，构建输出为本目录的 `dist/`，由后端嵌入。
- `ui/driver/`：Driver 界面，构建输出到 Assistant 资源的 `ui/index.html`。
- `ui/subagent/`：子代理界面，构建输出到 Assistant 资源的 `subagent-ui/index.html`。

手动开发时，在 `ui/margatroid/` 执行 `bun install --frozen-lockfile` 安装共用依赖；三个项目可分别在各自目录执行 `bun run build`。Driver 和子代理通过相对路径复用主界面的源码及依赖。

## 资源与扩展

资源标识采用完整的 `type:scope/name:tag`，例如：

```text
driver:margatroid/assistant:dev
tool:margatroid/task-list:dev
message:margatroid/assistant-soul:dev
wrapper:margatroid/workspace-write:dev
```

`message` 资源以 `message.toml` 为入口，`wrapper` 资源以 `main.sh` 为入口。文件型工具由宿主导入，例如：

```lua
local ok, err = margatroid.tools:import("tool:margatroid/task-list:dev", "task_list")
```

静态工具以 `main.lua` 为入口，同目录的 `description.md` 提供描述，`input.schema.json` 提供参数Schema。导入时加载描述与Schema快照，执行时读取实际脚本。动态注册显式指定 `script_path`，描述可选字符串或 `description_path` 文件，Schema可选 `input_schema` 值或 `schema_path` 文件；每组来源选择一项，注册完成后保存值快照。Driver使用同一份 `main.lua` 作为程序入口。

Assistant默认初始化保存在资源的 `setting.toml`，按表声明 Block、消息、工具和包装器。`initialization.custom` 按顺序调用已导入工具，每项为 `{tool, arguments}`，参数是 JSON 字符串。公共Lua宿主、注册能力及工具生命周期见 [工具说明](crates/margatroid/tool/README.md) 和 [Lua运行时说明](crates/margatroid/lua_runtime/README.md)。

## 许可证

项目采用 [MIT许可证](LICENSE)，第三方说明见 [NOTICE](NOTICE)。
