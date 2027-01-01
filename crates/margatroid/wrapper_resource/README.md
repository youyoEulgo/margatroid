# Wrapper Resource

包装器资源将 Shell 启动脚本登记为实体上的 alias，并维护当前选择。脚本决定是否启用沙箱隔离。
开发入口分为 [core](core/README.md) 的集合、选择与读取接口，以及 [plugin](plugin/README.md) 的异步导入。

## 核心对象与文件

| 对象 | 用途 |
| --- | --- |
| `Wrappers` | 保存 alias 到规范脚本路径的映射 |
| `SelectedWrapper` | 保存当前选中的可选 alias |
| `WrapperInput` | 一次读取的 Shell 源码和规范来源路径 |
| `WrapperReadLimits` | 脚本文件字节预算 |
| `WrapperObserverFactory` | 为 owner 提供列表和选择变化回调 |
| `ImportWrapper` | 导入请求与唯一回复协议 |

一个包装器目录可同时提供 Unix 的 `main.sh` 和 Windows 的 `main.cmd`。宿主只解析目标平台的入口，文件采用 UTF-8 源码，去除首尾空白后至少保留一个字符。
`Wrappers` 保存规范脚本路径，`SelectedWrapper` 保存 alias；导入和每次执行分别读取并核对脚本。
Unix 执行方使用 `/bin/sh main.sh <worker绝对路径> --margatroid-tool-worker`，脚本通过 `exec ... "$@"` 包装原始命令。
Windows 使用系统 `cmd.exe /d /v:off /s /c`，通过环境变量传递脚本与 worker 的绝对路径，脚本接收 worker 和 `--margatroid-tool-worker`。标准输出保留给协议。Windows 内置脚本使用应用 `bin` 下的 Microsoft MXC `wxc-exec.exe`，将同目录 `policy.windows.json` 模板渲染到任务临时目录，随后用 `--` 传递 Worker 路径和参数。脚本或沙箱不可用时启动失败，选中的包装器保持不变。
策略格式、辅助文件和后端选择属于资源。脚本可显式 `export PATH="${MARGATROID_HOME:?}/bin${PATH:+:$PATH}"` 使用私有依赖。
本次返回的 `WrapperInput` 用于入口验证；脚本按实际路径启动，文件编辑作用于后续读取和启动。

## Windows 沙箱验证

Windows x64 测试基线为 [Microsoft MXC 1.3.0](https://github.com/microsoft/mxc/releases/tag/v1.3.0)。使用[官方 SDK 包](https://registry.npmjs.org/@microsoft/mxc-sdk/-/mxc-sdk-1.3.0.tgz)时，核对归档 SHA-256 `870330d01db201fc87e3c131e40854238ad06eff2e39e7c0a5c4bba63ebc9402`，入口为 `package/bin/x64/wxc-exec.exe`，SHA-256 `99d697f3a29b16432ed6e53b339302acb554cf7750526a9815416e4311bc1bb5`。随附 `package/LICENSE.md` 保留 Microsoft 的 MIT 声明。发布时核对上游第三方组件声明和[必要诊断数据说明](https://github.com/microsoft/mxc/blob/v1.3.0/docs/telemetry.md)。

1. 在交互式 Windows 终端运行 `wxc-exec.exe --probe`，检查 `tier` 为 `base-container`，并核对目标系统的实际能力。SSH 非交互会话与桌面可能产生不同的 DLL 初始化结果。
2. 设置 `$env:MXC_EXE` 为待测程序的绝对路径，在项目根目录运行 `cargo test --locked -p margatroid --test bundled_drivers windows_mxc_wrapper_shell_smoke -- --ignored --nocapture`。该用例复制单个 CLI 到私有测试目录，验证 CMD、JSONL、PowerShell 嵌套 CMD 和实际读写边界。普通构建不依赖该二进制。
   测试对两种 Wrapper 分别报告工作目录外测试文件的存在性、内容读取，以及工作目录内读写和嵌套 CMD 的结果。`outside metadata hidden: FAIL` 表示能判断测试文件存在；`outside read denied: PASS` 表示未读到其内容。两项独立判定，任何一项不符合预期都使专项测试失败。
3. 在隔离应用目录的 `bin` 下放置已验证的 `wxc-exec.exe`，与两个 Wrapper 的 `main.cmd`、`policy.windows.json` 成套更新。用真实助手验证 `read_only`、`workspace_write`，再测试 `pwsh_exec`、`pwsh`、取消与进程清理。确认失败时保留隔离选择。

两种策略均指定 `processcontainer`，禁止主机回环和入站访问。`read_only` 关闭出站，`workspace_write` 允许出站且只给当前工作目录写入权限。只读路径列出 Worker、应用的 `bin` 和 `tools`、系统解释器以及常见开发工具位置。额外安装目录需要单独核对。工具版本查询成功只证明可启动，实际构建还需要工作目录内的缓存和相应工具链。MXC 的超时设为 0，任务超时和清理由宿主负责。

## 最小调用流程

1. 调用入口完成资源地址解析、资源种类和跨类别 alias 检查。
2. 装配运行时、`WrapperObserverFactory` 与 `WrapperImportConfig` 及 `wrapper_resource_system`。
3. 为存活 owner 发送 `ImportWrapper`，提供合法 alias、绝对路径、取消令牌和回复端。
4. plugin 直接调用 `AsyncRuntimeHandle::spawn` 提交校验任务。提交失败时回复 `WorkerFailed`；受理后由 blocking worker 调用 `read_wrapper`，完成后由 ECS 登记规范路径并回复。
5. 为 owner 装配 `SelectedWrapper`，通过 `wrapper_select` 选择已登记 alias。
6. 活动创建方按登记路径调用 `read_wrapper`，取得规范脚本入口。

同 alias 成功导入会替换路径。选择为 `None` 时清空当前选择，选择有效 alias 时检查集合条目。
集合和选择的实际变动经统一方法通知装配方提供的回调。

## 接口导航

- [core 使用说明](core/README.md)：读取例子、选择与观察接口。
- [plugin 使用说明](plugin/README.md)：安装前提、异步请求和完成语义。
- [读取与选择测试](core/tests/resources.rs)、[导入测试](plugin/tests/imports.rs)。
- [设计对应](DESIGN.md)：领域结构及函数行为。
