Margatroid领域实现契约；网络由领域原生handler处理，mecs仅提供通用运行设施。

# 伪代码格式

```text
板块使用一级标题，每行注明文件，仅列出实际模块。
类型、函数使用二级标题，列出字段、签名及直接行为。
Resource写在lib板块；持有关系在文末使用树形图。
行为写在对应接口下，进度、计划及验证记录写入README。
```

# 板块格式

```text
# lib         core/src/lib.rs；plugin/src/lib.rs  MargatroidConfig；ConfigPlugin
# handler     plugin/src/handler.rs  文件读取与解析
# types pub   core/src/types.rs  入口、日志和出站配置
# error       core/src/error.rs  ConfigError
```

# lib

## 类型

公开，定义于config_core：
```text
MargatroidConfig：全局配置，公开Resource
    server_bind: SocketAddr
    ingress: IngressPolicy
    log_level: LogLevel
    log_filter: Option<String>
    tools: FileToolConfig
    new(server_bind:SocketAddr,log_level:LogLevel,log_filter:Option<String>) -> Result<Self,ConfigError>
        行为：可选日志filter须含有效字符；初始化默认入口及工具配置。配置范围限于服务器入口、日志及工具预算。
    with_tools(tools: FileToolConfig) -> Result<Self, ConfigError>
    tools(&self) -> &FileToolConfig
    impl Resource for MargatroidConfig
```

公开，定义于config_plugin：
```text
ConfigPlugin：全局配置安装插件
    config: MargatroidConfig
    open(path: &Path) -> Result<Self, ConfigError>
        行为：安装前同步读取并校验config.toml，失败返回错误。
    config(&self) -> &MargatroidConfig
        行为：借用已加载配置，供应用装配监听与日志设施。
    impl Plugin for ConfigPlugin
        build(self, app: &mut App)
            行为：仅将config插入World，重复安装触发panic；System与事件注册表保持原状。
```

# handler

## 函数

私有：
```text
read_config(path: &Path) -> Result<MargatroidConfig, ConfigError>
    行为：
        在64 KiB预算内读取UTF-8 TOML；额外字段返回DecodeFailed；校验监听地址、入口策略、日志和工具预算。
        解析server、log及可选tools；outbound属于额外字段。入口接受localhost/all、对应地址别名或IP/CIDR数组。
        tools省略项保留None，自有配置类型校验正整数，compose补齐工具默认值并校验运行时约束；旧tools.limits及memory/cache返回DecodeFailed。
        只产出config_core自有数据；服务器握手由DTO在自己的/ws handler调用IngressPolicy::evaluate处理。
```

# types pub

## 类型

公开：
```text
FileToolConfig：可持久化工具预算覆盖，serde遇到额外字段时报错
    lua_vm_memory_limit: Option<usize>--单工具Lua VM分配器上限
    task_output_buffer_window: Option<usize>--每任务宿主输出窗口，自动滚出旧内容
    两字段配置使用容量字符串，内部保存换算后字节数；缺省None
    validate(&self) -> Result<(), ConfigError>
        行为：任一字段显式为零时报告对应tools字段路径。校验只使用配置值，默认值由工具领域提供。Lua限额仅约束工具VM分配器，输出窗口仅约束宿主缓存；Rust、外部进程、返回结果容量及工具timeout沿用各自规则。

capacity::parse(text: &str) -> Result<usize, String>
    行为：
        解析正整数容量字符串，K/M/G/T兼容大小写，按1024进制换算
        接受B及KiB等后缀，省略后缀时按字节处理
        零、负数、小数、单位错误与溢出均返回具体错误

capacity::format(bytes: usize) -> String
    行为：
        选择可精确表达的最大T/G/M/K单位，否则输出B
        序列化配置时保留可读容量字符串

IngressPolicy：入口策略，公开枚举
    Localhost
    Any
    Addresses(Vec<CidrBlock>)
    evaluate(&self, request: &IngressRequest) -> Result<(), String>
        行为：检查request.peer；省略Origin时仅检查对端，提供Origin时核对Host同源，null或authority格式错误时返回错误。
        行为：DTO握手handler直接传入自有owned数据，Axum及服务器trait留在网络层。

IngressRequest：入口检查输入，公开结构体
    peer: SocketAddr--真实对端地址
    origin: Option<String>--owned Origin值
    host: Option<String>--owned Host值
    行为：DTO从原生Request与HeaderMap提取数据，结构体仅持有自有值。

CidrBlock：网络地址段
    network: IpAddr
    prefix: u8
    contains(&self, address: IpAddr) -> bool
        行为：同地址族按前缀匹配。

LogLevel：日志级别，公开枚举
    Off | Error | Warn | Info | Debug | Trace
```

# error

## 类型

公开：
```text
ConfigError：配置错误，公开枚举
    ReadFailed(PathBuf) | TooLarge | DecodeFailed | InvalidBind
    InvalidIngress | InvalidLogLevel | InvalidLogFilter
    InvalidToolLimit { field: &'static str, reason: String }
    impl Display + std::error::Error
```

# 持有关系

```text
ConfigPlugin（安装前）
└── MargatroidConfig

World（安装后）
└── MargatroidConfig: Resource
    ├── 监听与入口策略
    ├── 日志过滤配置
    └── 工具预算覆盖
```
