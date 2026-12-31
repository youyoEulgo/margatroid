# 伪代码格式

```text
板块使用一级标题，一行注明文件。只列出有内容的模块。
类型、函数使用二级标题；方法签名下写行为块。
method(arguments) -> ReturnType
    行为：
        执行逻辑
Resource写在lib板块；持有关系在文末使用树形图。
函数行为写在对应签名下，实施与验证记录写入 README。
```

# 板块定义

```text
# lib     src/main.rs  进程入口与退出码
# handler src/main.rs  主目录定位及应用运行
```

# lib

## 函数

私有：
```text
main()
    行为：
        调用run，报告错误并设置进程退出码。
```

# handler

## 函数

私有：
```text
Layout::resolve(exe, desktop) -> IoResult<Layout>
    行为：资源根与数据根均要求绝对路径。Windows 发行版按可执行文件位置和 APPDATA 定位，源码版默认共用用户目录下的 .margatroid。

initialize_home(resources: &Path, root: &Path) -> IoResult<()>
    行为：
        在数据根创建workspaces；仅在两根相同时补齐bin、agent-drivers、messages、wrappers、tools、skills
        对config.toml、models.toml分别以create_new创建；Unix使用0600权限，写入后sync_all
        config初值为server.bind=127.0.0.1:3939；models初值为models=[]
        已存在普通文件保留原始内容，由各领域加载器校验；路径为目录等类型时返回InvalidInput

configure_allocator()--仅用于 Linux GNU 主程序
    行为：
        环境包含 MALLOC_*、LD_PRELOAD 或 GLIBC_TUNABLES 中的 glibc.malloc.* 时，沿用环境设置。
        默认在单线程启动期调用 mallopt，设置 2 个 arena 和 256 KiB 的 mmap 阈值。

run() -> Result<(), Error>
    行为：
        Linux GNU先调用configure_allocator；其他平台保持系统分配器默认设置。
        在运行时和App线程创建前设置进程MARGATROID_HOME和MARGATROID_DATA；PATH保持启动环境。构造ApplicationOptions，分别传入资源根、数据根和current_exe
        initialize_home(resource_root, data_root)仅补齐缺失运行结构和最小配置
        app = compose::build_app(options)；启动和退出诊断直接走tracing，遵守配置级别与过滤
        创建信号监听运行时，安装listen_for_shutdown
        app.run_until(stopping.load)
        await compose::shutdown_app(&mut app)，持续推进ECS及真实清理
        清理返回 Axum 错误: 结束清理循环，保留错误
        清理返回其他错误: tracing 输出原错误，等待 10 ms 后继续监督
        清理完成: 结束信号监听，释放App；输出tracing关闭诊断，返回实际退出码

listen_for_shutdown(stopping: Arc<AtomicBool>, handle: RuntimeHandle) -> Result<JoinHandle<()>, IoError>
    行为：
        Unix 监听 SIGINT、SIGTERM；其他平台监听 Ctrl+C
        每次收到信号调用request_shutdown；监听保留至清理完成

request_shutdown(stopping: &AtomicBool, handle: &RuntimeHandle)
    行为：
        首次信号: stopping = true; handle.wake()
        重复信号: 输出清理仍在进行，继续等待清理


```

# 持有关系

```text
进程main
├── 信号监听任务与stopping标记
└── App
    ├── Sekaio Runtime/AsyncRuntime及具名事件调度
    ├── Margatroid AxumHandle（监听、退出及升级工作跟踪）
    ├── MargatroidConfig
    ├── WorkspaceDefinitions（路径和展示缓存）
    ├── ModelRoutes
    └── 各领域运行Entity
```
