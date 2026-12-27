# Margatroid

Margatroid 是一个 Agent 运行框架。框架管理工作区、Agent 生命周期、消息存储、推理和工具进程。Lua Driver 负责组织上下文、推进回合、调用工具和压缩对话。客户端通过 WebSocket API 与服务通信。

[快速上手](doc/README.md#快速上手) · [开发文档](doc/README.md#开发文档) · [接口参考](doc/README.md#接口参考)

## 构建

Linux 和 macOS 构建环境：Rust、Bun、Bash 3+。Windows 用户请看[Windows x64 源码安装](#windows-x64-源码安装)。

```bash
git clone https://github.com/youyoEulgo/margatroid.git
cd margatroid
./install.sh
"$HOME/.local/bin/margatroid"
```

### Windows x64 源码安装

在普通终端打开仓库根目录，运行 `install.cmd`。安装逻辑由 [Bun](https://bun.sh/) 执行，适用于 PowerShell 执行策略为 `Restricted` 的环境。源码构建还需要 Rust MSVC、Visual Studio C++ 工具链与 Windows SDK。内置 Wrapper 使用 Microsoft MXC ProcessContainer，请先核对[运行要求、诊断数据与验证方法](crates/margatroid/wrapper_resource/README.md#windows-沙箱验证)。

```powershell
.\install.cmd
& "$env:USERPROFILE\.margatroid\bin\margatroid.exe"
```

自定义 `MARGATROID_HOME` 时请指定本机绝对路径，使用安装完成时打印的路径启动。看到 `Webui` 地址后用浏览器打开。更新前先停止服务。

| 选项 | 用途 |
| --- | --- |
| `--skip-build` | 复用 `target\release` 下的四个程序及两个 Driver 的 `dist\index.html`，安装脚本仍需要 Bun |
| `--mxc-archive <文件>` | 使用本地 `mxc-sdk-1.3.0.tgz`。默认从官方包仓库下载，安装前校验归档和程序的 SHA-256 并探测主机支持 |
| `--update-resources` | 覆盖同名资源及其本地修改。升级旧版 Windows Wrapper 时用此选项成套更新脚本与策略 |
| `--help` | 查看用法 |

默认更新程序和两个 Driver 页面，保留现有的同名资源、模型配置和工作区数据。安装脚本不修改系统执行策略和 PATH。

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
