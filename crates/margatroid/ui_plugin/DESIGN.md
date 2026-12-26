# 伪代码格式

```text
板块使用一级标题，一行注明文件；类型和函数使用二级标题。
仅列接口、字段和对应的直接行为。
持有关系在文末使用树形图。
```

# 板块格式

```text
# lib     src/lib.rs  UiPlugin、安装标记及静态资源嵌入
# handler src/lib.rs；../../../ui/margatroid/src/lib/workspaceUrl.ts；../../../ui/margatroid/src/stores/workbench.ts  静态响应、工作区URL及消息处理
# types   ../../../ui/margatroid/src/types/protocol.ts；../../../ui/margatroid/src/stores/workbench.ts  协议类型与流状态
```

# lib

## 类型

公开：
```text
UiPlugin：静态资源插件
    schedule: String--仅保存阶段名，System注册表保持原状
    new() -> Self
        行为：使用RuntimePlugin::UPDATE作为阶段名。
    with_schedule(mut self, schedule: impl Into<String>) -> Self
        行为：保存传入的阶段名并返回自身。
    router() -> axum::Router
        行为：提供根路径、显式/assets/{*path}静态资源路由及原静态资源fallback，handler直接返回原生Response，完成自有State装配后返回Router<()>。
            /assets是平台JS/CSS的保留前缀，优先于DTO文件路由/{workspace}/{*path}匹配；/ws由DTO精确路由处理，静态fallback只查内嵌资源。
    impl Plugin for UiPlugin
        build(self, app: &mut App)
            行为：World已有UiPluginInstalled时panic，否则插入安装标记，调用app.add_axum_routes(Self::router())。
    impl Default for UiPlugin
        default() -> Self
            行为：调用Self::new()。

UiPluginInstalled：公开安装标记，impl Resource
```

私有：
```text
UiAssets：RustEmbed资源，目录为../../../ui/margatroid/dist
    get(path: &str) -> Option<EmbeddedFile>
```

# handler

## 函数

私有，Rust：
```text
index_handler() -> Future<Output = Result<Response<Body>, StatusCode>>
    行为：调用asset_response("index.html")。
asset_handler(OriginalUri(uri): OriginalUri) -> Future<Output = Result<Response<Body>, StatusCode>>
    行为：取uri.path()去除开头的斜杠，将保留assets/前缀的路径传给asset_response。
asset_response(path: &str) -> Result<Response<Body>, StatusCode>
    行为：UiAssets::get返回None时响应404；命中时以资源字节构造200响应，按content_type设置Content-Type，构造失败返回500。
content_type(path: &str) -> &'static str
    行为：按最后一个点后的html、js、css、json、svg、ico、png、jpg、jpeg、webp、woff2、woff或ttf选择媒体类型，其余返回application/octet-stream。
```

前端，TypeScript实际接口：
```text
workspaceFileUrl(value:string,context:MarkdownResourceContext) -> string | undefined
    行为：context持Workspace完整地址、实际WebSocket endpoint及可选baseDir。缺少归属、绝对路径、协议URL、反斜杠或归一化后越过Workspace根时返回undefined。对根内相对路径逐段调用encodeURIComponent，将ws/wss映射到http/https，构造/{编码Workspace地址}/{相对文件}并保留query/fragment。
    行为：renderMarkdown直接用此URL渲染Markdown图片和文件，资源加载独立于工具调用和临时turn。独立http/data链接由渲染策略处理，Driver UI来源为agent.ui。

handleServerMessage(event: ServerMessage): void
    行为：按消息类型更新状态、历史、请求回执及流记录。

abortTurn(): Promise<unknown>
    行为：检查当前目标、可中止回合及连接；按请求id保存AbortGuard，冻结目标匹配且completed为false的流，发送agent.turn.abort。

sendMessage(content: string, images: UserImage[] = [], onStage?: (stage: 'injecting' | 'waking') => void): Promise<unknown>
    行为：检查内容、目标空闲状态和在途请求；向当前目标注入消息并唤醒，若相同文本与图片已注入且仍待唤醒则只重试唤醒。
```

# types

## 类型

前端：
```text
WorkspaceConfig：工作区配置--path: string、cache: WorkspaceDefinition
BackendState：状态快照--workspace_definitions: WorkspaceConfig[]、workspaces: WorkspaceInfo[]、agents: AgentState[]、histories: AgentHistory[]
StreamEntry：继承ConversationEntry--tag?: AgentTag | null、lastSequence: number、completed: boolean、frozen: boolean
```

# 持有关系

```text
AxumPlugin（Margatroid基础设施）
└── UiPlugin::build注册的原生Router
    └── 嵌入资源handler -> Response

浏览器Workbench
├── WebSocket连接
├── Workspace完整Address、只读路径及展示缓存
├── 运行实例与权威历史
└── StreamEntry（临时显示）
```
