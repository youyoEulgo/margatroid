# Margatroid

Margatroid 是一个 Agent 运行框架。它提供 Workspace、Agent 生命周期、消息与存储、模型推理、工具进程、包装器以及 WebSocket API；具体 Agent 如何组织上下文、推进回合、调用工具和压缩会话，由 Lua 驱动。

## 构建

要求安装Rust工具链（Cargo/rustc）。

```bash
git clone https://github.com/youyoEulgo/margatroid.git
cd margatroid
./install.sh --help  # 查看选项、安装路径和示例，不执行安装
./install.sh
"$HOME/.local/bin/margatroid"
```

安装脚本使用 Bash 3 及以上版本。默认直接使用仓库中的前端预构建产物，**不需要 Bun 或 Node.js**。

生成的 Driver 和 Subagent UI 文件会覆盖安装目录中的对应入口，其他已有资源仍由 `--update-resources` 控制。`--build-ui` 可与 `--skip-build` 组合：仍构建并安装 Driver/Subagent UI，但主界面嵌入旧 release 二进制

### 数据目录

`MARGATROID_HOME` 指定应用主目录，采用绝对路径；省略时使用用户主目录下的 `.margatroid`。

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

config.toml
```toml
[server]
bind = "127.0.0.1:3939"
```

model.toml
```toml
[[models]]
id = "default"
provider = "openai"
api_type = "responses"
base_url = "https://api.openai.com/v1"
model = "YOUR_MODEL"
api_key = "..."
```

## 许可证

项目采用 [MIT许可证](LICENSE)，第三方说明见 [NOTICE](NOTICE)。
