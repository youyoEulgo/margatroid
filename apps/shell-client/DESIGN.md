# 伪代码格式

```text
板块使用一级标题；方法按签名、行为块和缩进逻辑排列。
method(arguments) -> ReturnType
    行为：
        执行逻辑
-- 仅作简短补充说明
持有关系使用树形图。
```

# 板块定义

```text
# types   src/main.rs   Request与Frame
# handler src/main.rs   Exec与协议输出
# pty     src/pty.rs；src/windows.rs    Terminal与PTY/ConPTY读写
# output  src/output.rs TerminalOutput
```

# types

```text
Request = Exec(command, max_output_bytes, pty)
        | Terminal(max_output_bytes)
        | Write(text) | Close
Frame = Ready | Result(stdout, stderr, status, truncated, terminal)
      | Output(text, replace) | Exit(eof, exit_code) | Error(message)
```

# handler

```text
request(input: &mut Input) -> Result<Option<Request>>
    行为：
        读取stdin的一行并解析为Request
        EOF返回None

frame(tx: &Frames, value: Value) -> Result<()>
    行为：
        将Frame放入有界队列，由唯一stdout writer顺序输出JSONL
        diagnostic输出到stderr

exec(input: &mut Input, tx: &Frames, script: String, maximum: usize, terminal: bool) -> Result<()>
    行为：
        持有child、stdout、stderr及可选PTY master
        Unix直接启动bash --noprofile --norc -c script
        Windows通过powershell()调用select_powershell，依次选择ProgramFiles/PowerShell/7、PATH绝对目录中的pwsh.exe及系统powershell.exe，命令只执行一次，powershell_args(script)构造无配置非交互参数、UTF-8输出和退出码处理。pty=true交给windows::exec。
        并发等待child退出并排空stdout、stderr或PTY master
        捕获各流前maximum字节，超出部分继续排空
        正常完成：输出Result
        EOF、close、信号或输出失败：终止进程组，等待child回收
```

# pty

```text
windows::run(input: &mut Input, tx: &Frames, args: Vec<String>, maximum: usize, interactive: bool) -> io::Result<()>
    行为：terminal与exec共享80×24 ConPTY。以两个匿名管道连接控制台。launch用进程属性同时绑定伪控制台和KILL_ON_JOB_CLOSE作业，标准流与父进程JSONL隔离。
        pump独立排空终端，交互会话先发ready，controls接收write并将换行归一到CR，TerminalOutput生成增量或替换输出；一次性exec按maximum截取合并流。
        根进程退出或取消时释放作业并等待进程退出，关闭控制台并等待输出读取结束；交互返回Exit，一次执行正常完成返回Result。

INITIAL_ROWS: u16 = 24
INITIAL_COLS: u16 = 80

dimensions(master: &Master) -> io::Result<(u16, u16)>
    行为：TIOCGWINSZ读取实际PTY的行列数，失败或零尺寸明确报错。

render(master: &Master, output: &mut TerminalOutput, bytes: &[u8]) -> io::Result<(String, bool)>
    行为：读取实际尺寸，调用output.resize，再output.process。

terminal(input: &mut Input, tx: &Frames, maximum: usize) -> Result<()>
    行为：
        持有child、共享PTY master和TerminalOutput
        child = bash --noprofile --norc -i
        并发推进：
            stdin Write：写入master
            master读取：render读取实际尺寸并同步解析器，产生Output
            child.wait：等待直接子进程退出
        child退出：
            取得master当前可读字节数
            将待提交的 Output 送入帧队列
            排出这部分已有尾部字节，每次调用render同步实际尺寸并输出Output
            输出Exit
        EOF、close、信号或失败：终止进程组，等待child回收
```

# output

```text
TerminalOutput
    parser: VT100 parser
    history: String
    previous: (text, alternate)
    limit: usize
    resized: bool

    new(limit: usize, rows: u16, cols: u16) -> Self
        行为：以实际行列数初始化VT100解析器；滚动观察队列容量为usize::from(rows)*2，延迟按实际滚动分配单元格。

    resize(&mut self, rows: u16, cols: u16) -> io::Result<()>
        行为：校验行列数均为正数，尺寸变化时调整parser.screen及set_scrollback_len(usize::from(rows)*2)，立即裁掉超额滚屏，保留同一parser状态并记录resized。

    vt100::Screen::set_scrollback_len(rows: usize)
        行为：本地vt100补丁仅调整主屏grid滚屏容量，裁掉最旧超额行、夹紧观察位置并收缩队列；备用屏的滚屏容量保持为零。保留 parser、屏幕、光标和解析中的转义序列。

    process(bytes) -> Result<(text, replace)>
        行为：
            按当前列宽逐字节解析，观察滚动并追加history，渲染screen
            alternate使用逐物理行画面，普通屏幕保留逻辑文本行
            尺寸变化、alternate或覆写返回完整replace，交付后清resized
            前缀扩展：返回新增文本
            保留的完整转录超出limit：返回Error
```

# 持有关系

```text
main
├── input、帧sender、唯一stdout writer任务
└── mode
    ├── 直接child
    ├── Terminal读写共享PTY master
    └── Terminal读取独占TerminalOutput

外层调用方
└── 可执行程序生命周期及逃出进程组的后代清理
```
