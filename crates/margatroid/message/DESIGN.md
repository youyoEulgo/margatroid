# 伪代码格式

```text
板块：一级标题，列出实际文件。
类型、函数：二级标题，区分公开与私有。
TypeName：中文名称，可见性类型--用途
    field: Type--字段说明
    method(...) -> ReturnType--行为及错误
属性：省略Rust Attribute。
持有关系：文末使用树形图。
```

# 板块格式

```text
# lib  src/lib.rs  通用消息值与只读消息序列
```

# lib

```text
crate margatroid_message：纯数据，仅依赖标准库、serde、serde_json。
消息值类型支持Clone、Debug、PartialEq、Serialize、Deserialize；泛型序列由条目类型决定可用的派生能力。
MessageSequence字段私有，其余结构体字段公开；消息对象和三个嵌套结构体遇到额外字段时报错。
```

## 类型

公开：

```text
PageSource<T>：Any + Send + Sync，宿主实现
    load(&self, indices: &[usize]) -> Result<Vec<T>,String>--按请求顺序读取
Entry<T>：Inline(T) | Stored(Arc<dyn PageSource<T>>, usize)--后者仅按源指针和偏移比较，调试只打印偏移
Budget(usize)：私有，Write::write扣减剩余字节，输出直接丢弃，flush直接成功
Media：媒体，结构体
    media_type: String
    data: String
ToolCall：调用请求，结构体
    id: String
    tool_name: String
    arguments: String
TokenUsage：单次用量，结构体
    input_tokens: u64
    output_tokens: u64
    cache_hit_tokens: Option<u64>--None输出null
AgentMessage：单条消息，枚举--对象以type区分变体
    validate_for_page(&self) -> Result<(), &'static str>--仅分页写入调用，反序列化和临时序列沿用原规则。
        Assistant须有正文（trim后长度大于零）或工具调用；stop_reason若有须为四个标准值，tool_calls原因须有调用。
        每条Assistant最多256个调用；用BTreeSet核对本条内id唯一，id及工具名经trim后长度均须大于零，原文长度上限分别为256、64字节，arguments须解析为JSON对象。
        ToolCall结果的关联id和工具名经trim后长度均须大于零。其他变体沿用类型约束。
    into_json(self) -> Result<Value,String>--先take出tag和extension，序列化其余字段，存在时将对象分别移入结果。
    has_data/has_tool_calls/has_reasoning(&self) -> bool--分别检查单条消息的媒体、调用、思考是否有内容。
    created_at_ms(&self) -> Option<u64>--读取当前变体的可选写页时间。
    四个变体各自先声明以下三个字段，直接位于消息对象内：
        created_at_ms: Option<u64>--Unix毫秒，缺省或null解码为None，序列化时省略None
        tag: Option<Map<String, Value>>--出现时调用object
        extension: Option<Map<String, Value>>--出现时调用object
    System (system)
        content: String
    User (user)
        content: String
        data: Vec<Media>
    Assistant (assistant)
        request_id: Option<String>
        reasoning: Option<String>
        content: Option<String>
        tool_calls: Vec<ToolCall>
        usage: Option<TokenUsage>
        stop_reason: Option<String>--出现时调用assistant_stop_reason
    ToolCall (tool_call)
        tool_call_id: String
        tool_name: String
        content: String
        data: Vec<Media>
        failed: bool
    变体中Option缺省为None，输出时省略None；Vec缺省为空，空数组仍输出。
MessageSequence<T = Arc<AgentMessage>>：只读序列，元组结构体--默认实例按消息数组读写
    私有0: Repr<T> = Values(Arc<[T]>) | Pointers(Arc<[Entry<T>]>)；仅Values允许序列化，反序列化只创建Values。
    deferred(source: Arc<dyn PageSource<T>>, len: usize) -> Self--空序列返回Values，否则逐项绑定源和索引
    entries(&self) -> impl Iterator<Item=Entry<T>>--内存值转Inline，引用保持源身份
    is_materialized(&self) -> bool--判断Values
    export_json(&self) -> Result<Value,String>--按批投影，Arc::unwrap_or_clone后into_json，结果为完整数组。
    try_any(&self, predicate: fn(&AgentMessage)->bool) -> Result<bool,String>--按批累计谓词结果，命中后继续检查后续读取与预算错误。
    try_map_loaded<U,E>(&self, project: impl FnMut(T)->Result<U,E>, load_error: impl Fn(String)->E) -> Result<Vec<U>,E>--T: Serialize+'static。Values整批计费；Inline单条计费。连续同源Stored按最多16条读取、检查返回数量，按投影前的JSON计费，续批补偿相邻方括号与逗号之差，合计64 MiB。逐条移入project并保序收集，仅在全部成功后交付结果。
    materialize(&self) -> Result<Self,String>--T: Serialize + 'static，连续同源批量load并检查条目数，用Budget累计各批序列化字节，超过64 MiB失败；正文仅随结果返回
    私有subsequence(&self, start: usize, end: usize) -> Self--按原表示复制范围
    from_items(Vec<T>) -> Self--T: Clone，移动有序条目到共享切片
    new(Vec<AgentMessage>) -> Self--仅默认实例，逐条移入Arc，按原顺序收集成共享切片
    len(&self) -> usize--切片长度
    empty(&self) -> bool--切片是否为空
    items(&self) -> &[T]--仅借用已物化切片，分页读取由调用方显式触发
    concat(&self, other: &Self) -> Self--先本序列后other，克隆条目引用收集
    私有offset(&self, i: i64) -> i128--转i128，负数加长度，零和正数取原值
    index(&self, i: i64) -> Option<Self>--offset转usize失败或越界返回None，否则克隆该引用组成单条序列
    slice(&self, start: Option<i64>, end: Option<i64>) -> Self
        起止缺省为0和长度，显式值按offset换算后截到[0,长度]。
        克隆[start,max(start,end))内的条目引用组成新序列。
    以下三个内容检查方法仅默认实例提供：
    has_tool_calls(&self) -> bool--存在Assistant的tool_calls长度大于零
    has_reasoning(&self) -> bool--存在Assistant的reasoning为Some且字符串长度大于零
    has_data(&self) -> bool--存在User或ToolCall的data长度大于零
```

## 函数

私有：

```text
object<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Map<String, Value>>, D::Error>
    反序列化JSON对象并包装Some，传播类型错误。
assistant_stop_reason<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error>
    反序列化字符串，传播类型错误。completed、tool_calls、length、content_filter返回Some，
    其他字符串报错invalid assistant stop reason。
```

# 持有关系

```text
MessageSequence<T>
├── Pointers → Arc<[Entry<T>]> → Inline(T) 或 Stored(共享源,索引)
└── Values → Arc<[T]>，默认T为Arc<AgentMessage>
    ├── System
    ├── User → Vec<Media>
    ├── Assistant → Vec<ToolCall>、Option<TokenUsage>
    └── ToolCall → Vec<Media>
```
