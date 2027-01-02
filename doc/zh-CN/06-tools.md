# 第六章：工具与执行权限

[English](../06-tools.md) · 简体中文

有时你只想让助手读一份文件，给出修改建议；有时你希望它直接把改好的内容写进文件。这两种情况可以用同一个助手，切换一下工具的执行权限。

## 1. 查看助手有哪些工具

选中 `project` 下的 `assistant`，在 **Driver** 输入框下方点击 **Resources Panel**。

![输入框左下方的 Resources Panel 按钮](../images/06/entry.png)

在左边的 **Sandbox** 里点 `read_only`，看到它右侧出现勾号，再看看右边的 **Tools** 列表。

**沙箱（Sandbox）**：工具运行时所处的环境，限制它能读写哪些文件、能否联网。

![左侧选中 read_only，右侧列出助手可以调用的工具](../images/06/tools.png)

**平时只要说清楚想做什么，模型会自行选择工具。** 下面这张表把日常说法和工具名放在一起，方便你对照截图和调用记录。

| 你想做的事 | 工具 |
| --- | --- |
| 看看目录里有哪些文件 | `list_dir` |
| 在文件里搜索一段文字 | `grep` |
| 读取文本、图片、音视频或 PDF | `read_file` |
| 替换文件里的一段文字 | `edit` |
| 新建文件或替换整份内容 | `write_file` |
| 执行一条命令 | Linux、macOS 用 `bash_exec`，Windows 用 `pwsh_exec` |
| 打开持续交互的终端 | Linux、macOS 用 `bash`，Windows 用 `pwsh` |
| 过一段时间再回来检查进度 | `alarm` |

工具列表跟随运行助手的电脑。比如从 Mac 浏览器连接 Windows 服务，助手使用 Windows 服务端的 PowerShell。需要确认版本时可以让助手查看 `$PSVersionTable.PSVersion`。通过 `.mga` 导入助手时，目标电脑的 Driver 提供平台默认工具，请核对包中携带的工具配置覆盖。

### 读取媒体文件

`read_file` 默认生成 PNG、JPEG、GIF 和 WebP 的压缩预览。需要原图时，让助手传入 `compress: false`。自己上传时，先在输入框的 **+** 菜单勾选「上传原图（不压缩）」，再添加文件。MP3、WAV、OGG、FLAC、M4A、MP4、WebM、MOV 和 PDF 始终按原文件发送。

每个附件编码后最多 10 MiB（编码前 7.5 MiB），每条消息最多 8 个附件，编码前合计不超过 20 MiB。音视频过大时请先截取片段。读取成功不等于模型能查看附件，所选路由和模型都要支持该类型。

### 让助手稍后再检查

比如 CI 已经开始运行，可以告诉助手：「十分钟后再检查这次构建，先不用轮询。」助手可以设置一个一次性闹钟：

```json
{"seconds":600,"message":"检查 CI 运行 12345 的结果，向用户汇报失败的步骤。"}
```

`alarm` 立即返回任务编号。助手可以结束当前回合，等待本身不调用模型。到点后提醒排入同一个助手的输入队列；如果它正在工作，会等当前回合结束再处理。新回合会正常调用模型。

闹钟可设 1 秒到 7 天。可以让助手用 `task_finish` 取消尚未触发的闹钟。停止或重启 Agent 后闹钟失效，不能用它唤醒已退出的服务。旧助手若没有这个工具，更新内置资源后，在 **Advanced → Configuration** 的 `[tools]` 下加上 `alarm = "tool:margatroid/alarm:dev"`，再重启助手。

## 2. 试试只读模式

选了 `read_only`，列表里依然有 `write_file`。接下来试试调用它会发生什么。

点击输入框，沿用[第二章](02-overview.md)的 `note.txt`，发送：

> 请用 read_file 读取 note.txt，告诉我内容是什么。

展开 **1 tool call → read_file**，可以看到文件原文。

![read_file 返回 note.txt 中的 Margatroid](../images/06/read.png)

接下来试试写入。`write_file` 会替换同名文件的全部内容，请选一个新文件名。这里用 `test.txt`。

> 请用 write_file 在当前目录创建 test.txt，内容是 Margatroid。

展开这次的 **1 tool call → write_file**。图中的红色记录显示 `Permission denied`，表示这次写入受到只读策略限制。

![只读模式下 write_file 返回 Permission denied](../images/06/denied.png)

## 3. 允许助手写入项目目录

再次打开 **Resources Panel**，选择 `workspace_write`。勾号表示当前选择，`workspace_write saved for restart` 表示下次启动也会使用这项设置。

<img src="../images/06/write.png" width="390" alt="勾号移到 workspace_write，底部显示保存成功">

权限切换从下一次启动工具时生效。已经运行的终端和后台任务会沿用启动时的权限。

回到对话，发送：

> 现在请再试一次。

展开 `write_file`，查看 `path` 和 `bytes`。`path` 是实际写入的位置，`bytes` 是写入的字节数。用文件管理器打开这个位置的 `test.txt`，就能看到 `Margatroid`。

![写入成功，工具返回 test.txt 的路径和写入的 10 个字节](../images/06/result.png)

## 4. 平时选哪一个？

| 选项 | 内置助手的执行权限 |
| --- | --- |
| `read_only` | 适合阅读和审阅。工具可以读取策略允许的文件，文件写入和网络访问受限。 |
| `workspace_write` | 默认选项，适合编辑项目和运行测试。工具可以写入当前工作目录和 `/tmp`，也可以访问网络。 |
| `No Sandbox` | 工具直接以运行 Margatroid 的系统用户权限执行。 |

工作目录决定 `note.txt` 这样的相对路径从哪里开始查找。内置的两种沙箱都允许读取项目目录以外的部分文件。工具读到的内容可能随对话发送给模型服务。

如果接下来只想让助手提建议，可以切回 `read_only`。

---

[上一章：模型与推理](05-models.md) · [返回目录](README.md) · [下一章：记忆与快照](07-memory.md)
