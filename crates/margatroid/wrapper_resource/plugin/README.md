# wrapper_resource_plugin

本 crate 异步校验 `ImportWrapper` 指定的Shell启动脚本，并向 owner 的 `Wrappers` 发布规范路径。
调用入口负责地址解析、资源种类检查及跨类别 alias 协调。

`wrapper_resource_system` 声明 `ImportWrapper` 和私有 `ImportResult`，校验完成后由结果事件独立触发处理。

## 主要对象

| 对象 | 用途 |
| --- | --- |
| `WrapperResourcePlugin` | 公开插件入口，配置 schedule 与脚本读取预算 |
| `ImportWrapper` | core 提供的导入事件和唯一回复协议 |
| `WrapperReadLimits` | `with_limits` 接受的脚本字节预算 |
| `WrapperObserverFactory` | 装配方提供的 owner 列表和选择变化回调工厂 |
| `ImportWrapperReply` | 共享 oneshot sender，发送 `Result<(), WrapperResourceError>` |
| `Wrappers` | 成功导入后可查询的 alias 与规范路径集合 |

## 最小导入流程

[导入测试](tests/imports.rs) 的 `app`、`import_request`、`finish` 展示真实异步流程：

1. 创建 `App`，插入 `WrapperObserverFactory`，依次安装 `RuntimePlugin`、`AsyncRuntimePlugin`。
2. 安装 `WrapperResourcePlugin`，创建 owner，准备绝对脚本路径和 alias。
3. 创建 oneshot channel，包装 sender 为 `Arc<Mutex<Option<_>>>`，构造 `ImportWrapper`。
4. 调用 `world.emit_event(request)`，持续驱动 App 并接收最终结果。
5. 成功后通过 owner 的 `Wrappers` 或 `wrapper_path` 取得登记路径。

`new` / `default` 使用 `RuntimePlugin::UPDATE`，`with_schedule` 选择已存在的循环 schedule，
`with_limits` 设置脚本预算。插件安装检查运行时、唯一安装和 schedule，配置错误触发断言。
发布时创建 `Wrappers` 需要 `WrapperObserverFactory` Resource；装配方在处理请求前提供它。

## 校验与完成语义

导入 alias 首字符为 ASCII 字母或下划线，后续支持 ASCII 字母、数字、下划线和短横线。
入口采用绝对路径，父目录跳转返回 `InvalidPath`。脚本采用 UTF-8 编码，去除首尾空白后至少保留一个字符。
读取预算及错误分类见 [core 文档](../core/README.md)。

Handler 认领回复端后提交异步服务，blocking worker 规范化路径并调用 `read_wrapper`。
服务等待 worker 完成，ECS 结果入口再次检查完整 Entity 与取消状态。
成功时取得 owner 的通用列表回调，创建所需集合，再插入单个 alias 并回复。
同 alias 成功导入会替换路径；失败保留原有条目。集合保存规范路径，脚本正文属于本次校验材料。
选择与后续活动读取使用 core 的独立接口。

Handler 从 World 取得 `AsyncRuntimeHandle` 和 `event_sender()`，直接 `spawn` 监督 Future。
句柄缺失、运行时提交失败或提交 panic 时，Handler 在当前 tick 通过原 oneshot 回复带原路径的 `WorkerFailed`。

监督 Future 等待 `tokio::spawn(validate_import(...))` 完成，通过私有 `ImportResult` 事件交回结果。
校验任务和结果事件副本共享 `Arc<ImportContext>`。校验任务的 `JoinError` 映射为 `Runtime`，由 `ImportContext::drop` 负责唯一回复。
若任务异常退出或结果在发布前被丢弃，最后一个上下文释放时向仍持有的回复端发送 `WorkerFailed`。

## 接口参考

- [公开插件及安装检查](src/lib.rs)。
- [Handler](src/handler.rs)：worker、工厂绑定、发布、取消与回复守卫。
- [System](src/system.rs)、[内部类型](src/types.rs)：事件路由与异步结果。
- [真实异步导入测试](tests/imports.rs)：路径替换、失败保留、预算和 Entity generation。
- [领域设计](../DESIGN.md)。
