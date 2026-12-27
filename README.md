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

### Windows x64 源码安装

在允许本地脚本的 PowerShell 终端，从仓库根目录运行 `install.ps1`。构建需要 Rust MSVC、Visual Studio C++ 工具链、Windows SDK 和 Bun。内置 Wrapper 使用 Microsoft MXC ProcessContainer，部署前请阅读[运行要求、诊断数据与验证方法](crates/margatroid/wrapper_resource/README.md#windows-沙箱验证)。

```powershell
.\install.ps1
& "$env:USERPROFILE\.margatroid\bin\margatroid.exe"
```

设置了 `MARGATROID_HOME` 时，使用安装完成时打印的启动路径。`-SkipBuild` 复用已有 release 程序和 Driver 页面。`-MxcArchive <本地文件>` 指定官方 `mxc-sdk-1.3.0.tgz`，默认从官方包仓库下载。更新前先停止服务，默认保留同名资源；升级旧版 Windows Wrapper 时用 `-UpdateResources` 同步脚本与策略，这会覆盖同名资源的本地修改。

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
