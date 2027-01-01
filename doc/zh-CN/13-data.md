# 第十三章：消息存储与写时重定向（RoW）

[English](../13-data.md) · 简体中文

在[第七章](07-memory.md)，我们给一段对话拍了快照。后来即使改了其中一句话，恢复快照时，原来的那句话也会回来。

如果对话里还有几百张图片，每拍一次快照，磁盘上就要多存几百张图片吗？

在 Margatroid 里，这些图片和消息正文都保存在同一个地方。快照保存的是另一份数据：**当时每个 Block 引用了哪些消息，以及这些消息按什么顺序排列。**

把「你好」改成「早上好」时，Margatroid 会把「早上好」写到新的位置，再让当前对话指向它。快照仍然指向「你好」。

**写时重定向（Redirect-on-Write，RoW）**：把修改后的内容写到新位置，再更新指向它的引用。Margatroid 以一条消息为单位进行重定向。

## 一条消息是怎样存下来的？

用[第十一章](11-lua-driver.md)的计数器举例。下文从一个空的测试节点开始，页号从 1 排起。你发了一句「你好」，计数器回答「这是你发来的第 1 条消息。」Lua 用下面两行代码把这次问答写进 `recent`：

```lua
local pair = msg:user(input.content) + reply
agent:run(exc.block:append("recent", pair))
```

从 Lua 看，这是一次追加。从存储层看，这里写了两样东西。

第一步，把 `input` 和 `reply` 分别保存为一条**消息页**。每页有自己的编号 `page_id`，同一个 Agent 的消息页放在一起，称为**页池**。

第二步，把这两个页号按顺序追加到 `recent` 的**索引**里。索引记录每个位置指向哪一页。

再发一句「再试一次」，就有了下面这四页。为了方便对照，图里只列出消息类型和正文。

```text
页池
页号    类型          正文
  1     user          你好
  2     assistant     这是你发来的第 1 条消息。
  3     user          再试一次
  4     assistant     这是你发来的第 2 条消息。

recent 的索引
下标      0   1   2   3
页号      1   2   3   4
```

这里有两套编号。**下标用来找位置，页号用来找内容。** 比如 `recent[0]` 先取索引里的第一项，得到页号 1，再从页池读出「你好」。

**消息页和 SQLite 数据页各有自己的粒度。** Margatroid 把一条消息记作一页，SQLite 则按固定大小分配磁盘页。一条带图片的消息可以占用多个 SQLite 数据页。

## 两个 Block 可以共用一条消息

假设我们想把第一轮问答摘出来，单独放进名为 `excerpt` 的 Block。在 `listen()` 里，紧接着刚才的 `block:append` 加上下面这段代码，沿用第十一章的 `checked` 函数：

```lua
if count == 2 then
    local block = exc.block
    agent:run(block:create("excerpt"))
    local expr = msg:expression("recent[0:2]")
    local first_pair = agent:run(exc.message:eval(expr))
    agent:run(block:set("excerpt", first_pair))
end
```

现在 `recent` 有四条消息，`excerpt` 有两条。猜猜页池里有几页？

```text
recent     [1, 2, 3, 4]
excerpt    [1, 2]

页池        1  2  3  4
```

仍然是四页。`first_pair` 保留着原来的页引用。把它交给 `block:set` 时，存储层直接把页号 1 和 2 写入 `excerpt` 的索引。

这也是[第十章](10-message-expressions.md)里 `history` 和 `compact_saved` 可以同时保留同一段原文的原因。压缩时，Driver 把原文留给聊天界面，再选出其中一段供下一次推理使用。两边的消息顺序各自由自己的索引决定。

### 两次发送「你好」也会共用一页吗？

如果你在聊天框里连续发两次「你好」，这两次输入各自生成一条新消息。即使文字一样，它们也会分配各自的页号。

区别在于写入时交给存储层的是什么：

- `block:set("excerpt", first_pair)` 传入从同一页池读出的序列，可以沿用页号。
- `msg:user(text)` 根据正文构造新消息。即使文字来自同一个消息页，重新构造后再写入也会保存新页。

因此，给已有消息排序、截取一段对话、把工具请求和结果拼成一组时，可以直接操作消息序列。需要改写正文时，再把相应消息转成 Lua 表处理。

## 修改第一句话时，哪个位置发生了变化？

在第二轮问答结束后，给当前 Agent 拍一份名为 `two` 的快照。此时 `recent` 和 `excerpt` 都以「你好」开头。

```text
                    recent          excerpt
当前对话            [1, 2, 3, 4]    [1, 2]
快照 two            [1, 2, 3, 4]    [1, 2]
```

现在通过 [agent.block.edit](reference-websocket.md#agentblockedit) 把当前 `recent` 里的第一句改成「早上好」。如果直接改写第 1 页，四处引用都会读到「早上好」，连修改之前拍下的快照也会跟着变。

Margatroid 把消息页设计成**写入后只读**。这次编辑分两步完成：

1. 在页池末尾写入第 5 页，保存新的 `user` 消息「早上好」。
2. 把当前 `recent` 下标 0 对应的页号从 1 改成 5。

```text
                    recent          excerpt
当前对话            [5, 2, 3, 4]    [1, 2]
快照 two            [1, 2, 3, 4]    [1, 2]

第 1 页    user    你好
第 5 页    user    早上好
```

再读 `recent[0]`，得到「早上好」。读 `excerpt[0]`，得到「你好」。同样是下标 0，两个 Block 现在指向了各自的版本。

这时还有一个有意思的现象：第 5 页是最后写入的消息，打开对话时，它却排在第一条。**对话顺序由 Block 索引决定。** 如果按 `page_id` 或写入时间排序，「早上好」就会跑到第二轮问答后面。

### 这和写时复制有什么区别？

写时复制（Copy-on-Write，CoW）和写时重定向都能让多个版本共享已有数据。区别可以从这次编辑里看出来。

一种常见的 CoW 做法是，修改共享数据前，先为写入方复制一份，再修改副本。Margatroid 的编辑接口接收的是整条替换消息，它直接把新版本追加到页池，再改索引。即使第 1 页只有一处引用，编辑也沿用这套流程。

所以这里用 RoW 描述**消息正文的写入方式**。至于快照本身，创建时就会复制一份完整的索引库。快照越多，索引副本也越多。

## 为什么删掉消息后，磁盘空间还在？

接着上面的例子，再次读取 `recent`，用最新版本调用 `agent.block.edit`，传入 `index: 0` 和 `messages: []` 删除「早上好」。存储层从当前索引里移除指向第 5 页的那一项。

```text
                    recent          excerpt
当前对话            [2, 3, 4]       [1, 2]
快照 two            [1, 2, 3, 4]    [1, 2]

页池                1  2  3  4  5
```

第 1 页还有 `excerpt` 和快照在用。第 5 页的引用数已经降到零，当前实现仍然保留这一页。此时按 `recent[0]` 读取，原来排在第二位的助手回复就成了第一条。

这也是编辑历史时值得留意的地方。`agent.block.edit` 操作的是指定位置的一条消息，删除问题后，对应的回答仍留在原来的 Block 里。整理一轮带工具调用的对话时，还要一起核对请求和工具结果的配对关系。

**清空对话、压缩记忆和释放磁盘空间是三件事。** 清空会移除索引项；压缩会缩短后续推理使用的上下文，并写入摘要和快照；已经写入页池的正文和媒体仍占用磁盘空间。

## 恢复快照时，当前对话去了哪里？

页池里仍然有第 1 页到第 4 页。要回到拍下 `two` 的时刻，只要把当时的索引重新用起来。

Margatroid 先把恢复前的当前索引改名归档，再把 `two` 的索引复制为新的当前索引。假设 `two` 是第一份快照，恢复后可以看到三份索引：

```text
文件                  recent          excerpt
@.sqlite              [1, 2, 3, 4]    [1, 2]    当前对话
two.sqlite            [1, 2, 3, 4]    [1, 2]    当初保存的快照
snapshot_2.sqlite     [2, 3, 4]       [1, 2]    恢复前自动归档的对话
```

`@.sqlite` 代表当前时间线。恢复 `two` 时，原来的 `@.sqlite` 改名为 `snapshot_2.sqlite`，`two.sqlite` 的副本成为新的 `@.sqlite`。

这就解释了第七章里的现象：每次恢复之后，快照列表里又多了一项。想回到恢复前的对话，选那一项就可以了。

快照的范围是**同一个 Agent 的全部 Block**。恢复后，`recent` 的末项指向第 4 页，页池里却已经有了 5 页。我们在这个节点上又发了一句话，页池给它分配的编号是 6。

```text
当前的 recent    [1, 2, 3, 4, 6, 7]
快照 two         [1, 2, 3, 4]
```

第 6 页是新输入，第 7 页是计数器的回复。第 5 页「早上好」仍留在页池里。

## 在磁盘上核对页号

下面以刚恢复 `two`、准备发送下一条消息的时刻为例。这是普通节点 `/project/counter` 在默认应用目录下的存储位置：

```text
~/.margatroid/workspaces/project/agents/normal/counter/
├── state.sqlite
└── snapshots/
    ├── @.sqlite
    ├── two.sqlite
    └── snapshot_2.sqlite
```

`state.sqlite` 的 `pages` 表保存消息页，`block_snapshots` 表登记快照。`snapshots/` 下面的每个文件都是一份索引库，里面有一张 `blocks` 表，记录 Block 名称和对应的表号 `inode`。

从 v12 起，`state.sqlite` 的 `agent_config.patch` 保存 Agent 的 JSON 合并补丁。每次打开 Agent 时，Margatroid 将补丁应用到 Driver 当前的默认配置上。对象按字段递归合并，数组和标量整体替换，`null` 屏蔽对应字段。恢复 Block 快照不会改变配置覆盖。

`state.sqlite` 的 `PRAGMA user_version` 是 Agent 数据库版本，当前为 v12。不要手动修改版本号。版本不匹配时，宿主拒绝启动，侧栏显示警告。对于可升级的普通 Agent，点启动后选择“升级并启动”，或在停止状态下从“…”选择“升级数据库”，只升级不启动。宿主在工作区的 `backups/` 下保留升级前的管理库、快照和旧配置（如有），在副本上迁移并校验后才替换管理库。备份可能包含凭据，请妥善保护；删除工作区时其中的备份也会删除。数据库比宿主新时请更新宿主，不支持降级。

显式升级 v11 数据库时，如果节点目录里有旧的 `setting.toml`，Margatroid 会将它与 Driver 默认配置比较，只保存字段差异。原文件保留在磁盘上，迁移后不再使用。符合条件的旧工作区介绍会转成 `initialization.custom` 中的 `agent_introduce` 初始化项。其他旧键保存在配置的 `[legacy_agent_data]` 表中，每个值都是原 JSON 文本字符串，数字和 `null` 也不例外。

想亲自查看时，等服务退出后复制整个节点目录，在副本里执行下面的只读查询。以下表名对应当前存储版本，页号和表号以自己的查询结果为准。

先查当前索引里有哪些 Block：

```bash
sqlite3 -readonly snapshots/@.sqlite 'SELECT name, inode FROM blocks ORDER BY inode;'
```

如果 `recent` 对应的 `inode` 是 3，它的索引表就是 `block_3`。按 `position` 排列索引项，比较当前对话和恢复前的对话：

```bash
sqlite3 -readonly snapshots/@.sqlite 'SELECT page_id FROM block_3 ORDER BY position;'
sqlite3 -readonly snapshots/snapshot_2.sqlite 'SELECT page_id FROM block_3 ORDER BY position;'
```

`position` 是数据库里的排序键。删除一项后，排序键之间可能留下空位。消息表达式的下标按查询结果从 0 重新计数。

再看页池里保存的两个版本：

```bash
sqlite3 -readonly state.sqlite 'SELECT page_id, content FROM pages WHERE page_id IN (1, 5);'
```

```text
1|你好
5|早上好
```

同一个页号只在它所属的页池里有意义。备份时，`two.sqlite` 需要和对应的 `state.sqlite` 一起保存。要保留整个应用的工作区登记、节点设置和 Driver 资源，等服务完整退出后复制整个 `MARGATROID_HOME`，项目文件按各自的项目路径另行备份。

## 写 Driver 时，怎样利用这套机制？

- **复用原文**：把 表达式求值得到的序列直接交给 `block:append` 或 `block:set`。同一页池的引用可以跨 Block 复用。
- **编辑一条消息**：用 `agent.block.read` 取得完整数组和 `revision`，再把同次读取的下标和版本交给 `agent.block.edit`。版本冲突时重新读取，核对要改的那一行。
- **估算编辑成本**：单条替换只新增一条消息页，但服务端会先读取整个 Block 来核对版本。对话越长，版本校验读取的内容越多。
- **处理写入错误**：消息页和索引分别提交。页池写入成功后，索引提交仍可能失败。遇到 `CommitUnknown`，先重读目标 Block，确认对话里已经有哪些消息，再决定是否重试。

如果想沿着源码继续读，可以从 [Execution 怎样复用页引用](../../crates/margatroid/execution/plugin/src/data.rs) 开始，再看 [单条编辑](../../crates/margatroid/storage/core/src/blocks.rs)、[页池与索引](../../crates/margatroid/storage/core/src/page_store.rs) 和 [快照恢复](../../crates/margatroid/storage/core/src/blocks/snapshots.rs)。

---

[上一章：WebSocket API 与自定义 UI](12-driver-ui.md) · [返回目录](README.md) · [存储接口参考](../../crates/margatroid/storage/core/src/lib.rs) · [下一章：架构导读](14-architecture.md)
