# shell-client

`shell-client` 为工具资源提供一次性 shell 执行和交互终端进程。
它继承调用方工作目录与环境，通过 stdin/stdout 交换 JSON Lines，诊断写入 stderr。
编译目标决定解释器，Lua 工具原样传入命令。内置 Assistant 读取 `margatroid.context.platform.family`，在 `[tools]` 之后只加载 `[platform_tools.<family>]`。

| 宿主 | 一次执行 | 交互终端 | 解释器 |
| --- | --- | --- | --- |
| Linux、macOS | [bash_exec](../../resources/tools/margatroid/bash-exec/dev/main.lua) | [bash](../../resources/tools/margatroid/bash/dev/main.lua) | Bash + PTY |
| Windows | [pwsh_exec](../../resources/tools/margatroid/pwsh-exec/dev/main.lua) | [pwsh](../../resources/tools/margatroid/pwsh/dev/main.lua) | PowerShell + ConPTY |

`pwsh` 是工具别名。Windows 的一次性命令和交互终端按同一顺序寻找解释器：

1. `%ProgramFiles%\PowerShell\7\pwsh.exe`。
2. `PATH` 中绝对目录内的 `pwsh.exe`。
3. `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`。

选定第一个可见的普通文件后只启动一次。可通过 `$PSVersionTable.PSVersion` 确认实际版本。

平台工具的默认值来自本机 Driver。启动时，Agent 将 `state.sqlite` 中的 `agent_config.patch` 合并到这些默认值上。首次打开 v11 库时，旧节点的 `setting.toml` 若存在，只用于计算差异，迁移后原文件保留但不再使用。跨平台迁移后，在 **Advanced → Configuration** 核对 `[tools]` 和 `[platform_tools.<family>]`，避免将 Bash 或 PowerShell 放在跨平台共用的 `[tools]` 中。

**仅导入可信的 `.mga` 包。** 包内的配置覆盖可能含凭据，也可能改变平台工具。内置 Assistant 启动时会自动执行 `initialization.custom`，其中的工具可能启动外部程序。

## 构建与协议入口

从 workspace 根目录构建：

```sh
cargo build --release -p shell-client
```

Unix 安装器将 `target/release/shell-client` 部署到 `$MARGATROID_HOME/bin/shell-client`。Windows 将对应的 `shell-client.exe` 放入应用的 `bin` 目录。

调用方建立进程管道，每次发送一个以换行结束的 UTF-8 JSON 对象，并逐行读取响应。
首个请求选择 `exec` 或 `terminal`；调用方保持 stdin 开启直至操作结束或主动关闭。

## 一次命令执行

向 stdin 写入一行：

```json
{"operation":"exec","command":"printf hello","max_output_bytes":65536,"pty":false}
```

Unix 的 `exec` 直接通过 `bash --noprofile --norc -c` 执行原始命令，继承工作目录与环境。
Windows 使用所选 PowerShell 的 `-NoLogo -NoProfile -NonInteractive -Command`，设置 UTF-8 输出和 `$ErrorActionPreference = 'Stop'`，末条原生命令失败时保留 `$LASTEXITCODE`。例如把 `command` 改为 `[Console]::Write('hello')`。
完成后返回一行结果并退出：

```json
{"type":"result","stdout":"hello","stderr":"","code":0,"exit_code":0,"signal":null,"truncated":false,"terminal":false}
```

stdout、stderr 各保留至多 `max_output_bytes` 个原始字节，超限部分继续排空，
结果标记 `truncated: true`。UTF-8 解码遇到编码错误时写入替换字符。
`pty: true` 在 Linux 和 macOS 使用 PTY，在 Windows 使用 ConPTY，合并输出至 stdout，并返回 `terminal: true`。
`code` 和 `exit_code` 在信号终止时为 `-1`，`signal` 返回 Unix 信号编号。

## 一次交互终端

发送初始请求，收到 `ready` 后发送输入，以下为 Bash 示例：

```jsonl
{"operation":"terminal","max_output_bytes":65536}
{"operation":"write","text":"printf hello; exit\r"}
```

Windows 的 ConPTY 为 24 行 × 80 列，使用 `-NoLogo -NoProfile -NoExit` 启动所选解释器，例如写入 `Write-Output hello; exit\r`。输入中的 LF、CRLF 归一为 CR。

Linux 与 macOS 终端以 24 行 × 80 列的 PTY 启动 `bash --noprofile --norc -i +H`，采用字面输入模式并设置 `TERM=xterm-256color`。macOS 设置 `BASH_SILENCE_DEPRECATION_WARNING=1`，保持程序化终端输出。
输出帧为 `{"type":"output","text":"…","replace":false}`；调用方在 `replace: true`
时替换完整转录，其余情况追加 text。Unix 下 `write.text` 原样写入，调用方自行提供回车字符。
结束帧为 `{"type":"exit","eof":true,"exit_code":0}`，信号终止时 `exit_code` 为 null。

`TerminalOutput` 用 VT100 解析器维护文本历史与当前屏幕，备用屏按物理行导出。
Unix 每次读取 PTY 数据时同步实际行列数，尺寸改变后的首个输出使用完整替换。
单元格滚屏容量随实际行数设为两倍；文本历史与屏幕受 `max_output_bytes` 约束，
超过预算返回 error。直接 shell 退出后排出当时 PTY 缓冲区已有的尾部字节，再发送 exit。

## 关闭与错误处理

后续输入 `{"operation":"close"}`、stdin EOF，或 Unix 的 SIGTERM、SIGINT、SIGHUP，
触发进程清理。Unix 使用进程组，Windows 的 ConPTY 会话使用嵌套的 Job Object，外层宿主 Job 负责整个工具进程树。

`exec` 在直接子进程退出、输出管道排空后完成。
错误通过 `{"type":"error","message":"…"}` 返回，进程以错误状态码退出。
交互终端支持 Linux、macOS 和提供 ConPTY 的 Windows。

## 源码与测试导航

- [main.rs](src/main.rs)：`Request` 输入类型、exec、管道捕获、进程组清理与唯一 stdout writer。
- [pty.rs](src/pty.rs)：Linux/macOS PTY建立、并发读写、实际尺寸读取、尾部排空与终端退出。
- [windows.rs](src/windows.rs)：Windows ConPTY、管道与嵌套 Job 的生命周期管理。
- [output.rs](src/output.rs)：`TerminalOutput` 的 VT100 转录、追加/替换决策、尺寸与预算，以及对应单元测试。
- [protocol.rs](tests/protocol.rs)：真实管道执行、Bash 与 PowerShell、截断、PTY、交互输出和进程清理。

运行 `cargo test -p shell-client`。在目标系统运行对应解释器与终端的集成测试。
