# 伪代码格式

```text
板块：一级标题，列出实际文件。
类型、函数：二级标题，区分公开与私有。
TypeName：中文名称，可见性类型--用途
    field: Type--字段说明
    method(...) -> ReturnType--行为及错误
属性：不写Rust Attribute。
持有关系：文末使用树形图。
```

# 板块格式

```text
# lib  src/lib.rs  通用消息值与不可变消息序列
```

# lib

```text
crate margatroid_message：纯数据，仅依赖标准库、serde、serde_json。
五个公开类型均支持Clone、Debug、PartialEq、Serialize、Deserialize。
结构体字段公开（Message除外）；消息对象和三个嵌套结构体拒绝未知字段。
```

## 类型

公开：

```text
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
    四个变体各自先声明以下三个字段，直接位于消息对象内：
        sequence: Option<u64>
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
    变体中Option缺省为None，None不输出；Vec缺省为空，空数组仍输出。
Message：不可变序列，元组结构体--直接按消息数组读写
    私有0: Arc<[Arc<AgentMessage>]>
    new(Vec<AgentMessage>) -> Self--逐条移入Arc，按原顺序收集成共享切片
    len(&self) -> usize--切片长度
    empty(&self) -> bool--切片是否为空
    items(&self) -> &[Arc<AgentMessage>]--借用切片
    concat(&self, other: &Self) -> Self--先本序列后other，克隆条目引用收集
    私有offset(&self, i: i64) -> i128--转i128，负数加长度，非负不变
    index(&self, i: i64) -> Option<Self>--offset转usize失败或越界返回None，否则克隆该引用组成单条序列
    slice(&self, start: Option<i64>, end: Option<i64>) -> Self
        起止缺省为0和长度，显式值按offset换算后截到[0,长度]。
        克隆[start,max(start,end))内的条目引用组成新序列。
    has_tool_calls(&self) -> bool--存在Assistant的tool_calls非空
    has_reasoning(&self) -> bool--存在Assistant的reasoning为Some且字符串非空
    has_data(&self) -> bool--存在User或ToolCall的data非空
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
Message
└── Arc<[Arc<AgentMessage>]>
    ├── System
    ├── User → Vec<Media>
    ├── Assistant → Vec<ToolCall>、Option<TokenUsage>
    └── ToolCall → Vec<Media>
```
