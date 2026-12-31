# 第十二章：WebSocket API 与自定义 UI

[English](../12-driver-ui.md) · 简体中文

[上一章](11-lua-driver.md)写的计数器有个有趣的地方。普通消息的计数和回复都是 Lua 做的，我们却得先在聊天框里选一个模型，才能发出第一条消息。

这个要求是从哪里来的？

回头看一下 `main.lua`。普通消息由 `listen()` 直接计数，只有 `/ask` 分支需要模型。每次发送前都检查模型选择的，是我们借用的聊天界面。

在 Margatroid 里，**每个 Driver 都可以带上自己的界面（Driver UI）**。同一个工作台里，我们可以让 `assistant` 保留完整的聊天界面，给 `counter` 单独做一张计数卡片，下面只留一个输入框和发送按钮。

![工作台里选中了 counter，右侧的消息计数器显示上一次提问和回复](../images/12/second.png)

## 接入工作台

先在工作台里选中正在运行的 `counter`。还记得创建 Agent 时给 `margatroid:create_agent` 传的这个参数吗？

```text
ui_path = ctx.resource_dir .. "/ui",
```

它告诉 Margatroid 去哪里找这个助手的界面。按上一章的目录结构，入口文件就是：

```text
~/.margatroid/agent-drivers/local/counter/dev/ui/index.html
```

> 工作台和 Driver UI 都不要使用 `window.alert()`、`window.confirm()` 或 `window.prompt()`。桌面端 WebView 可能不显示弹窗，也不报错。请使用页面内的对话框，例如用 `showModal()` 打开 `<dialog>`。删除、覆盖等操作应默认聚焦“取消”，并在用户确认后重新核对目标 Agent 和数据版本。

这次只改 `counter` 目录下的这份 `index.html`，让 `main.lua` 继续运行。先把文件内容换成下面这段：

```html
<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <title>消息计数器</title>
  <style>
    body { margin: 8% auto; max-width: 520px; padding: 0 20px;
           font: 16px/1.6 sans-serif; color: #19344a; background: #f5f8fb }
    small { color: #48647a }
    section { background: white; padding: 20px; border-radius: 16px;
              margin: 18px 0; overflow-wrap: anywhere }
    form { display: flex; gap: 10px }
    input, button { font: inherit; padding: 10px 16px; border-radius: 10px }
    input { flex: 1; min-width: 0; border: 1px solid #bdcddd }
    button { background: #126454; color: white; border: 0 }
    button:disabled { opacity: .5 }
  </style>
</head>
<body>
  <small id="where"></small>
  <h1>消息计数器</h1>
  <section aria-live="polite">
    <small id="question"></small>
    <h2 id="answer">等待读取…</h2>
  </section>
  <form>
    <input placeholder="写一句话" aria-label="消息" required>
    <button disabled>发送</button>
  </form>
  <p id="notice" role="status"></p>

  <script>
    const { endpoint, address } = window.__MARGATROID_DRIVER__;
    const $ = selector => document.querySelector(selector);
    $('#where').textContent = `${address} · ${endpoint}`;

    // 后面的 JavaScript 依次写在这里
  </script>
</body>
</html>
```

保存文件，回到工作台的 **Driver** 页。原来的聊天界面会换成一张空卡片。看一下标题上方，按默认设置，你会看到类似这样的一行字：

```text
/project/counter · ws://127.0.0.1:3939/ws
```

工作台在加载界面时把这两个值放进 `window.__MARGATROID_DRIVER__`。`address` 是你在左侧选中的助手地址，`endpoint` 是当前工作台连接的服务地址。

所以同一个 `index.html` 可以给多个助手使用。切换到另一个使用这套界面的助手，工作台就会传入它的地址。独立运行这个页面时，需要自己提供 `address` 和 `endpoint`。

## 先读出上一章留下的对话

在第十章，我们把 `recent[len-2:len]` 填进 **Context**，点一下 **Evaluate** 就能读到最后两条消息。现在想让卡片在打开时就显示这两条消息，JavaScript 要把同一条表达式发给谁？

刚才页面上显示的 `ws://127.0.0.1:3939/ws` 就是接收请求的地方。

**WebSocket**：浏览器和服务之间一条持续打开的双向连接。页面可以通过它发出请求，服务也可以主动告诉页面「有新消息了」。

下面几段 JavaScript 都接着写在同一个 `<script>` 里，放在 `</script>` 之前。

```js
const ws = new WebSocket(endpoint);
const pending = new Map();
let seq = 0;

function request(type, message, done) {
  const id = String(++seq);
  pending.set(id, done);
  ws.send(JSON.stringify({ type, id, message }));
}

ws.onmessage = event => {
  const reply = JSON.parse(event.data);
  const done = pending.get(reply.id);
  if (!done) return;
  pending.delete(reply.id);
  if (!reply.success) {
    $('#notice').textContent = `${reply.error.code}: ${reply.error.message}`;
  }
  done(reply);
};

ws.onclose = () => {
  pending.clear();
  $('button').disabled = true;
  $('input').readOnly = false;
  $('#where').textContent = '连接已断开，请刷新工作台';
};
```

`request` 给每次请求编了一个号，放在 `id` 里。比如页面发出的第一个请求是登记连接，第二个请求是查询助手。服务回复时带回相同的编号，我们就能从 `pending` 里找到对应的处理函数。

等连接打开，我们先用 `connection.register` 把页面登记为 `webui` 客户端。登记成功后，用 `agent.req` 查询助手的运行状态，确认 `counter` 已经就绪，再用 `agent.evaluate` 读取它的 `recent`。

```js
let ready = false;

ws.onopen = () => {
  request('connection.register', { client_type: 'webui' }, registered => {
    if (!registered.success) return;
    request('agent.req', {}, showAgent);
  });
};

function showAgent(reply) {
  if (!reply.success) return;
  const agent = reply.agents.find(a => a.address === address);
  if (agent?.status !== 'running') {
    $('#where').textContent = '请先启动计数器';
    return;
  }
  $('#where').textContent = `工作区 ${agent.workspace} · 当前助手 ${address}`;
  ready = true;
  refresh();
}

function refresh() {
  request('agent.evaluate', { address, expression: 'recent[len-2:len]' }, showPair);
}

function showPair(reply) {
  if (!reply.success) return;
  const [question, answer] = reply.data;
  $('#question').textContent = question?.content ?? '';
  $('#answer').textContent = answer?.content ?? '发一句话试试';
}
```

保存后，卡片里的「等待读取…」应该变成了上一章最后一轮问答。新建的计数器会显示「发一句话试试」。

试着把 `<h1>消息计数器</h1>` 改成 `<h1>我的计数器</h1>`，再保存一次。

<img src="../images/12/renamed.png" width="540" alt="标题改成我的计数器，卡片里仍然是上一轮问答">

注意，刚才只保存了一次文件，标题就变了。**工作台会监看 `ui_path` 里的文件，内容变化时自动重新加载界面。** 调样式、改交互时，可以让 Lua 程序一直跑着，边改边看效果。

页面重新加载后，JavaScript 变量都重新初始化了，图里的计数为什么还是 2？因为新页面一连上服务，就又读了一遍 `recent`。如果你还做了上一章的 `/ask` 练习，这里会显示模型最后一次的回答。

### 看看浏览器实际发了什么

打开浏览器开发者工具，切到 **Network → WS**，刷新工作台，重新选中 `counter`。工作台和计数器各有一条连接。查看连接里的 **Messages**，找到带有 `recent[len-2:len]` 的那一条。

刚才 `refresh()` 发出的请求是这样的：

```json
{
  "type": "agent.evaluate",
  "id": "3",
  "message": {
    "address": "/project/counter",
    "expression": "recent[len-2:len]"
  }
}
```

找到同样带有 `"id": "3"` 的 `agent.evaluate.result`，展开 `data`。第一项是你上次发的 `user` 消息，第二项是 Lua 写入的 `assistant` 回复。`showPair()` 正是按这个顺序把它们填进卡片的。

顺便看看前两次请求的回复。注册结果 `connection.register.result` 里有 `client`，查询结果 `agent.res` 里有 `agents`。所以 `showAgent()` 读的是 `reply.agents`，而 `showPair()` 读的是 `reply.data`。写其他功能时，可以在 [WebSocket API 参考](reference-websocket.md) 里按请求名查返回字段。

## 把输入框里的话交给 Lua

上一章里，`listen()` 一直在 `margatroid.task:receive()` 那一行等着。现在我们用 `agent.message.send` 给它发一条消息。

继续在 `</script>` 前添加：

```js
const input = $('input');
const button = $('button');

$('form').onsubmit = event => {
  event.preventDefault();
  const content = input.value.trim();
  if (!content || button.disabled || ws.readyState !== WebSocket.OPEN) return;

  input.readOnly = button.disabled = true;
  $('#notice').textContent = '';
  request('agent.message.send', {
    address,
    messages: [{ type: 'user', content }]
  }, reply => {
    input.readOnly = button.disabled = false;
    if (reply.success) input.value = '';
  });
};
```

现在发送按钮还处于禁用状态。在 `showAgent()` 里找到 `ready = true;`，紧接着加一行 `button.disabled = false;`，让页面确认助手正在运行后再开放发送。

保存文件。在 **Network** 面板勾选 **Preserve log**，让浏览器在刷新后保留这次通信记录。然后在计数器里输入「新界面也能继续数」，点击 **发送**。

你会看到输入框清空了，**卡片却还停在上一条回复**。这时刷新工作台，重新选中 `counter`，刚才那条回复就出现了。

<img src="../images/12/third.png" width="540" alt="重新读取 recent 后，卡片显示新界面也能继续数和第 3 条回复">

为什么刷新后才看到回复？回到 **Network → WS** 看看刷新之前那条连接里的发送结果。

```json
{"type":"agent.message.send.result","id":"4","success":true,"data":true}
```

这里的 `true` 表示消息已经投递给 Driver。Lua 生成的回复保存在 `recent` 里。页面目前只在打开时调用 `refresh()`，所以重新打开页面时才读到新的问答。

## 什么时候再读一次 recent？

最直接的想法是把 `refresh()` 写在清空输入框的下一行。如果这次读取发生在 Lua 执行 `block:append` 之前，页面读到的就是上一轮的内容。

我们真正想知道的是：**Lua 什么时候把新的问答写进了 Block？**

在刚才那条连接里找一找，除了发送结果，你还会看到一条这样的消息：

```json
{"type":"agent.block.sync","address":"/project/counter","revision":8}
```

这是服务主动发来的通知。`address` 告诉我们哪个助手的记录变了，`revision` 是这次变化对应的版本号。追加消息和恢复快照都会更新这个版本号。

前面写的 `ws.onmessage` 只处理带请求编号 `id` 的回复。服务主动推送的通知要按 `type` 和 `address` 处理。

在 `ws.onmessage` 里找到 `const reply = JSON.parse(event.data);`，把下面这段放在它和 `pending.get(reply.id)` 之间，先处理通知，再按编号查找请求：

```js
if (reply.type === 'agent.block.sync') {
  if (ready && reply.address === address) refresh();
  return;
}
```

保存后再发一句话。这里核对 `address`，是因为其他助手写入消息时，这个页面也会收到通知。

这一次，Lua 写入 `recent`，服务通知页面，页面重新读取最后两条消息，卡片就跟着更新了。

这里有两件事可以分别处理：**发送成功就清空输入框，记录变化就更新卡片。** 即使通知先到，页面也能正常工作。

## 在另一个标签页发一句话

把工作台再打开一份，两个标签页都选中同一个 `counter`。在第一个页面的输入框里写「这是一条草稿」，先留着。切到第二个页面，发送「从另一个窗口发来」。

回到第一个页面，看看这两个地方：

- 卡片显示了「从另一个窗口发来」和新的计数。
- 输入框里仍然是「这是一条草稿」。

两个页面都收到了 `agent.block.sync`，所以都会重读 `recent`。只有第二个页面发起过那次发送请求，也只有它会收到对应的成功回执，清空自己的输入框。

### 如果两边接连发了好几条呢？

假设页面正在读第 5 次问答，另一边又发来了第 6 条。按现在的写法，页面会同时等两次查询的结果。如果第 6 次的结果先回来，迟到的第 5 次结果就可能把卡片上的数字改回 5。

可以让页面一次只发一个读取请求。等结果的过程中，如果又收到变化通知，就记下「需要再读一次」。把原来的 `refresh()` 换成下面这段：

```js
let reading = false;
let dirty = false;

function refresh() {
  if (reading) {
    dirty = true;
    return;
  }
  reading = true;
  request('agent.evaluate', { address, expression: 'recent[len-2:len]' }, reply => {
    reading = false;
    if (dirty) {
      dirty = false;
      refresh();
      return;
    }
    showPair(reply);
  });
}
```

这样，读第 5 次问答时，如果第 6、7 次问答都已经写进去了，页面就跳过这份可能过时的结果，再查一次 `recent`，直接显示第 7 次问答。

这正好符合这张卡片的用途：它只展示最近一次问答。要是你想改成完整的聊天记录，就得像[第十章](10-message-expressions.md#只读最近一页)那样读取一整页消息。从第 5 次直接跳到第 7 次时，重读一整页就能把第 6 次问答也带回来。

---

[上一章：用 Lua 写一个 Driver](11-lua-driver.md) · [返回目录](README.md) · [WebSocket API 参考](reference-websocket.md) · [下一章：消息存储与写时重定向（RoW）](13-data.md)
