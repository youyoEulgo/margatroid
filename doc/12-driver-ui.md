# Chapter 12: The WebSocket API and Custom UIs

[简体中文](zh-CN/12-driver-ui.md)

There’s something curious about the counter we wrote in the [previous chapter](11-lua-driver.md). Lua counts ordinary messages and replies to them, yet we had to select a model in the chat box before we could send even the first message.

Where did that requirement come from?

Look back at `main.lua`. The `listen()` function counts ordinary messages itself. Only the `/ask` branch needs a model. It’s the chat interface we borrowed that checks for a selected model before every send.

In Margatroid, **each Driver can provide its own interface (a Driver UI)**. In the same workbench, we can keep the full chat interface for `assistant` and give `counter` a card that displays the count, with just a text field and a send button below it.

![The workbench with counter selected and the message counter on the right showing the last question and reply](images/12/second.png)

## Connecting to the workbench

First, select the running `counter` in the workbench. Remember this argument we passed to `margatroid:create_agent` when we created the Agent?

```text
ui_path = ctx.resource_dir .. "/ui",
```

It tells Margatroid where to find the Agent’s interface. With the directory layout from the previous chapter, the entry point is:

```text
~/.margatroid/agent-drivers/local/counter/dev/ui/index.html
```

> Do not use `window.alert()`, `window.confirm()` or `window.prompt()` in the workbench or a Driver UI. A desktop WebView can suppress them without an error. Use an in-page dialog such as `<dialog>` with `showModal()`. For destructive actions, focus Cancel first and recheck the target Agent and data revision after confirmation.

This time, leave `main.lua` running and edit only this `index.html` under `counter`. The example keeps the Chinese labels from the screenshots: “消息计数器” means “Message counter”, “写一句话” means “Type a message”, and “发送” means “Send”. Start by replacing the file contents with the following:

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

    // Add the JavaScript snippets here in order
  </script>
</body>
</html>
```

Save the file and go back to the **Driver** tab in the workbench. An empty card should replace the chat interface. With the default settings, you’ll see something like this above the heading:

```text
/project/counter · ws://127.0.0.1:3939/ws
```

When the workbench loads the interface, it puts these two values in `window.__MARGATROID_DRIVER__`. The `address` identifies the Agent you selected on the left. The `endpoint` is the address of the server the workbench is connected to.

That means several Agents can share one `index.html`. Switch to another Agent that uses this interface and the workbench passes in that Agent’s address. If you run the page on its own, you’ll need to supply `address` and `endpoint` yourself.

## Reading the conversation from the previous chapter

In Chapter 10, we entered `recent[len-2:len]` in **Context** and clicked **Evaluate** to read the last two messages. We want the card to show those messages as soon as it opens. Where should JavaScript send that same expression?

The address we just saw on the page, `ws://127.0.0.1:3939/ws`, is where the request goes.

A **WebSocket** is a two-way connection that stays open between the browser and the server. The page can send requests over it, and the server can tell the page when a new message arrives without waiting for a request.

Add the following JavaScript snippets in order inside the same `<script>` element, just before `</script>`.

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

`request` assigns each request a number and stores it in `id`. For example, the page’s first request registers the connection and the second queries the Agent. The server echoes the number in its reply, so we can look up the right handler in `pending`.

Once the connection opens, we use `connection.register` to register the page as a `webui` client. If registration succeeds, we use `agent.req` to check the Agent’s status. Once we know `counter` is running, we use `agent.evaluate` to read its `recent` Block.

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

If the counter isn’t running, “请先启动计数器” means “Start the counter first”. Otherwise, the page shows the workspace (工作区) and current Agent (当前助手). If the connection drops, “连接已断开，请刷新工作台” asks you to reload the workbench.

Save the file. The last exchange from the previous chapter should replace “等待读取…” (“Loading…”) on the card. A brand-new counter will show “发一句话试试” (“Try sending a message”).

Try changing `<h1>消息计数器</h1>` to `<h1>我的计数器</h1> (“My counter”)` and save again.

<img src="images/12/renamed.png" width="540" alt="The heading now reads My counter, but the card still shows the previous exchange">

Notice that all you had to do to change the heading was save the file. **The workbench watches the files in `ui_path` and automatically reloads the interface when their contents change.** You can leave the Lua program running while you tweak the styling or behavior and see the results as you go.

Reloading the page reinitializes all the JavaScript variables. So why is the count in the screenshot still 2? As soon as the new page connects to the server, it reads `recent` again. If you also tried the `/ask` exercise in the previous chapter, you’ll see the model’s last answer here.

### Inspecting what the browser actually sent

Open your browser’s developer tools, switch to **Network → WS**, reload the workbench, and select `counter` again. The workbench and the counter each have their own connection. Look through **Messages** for the entry containing `recent[len-2:len]`.

Here’s the request `refresh()` just sent:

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

Find the `agent.evaluate.result` with the same `"id": "3"` and expand `data`. The first item is the last `user` message you sent. The second is the `assistant` reply Lua wrote. That’s the order `showPair()` uses to fill in the card.

Take a look at the first two replies as well. The registration result, `connection.register.result`, contains `client`, and the query result, `agent.res`, contains `agents`. That’s why `showAgent()` reads `reply.agents` while `showPair()` reads `reply.data`. As you add features, you can look up the response fields by request name in the [WebSocket API Reference](reference-websocket.md).

## Sending text from the input field to Lua

In the previous chapter, `listen()` was waiting at `margatroid.task:receive()`. Let’s send it a message using `agent.message.send`.

Add this just before `</script>`:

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

The send button is still disabled. In `showAgent()`, add `button.disabled = false;` immediately after `ready = true;` so the page enables sending only once it knows the Agent is running.

Save the file. In the **Network** panel, check **Preserve log** so the browser keeps this traffic in the log across reloads. Then type “新界面也能继续数” (“Still counting in the new UI”) into the counter and click **发送** (Send).

The input field clears, **but the card still shows the previous reply**. Reload the workbench and select `counter` again. Now the new reply appears.

<img src="images/12/third.png" width="540" alt="After rereading recent, the card shows Still counting in the new UI and reply number 3">

Why did you have to reload to see the reply? Go back to **Network → WS** and check the send result on the connection from before the reload.

```json
{"type":"agent.message.send.result","id":"4","success":true,"data":true}
```

Here, `true` means the message reached the Driver. Lua saves its reply in `recent`. So far, the page calls `refresh()` only when it opens, so it doesn’t read the new exchange until you reopen it.

## When should we read `recent` again?

The obvious place to call `refresh()` is right after clearing the input field. But if the read happens before Lua runs `block:append`, the page will get the previous exchange.

The question we really need to answer is: **When does Lua finish writing the new exchange to the Block?**

Look through that same connection. Alongside the send result, you’ll see a message like this:

```json
{"type":"agent.block.sync","address":"/project/counter","revision":8}
```

The server pushed this notification to the page. The `address` tells us which Agent’s history changed, and `revision` gives us the version number for that change. Appending messages and restoring snapshots both update the version number.

Our `ws.onmessage` handler only handles replies with a request `id` so far. For notifications pushed by the server, we need to check `type` and `address` instead.

In `ws.onmessage`, insert this code between `const reply = JSON.parse(event.data);` and the call to `pending.get(reply.id)`. That way, we handle notifications before looking up requests by ID:

```js
if (reply.type === 'agent.block.sync') {
  if (ready && reply.address === address) refresh();
  return;
}
```

Save and send another message. We check `address` because the page also gets notifications when other Agents write messages.

This time, Lua writes to `recent`, the server notifies the page, and the page rereads the last two messages and updates the card.

We can handle the two events independently: **clear the input field when the send succeeds, and update the card when the history changes.** The page works even if the notification arrives first.

## Sending a message from another tab

Open the workbench in a second tab and select the same `counter` in both tabs. In the first tab, type “这是一条草稿” (“This is a draft”) and leave it unsent. Switch to the second tab and send “从另一个窗口发来” (“Sent from another window”).

Go back to the first tab and check two things:

- The card shows “从另一个窗口发来” and the new count.
- The input field still contains “这是一条草稿”.

Both pages received `agent.block.sync`, so both reread `recent`. Only the second page made the send request, so only that page gets the acknowledgment and clears its input field.

### What if both tabs send several messages in quick succession?

Suppose the page is reading the fifth exchange when the other tab sends message 6. As written, the page will be waiting for two queries at once. If the result for exchange 6 comes back first, a late result for exchange 5 could put the count back to 5.

We can limit the page to one read request at a time. If another change notification arrives while the page is waiting, it sets a flag to read again. Replace `refresh()` with this version:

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

Now, if exchanges 6 and 7 are both written while the page is reading exchange 5, it skips the potentially stale result, queries `recent` again, and goes straight to exchange 7.

That’s exactly what we want for a card that shows only the latest exchange. For a full chat history, you’d read a whole page of messages as we did in [Chapter 10](10-message-expressions.md#read-just-the-latest-page). When the count jumps from 5 to 7, rereading the whole page brings back exchange 6 as well.

---

[Previous: Writing a Driver in Lua](11-lua-driver.md) · [Contents](README.md) · [WebSocket API Reference](reference-websocket.md) · [Next: Message Storage and Redirect-on-Write (RoW)](13-data.md)
