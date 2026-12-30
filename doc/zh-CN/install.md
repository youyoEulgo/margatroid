# 安装 Margatroid

[English](../install.md) · 简体中文

## Windows 安装包

如果你已有 `Margatroid-<版本>-windows-x64-setup.exe`，运行安装程序，选择安装位置。安装完成后，从开始菜单打开 **Margatroid**。桌面端会启动本机服务并打开工作台。

安装包适用于 Windows x64，需要 [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)。使用内置沙箱前，请查看 [Windows 沙箱要求](../../crates/margatroid/wrapper_resource/README.md#windows-沙箱验证)。

没有安装包？可以按下面的步骤从源码安装。

## Linux 安装包

DEB、RPM 和 Arch `.pkg.tar.zst` 均包含桌面端、服务端、工具、资源及 Landstrip。安装后从应用菜单或 `margatroid-desktop` 启动桌面端。只用服务端时运行 `/usr/bin/margatroid`，它直接执行 `/opt/margatroid/bin/margatroid-server`。桌面端可复用已运行的服务；需要自行启动时使用包内服务端，不从 PATH 查找。

## 从源码安装

先安装 [Git](https://git-scm.com/downloads)、[Rust](https://rustup.rs/) 和 [Bun](https://bun.sh/)，然后在终端下载源码：

```sh
git clone https://github.com/youyoEulgo/margatroid.git
cd margatroid
```

### Windows x64

使用 MSVC 版 Rust。安装 Visual Studio Build Tools 时，勾选“使用 C++ 的桌面开发”，确保包含 Windows SDK。

要使用桌面端，在 PowerShell 中运行：

```powershell
.\install.cmd --desktop
& "$env:USERPROFILE\.margatroid\bin\margatroid-desktop.exe"
```

如果只想在浏览器里使用，改用下面两条命令：

```powershell
.\install.cmd
& "$env:USERPROFILE\.margatroid\bin\margatroid.exe"
```

### Linux 和 macOS

使用 Bash 3 或更高版本，在仓库根目录运行：

```bash
./install.sh
~/.margatroid/bin/margatroid
```

脚本默认只安装到 `~/.margatroid/`，不修改 PATH。若希望直接运行源码版，可自行在 Shell 配置中加入：

```bash
export PATH="${MARGATROID_HOME:-$HOME/.margatroid}/bin:$PATH"
```

用 `type -a margatroid` 确认命令优先级。旧版 `~/.local/bin/margatroid` 不会被自动删除或更新；与系统包并存时可用绝对路径区分。

## 打开工作台

使用浏览器时，保持服务所在的终端打开，访问终端里 `Webui` 后面的地址。默认是 [http://127.0.0.1:3939](http://127.0.0.1:3939)。桌面端会直接打开工作台。

左上角显示 **Connected** 就说明已连上服务。接下来可以[添加模型并开始对话](01-first-assistant.md#4-添加模型)。

## 更新

**使用 Windows 安装包**：从系统托盘退出 Margatroid，运行新版安装程序，保留原安装目录。升级会替换同名的内置资源，不会删除工作区或模型配置。

**从源码安装**：拉取新代码后，在仓库根目录重新运行安装脚本，再重启服务。默认更新程序和两个助手页面，保留你修改过的同名资源。要一起更新内置工具、助手和沙箱配置，使用以下命令：

- Windows 桌面端：`.\install.cmd --desktop --update-resources`
- Windows 服务端：`.\install.cmd --update-resources`
- Linux 和 macOS：`./install.sh --update-resources`

**`--update-resources` 会覆盖同名资源的本地修改。** 其他选项见 `.\install.cmd --help` 或 `./install.sh --help`。

## 配置和对话存在哪里？

首次启动时，Margatroid 在数据目录中创建 `config.toml`、`models.toml` 和 `workspaces/`。它们分别保存服务配置、模型配置和各工作区的助手数据。你的项目文件仍在原来的目录里。

| 安装方式 | 默认数据目录 | 默认资源目录 |
| --- | --- | --- |
| Windows 安装包 | `%APPDATA%\Margatroid` | 安装时选择的目录 |
| Linux 安装包 | `$XDG_DATA_HOME/margatroid`（默认 `~/.local/share/margatroid`） | `/opt/margatroid` |
| 从源码安装 | `~/.margatroid` | `~/.margatroid` |

如需自定义路径，启动前将 `MARGATROID_DATA` 设为数据目录，`MARGATROID_HOME` 设为资源目录。两者都要用绝对路径。从源码安装时，如果只设置了 `MARGATROID_HOME`，数据也会写到该目录。

安装包不会自动迁移源码版的数据。如果同时运行两套服务，请使用不同的数据目录和[监听端口](03-server.md#2-换一个端口)。
