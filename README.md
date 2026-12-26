# Margatroid

Margatroid 是一个 Agent 运行框架。框架管理工作区、Agent 生命周期、消息存储、推理和工具进程。Lua Driver 负责组织上下文、推进回合、调用工具和压缩对话。客户端通过 WebSocket API 与服务通信。

[快速上手](doc/README.md#快速上手) · [开发文档](doc/README.md#开发文档) · [接口参考](doc/README.md#接口参考)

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
├── skills/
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
