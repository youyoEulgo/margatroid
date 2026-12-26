# 伪代码格式

```text
板块使用一级标题，一行注明core与plugin文件，只为有内容的板块建立模块。
类型、函数使用二级标题，列出字段、签名及直接行为。
System区分请求事件、结果事件、任务提交与oneshot回复，使用Rust名称，空项为None。
逻辑写入对应函数或方法的行为；持有关系使用树形图。
```

# 设计范围

```text
prompt_resource_core：按清单路径同步读取有序消息资源，返回margatroid_message::MessageSequence。
    每次从文件重新读取清单及引用内容，路径仅供本次读取，消息保留资源内容。历史序号由存储层分配。任一步失败时整组只返回错误。
```

# 板块格式

```text
# lib         core/src/lib.rs、core/src/message.rs  公开导出及消息资源读取
# components  None
# events      None
# system      None
# handler     None
# types       None
# types pub   core/src/types.rs  读取预算
# error       core/src/error.rs  PromptResourceError
```

# lib

## 类型

```text
None
```

## 函数

公开，定义于core/src/message.rs，由core/src/lib.rs导出：
```text
read_message_resource(manifest: &Path, limits: &PromptReadLimits) -> Result<MessageSequence, PromptResourceError>
    取清单文件名，缺失报InvalidPath；以父目录（缺失或空时为当前目录）为根，Unix打开根目录句柄。
    read闭包调用open_relative、read_bytes；按manifest_bytes读取清单，utf8解码，解析为toml::Value。
    json_compatible检查后转serde_json::Value；根表仅含messages数组，至少一项，按原序逐表处理：
        type须为system、user、assistant或tool_call；出现sequence报InvalidDefinition；仅user和tool_call允许data。
        remaining初值为整组共享的content_bytes。每次引用文件按当前remaining读取。
        若有content，接受字符串或仅含字符串file的表；后者读取并以utf8文本替换。扣除文本字节，超出余额报TooLarge。
        若有data，逐项要求仅含字符串media_type、file；读取并扣除原始字节，以标准Base64编码的data替换file。
        serde_json::from_value::<AgentMessage>校验并加入序列，失败标明messages下标。清单解析和定义错误报InvalidDefinition。
    全部成功返回MessageSequence::new(messages)。
```

私有，定义于core/src/message.rs：
```text
json_compatible(value: &toml::Value) -> bool
    递归遍历表和数组，遇到日期时间、NaN或±Infinity返回false。
open_relative(root: &File（Unix）或&Path（其他平台）, path: &Path) -> Result<File, PromptResourceError>
    路径至少含一个分量，只接受Normal分量；反斜杠、冒号报InvalidPath。
    Unix逐级固定目录句柄，openat使用RDONLY、NOFOLLOW、NONBLOCK、CLOEXEC和NOCTTY；中间项要求目录，
        末项先用statat配合AtFlags::SYMLINK_NOFOLLOW检查普通文件。openat的LOOP、NOTDIR报InvalidPath。
    其他平台逐级检查symlink_metadata，只接受目录和普通文件，链接及其他类型报InvalidPath；规范化后复核普通文件和规范根目录边界，再打开。
read_bytes(file: File, path: &Path, limit: usize) -> Result<Vec<u8>, PromptResourceError>
    复核普通文件和元数据长度，最多读取上限饱和加一字节；元数据或实读长度超限报TooLarge。
utf8(bytes: Vec<u8>, path: &Path) -> Result<String, PromptResourceError>
    String::from_utf8失败报带路径的InvalidUtf8。
io_error(path: &Path, error: std::io::Error) -> PromptResourceError
    NotFound映射FileMissing，其余映射ReadFailed，携带错误文本和路径。
invalid_path(path: &Path) -> PromptResourceError：返回带路径的InvalidPath。
too_large(path: &Path) -> PromptResourceError：返回带路径的TooLarge。
```

# components

## 类型

None

# events

## 类型

None

# system

## 函数

None

# handler

## 函数

None

# types

## 类型

None

# types pub

## 类型

公开：
```text
PromptReadLimits：Clone + Copy + Debug + PartialEq + Eq + Default
    manifest_bytes: usize--默认1024 * 1024
    content_bytes: usize--默认8 * 1024 * 1024
```

# error

## 类型

公开：
```text
PromptResourceError：Clone + Debug + PartialEq + Eq
    kind: PromptResourceErrorKind
    path: Option<PathBuf>
    message: String
    new(kind: PromptResourceErrorKind, message: impl Into<String>) -> Self：path为None。
    with_path(mut self, path: impl Into<PathBuf>) -> Self：设置Some(path.into())并返回自身。
    impl Display：类别Debug文本、冒号空格、消息；有路径时追加空格及括号内的路径。
    impl std::error::Error
PromptResourceErrorKind：Clone + Copy + Debug + PartialEq + Eq
    InvalidPath | FileMissing | TooLarge | InvalidUtf8 | InvalidDefinition | ReadFailed
```

# 持有关系

```text
read_message_resource本次调用
├── 借用清单路径和PromptReadLimits
├── 根目录句柄（Unix）或路径（其他平台）
└── Vec<AgentMessage>（成功时交给MessageSequence::new）
```
