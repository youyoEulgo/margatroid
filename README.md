# Margatroid

Margatroid 是一个 Agent 运行框架。它提供 Workspace、Agent 生命周期、消息与存储、模型推理、工具进程、包装器以及 WebSocket API；具体 Agent 如何组织上下文、推进回合、调用工具和压缩会话，由 Lua 驱动。

## 构建

构建环境：Rust、Bun、Bash 3+。

```bash
git clone https://github.com/youyoEulgo/margatroid.git
cd margatroid
./install.sh
"$HOME/.local/bin/margatroid"
```

### 数据目录

应用主目录默认为 `~/.margatroid`，可通过 `MARGATROID_HOME` 指定绝对路径。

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

### 配置

首次启动时，服务在应用主目录创建 `config.toml` 和 `models.toml`。

`config.toml` 的默认监听地址：

```toml
[server]
bind = "127.0.0.1:3939"
```

`models.toml` 示例：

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

项目采用 [MIT 许可证](LICENSE)，第三方说明见 [NOTICE](NOTICE)。
