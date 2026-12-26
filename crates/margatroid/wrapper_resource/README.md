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

一个包装器目录可同时提供 Unix 的 `main.sh` 和 Windows 的 `main.ps1`。宿主只解析目标平台的入口，文件采用 UTF-8 源码，去除首尾空白后至少保留一个字符。
`Wrappers` 保存规范脚本路径，`SelectedWrapper` 保存 alias；导入和每次执行分别读取并核对脚本。
Unix 执行方使用 `/bin/sh main.sh <worker绝对路径> --margatroid-tool-worker`，脚本通过 `exec ... "$@"` 包装原始命令。
Windows 使用系统 Windows PowerShell 的 `-NoLogo -NoProfile -NonInteractive -File`，依次传递脚本、worker 绝对路径和 `--margatroid-tool-worker`。脚本继承系统执行策略，标准输出保留给协议。内置脚本要求应用 `bin` 下的 Landstrip 0.22.5，按工作区读写权限生成任务私有的 Windows 策略。脚本或沙箱不可用时启动失败，选中的包装器保持不变。
策略格式、辅助文件和后端选择属于资源。脚本可显式 `export PATH="${MARGATROID_HOME:?}/bin${PATH:+:$PATH}"` 使用私有依赖。
本次返回的 `WrapperInput` 用于入口验证；脚本按实际路径启动，文件编辑作用于后续读取和启动。

## 最小调用流程

1. 调用入口完成资源地址解析、资源种类和跨类别 alias 检查。
2. 装配运行时、`WrapperObserverFactory` 与 `WrapperResourcePlugin`。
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
