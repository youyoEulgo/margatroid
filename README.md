# Margatroid

Margatroid 是一个 Agent 运行框架。它提供 Workspace、Agent 生命周期、消息与存储、模型推理、工具进程、沙箱以及 WebSocket API；具体 Agent 如何组织上下文、推进回合、调用工具和压缩会话，由 Lua 驱动。

## 构建

要求安装Rust工具链（Cargo/rustc）。

```bash
git clone https://github.com/youyoEulgo/margatroid.git
cd margatroid
./install.sh
"$HOME/.local/bin/margatroid"
```

安装脚本使用Bash 3及以上版本，负责编译程序、检查并部署资源和依赖。默认使用已有前端产物；传入 `--build-ui` 后，先用 Bun 在 `ui/margatroid/`、`ui/driver/`、`ui/subagent/` 依次执行 `bun run build`，成功后再编译 Rust 并安装。使用前先在 `ui/margatroid/` 执行 `bun install`。本次生成的 Driver 和 Subagent UI 文件会覆盖安装目录中的对应入口，其他已有资源仍由 `--update-resources` 控制。`--build-ui` 可与 `--skip-build` 组合：仍构建并安装 Driver/Subagent UI，但主界面嵌入旧 release 二进制，更新主界面需要重新编译 Rust。首次启动时，主程序补齐缺失目录、最简服务配置和空模型列表；已有内容继续保留。开始推理前，在模型配置中填写有效的API地址、模型与凭据。

### 数据目录

`MARGATROID_HOME` 指定应用主目录，采用绝对路径；省略时使用用户主目录下的 `.margatroid`。运行时创建缺失的bin与资源目录，将缺失的config.toml初始化为回环监听配置、models.toml初始化为 `models = []`，并向子进程传递解析后的 `MARGATROID_HOME`。构建、资源部署与依赖下载由独立安装脚本执行。

```text
$MARGATROID_HOME/
├── bin/
├── config.toml
├── models.toml
├── workspaces/
├── agent-drivers/
├── prompts/
├── sandboxes/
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

在 `ui/margatroid/` 执行 `bun install` 安装共用依赖；三个项目分别在各自目录执行 `bun run build`。Driver 和子代理通过相对路径复用主界面的源码及依赖。

## 资源与扩展

资源标识采用完整的 `type:scope/name:tag`，例如：

```text
driver:margatroid/assistant:dev
tool:margatroid/task-list:dev
prompt:margatroid/assistant-soul:dev
sandbox:margatroid/workspace-write:dev
```

文件型工具通过MCL导入，例如：

```text
IMPORT TOOL tool:margatroid/task-list:dev AS task_list
```

静态工具以 `main.lua` 为入口，同目录的 `description.md` 提供描述，`input.schema.json` 提供参数Schema。导入时加载描述与Schema快照，执行时读取实际脚本。动态注册显式指定 `script_path`，描述可选字符串或 `description_path` 文件，Schema可选 `input_schema` 值或 `schema_path` 文件；每组来源选择一项，注册完成后保存值快照。Driver使用同一份 `main.lua` 作为程序入口。

Assistant默认初始化保存在资源的 `setting.toml`，每条指令为 `{command, arguments}`，先执行default再执行custom。公共Lua宿主、注册能力及工具生命周期见 [工具说明](crates/margatroid/tool/README.md) 和 [Lua运行时说明](crates/margatroid/lua_runtime/README.md)。

Assistant默认 `[inference]` 为空；初始化遇到空配置时跳过选模，由前端在首次推理前通过 `EFFECT model_set ?` 激活模型，已有非空配置时直接按该配置设置模型。子代理在初始化时通过 `margatroid.agent:info` 获取父Agent当前生效的推理配置，写入自己的配置后设置模型，沿用父Agent的模型选择和采样参数。自动压缩同样查询当前模型的上下文窗口。子代理使用独立对话，其余初始设置取自Driver资源模板。

Assistant在每次普通推理或压缩前向历史追加纯tag消息，以Driver自定义的inference或compact对象表达过程，并用token关联本次响应。推理参数携带同一对象tag，返回结果使用普通assistant或error；超限压缩完成后的推理复用原token，压缩自身使用独立token。全部错误写入历史，保留关联标签。inject容器按顺序装入system、user、assistant和tool_call基础消息；纯tag留在历史展示侧。

Assistant通过handle_error统一接收错误。请求体超限先调用普通压缩；超时、连接失败、断流、HTTP 408/425/429/500/502/503/504及上游明确的临时繁忙错误按5秒间隔重试，最多5次。每次等待前写入同token的retry标签，包含attempt、total和delay_ms，并记录日志；成功响应进入entry.pending继续正常处理，不可重试、压缩失败或次数耗尽则结束当前回合。摘要调用自身的错误由当前压缩流程记录并返回。append_history只写入历史并返回带真实序号的消息，子代理正文输出由assistant分支负责，错误日志与子代理错误输出由handle_error负责。

Assistant Driver 在最终失败时写入同 token 的纯 `failed:{}` 标签，覆盖永久错误、重试耗尽及压缩失败等路径；错误正文保留在 error 历史中。压缩恢复失败分别结束压缩组与原推理组。前端需据此替换等待状态并直接展示错误，具体接入要求见 共享 API 的前端交付说明；现有前端尚未接入。

Agent的state.sqlite保存独立会话记录：稳定session_identity与来源绑定的不透明session_extension，启动时恢复为内存当前值。缓存标识从稳定身份生成，跨同一持久Agent重启保持不变；运行实例身份仍每次重新生成。会话扩展更新先核对当前请求，再提交数据库并更新内存；会话记录不参与Block快照或回档。数据库结构版本为6，旧结构明确失败，不自动迁移。消息extension随历史、Block与快照保存在已有payload中；专用层按厂商、API、模型、路由及内容前缀校验来源后重组原生内容项。OpenAI缓存标识由稳定会话值生成，Anthropic缓存使用ephemeral标记；具体组合、配置及来源绑定见 [推理说明](crates/margatroid/inference/README.md)。

持久Agent布局包含 `state.sqlite`、`setting.toml` 和 `state.sqlite.blocks/<Block名>/`，timeline及业务快照与Agent一起管理。

## 许可证

项目采用 [MIT许可证](LICENSE)，第三方说明见 [NOTICE](NOTICE)。
