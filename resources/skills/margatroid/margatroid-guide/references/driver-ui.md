# Driver UI integration and working browser client

## Connect a UI to a Driver

Use a single trusted page to test the target Driver. The example below expects a pair of messages per turn. For protocol fields and response shapes use `references/websocket.md`.

### Minimum flow

1. Place `index.html` under the directory passed as `margatroid:create_agent`'s `ui_path`. The shell embeds trusted HTML via `iframe.srcdoc`, inlines entry assets and injects `window.__MARGATROID_DRIVER__` before `</head>`. Read `{endpoint,address}` in the body. For a standalone client, use the approved endpoint (local default `ws://127.0.0.1:3939/ws`) and select the target using `agent.req`. Prefer single-file bundles for dynamic UI code.
2. On each new socket send `{"type":"connection.register","id":"r1","message":{"client_type":"webui"}}`. Await `.result` success. Match each subsequent request by socket, unique ID and expected response type. `*.req` receives `*.res`; named operations receive `*.result`.
3. Send `agent.req` with `{}`. Find the running target in top-level `agents`; bind its `address`, `creator.address` and `creator.task_id`. Fetch the view with `agent.evaluate` using `{address,expression:"(history + compact + recent)[len-50:len]"}` for Assistant or `recent[len-2:len]` for the paired counter. Render `reply.data` with `textContent`.
4. Submit `agent.message.send` with `{address,messages:[{type:"user",content:text}]}`. A successful reply confirms queuing; clear only that draft. On `agent.block.sync` for this target refresh the view. Keep one read in flight; a sync during that read marks it dirty. Discard the stale result and read once more. Handle `success:false` via `error.code/message`.
5. Reconnect by registering, binding and reloading again. Discard stale replies after instance changes. Check actual state before repeating uncertain writes. Report actual verification separately from expected behavior.

### Diagnose by symptom

- Empty shell: check `agent.ui.res.ui.entry`, `index.html`, the installed resource path and bootstrap. `AgentUiNotReady` means wait for the first stable UI update.
- Sent but stale: compare the send result, Agent logs, actual Block, sync address, expression and response rows, in order.
- Duplicate replies: replace streamed previews with the persisted view. Repeated identical user messages can be distinct rows.
- Test two tabs: send from A, confirm both refresh and B retains its draft. Change the title and check UI reload plus history recovery. Use Bun for local tooling.

## Single-file Driver UI: render the last pair and send a message

Use with a Driver that owns `recent` and writes exactly one user/assistant pair per successful turn. Deploy this `index.html` to a trusted test Driver's `ui_path`. The workbench injects `window.__MARGATROID_DRIVER__` before the closing head, so the code runs at the end of the body. For standalone use, replace bootstrap with the approved endpoint and selected running Agent address.

```html
<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Last pair</title></head>
<body>
<p id="status" role="status">Connecting</p>
<pre id="view" aria-live="polite"></pre>
<form><input aria-label="Message" required><button disabled>Send</button></form>
<script>
const {endpoint,address}=window.__MARGATROID_DRIVER__;
const ws=new WebSocket(endpoint), pending=new Map();
const $=s=>document.querySelector(s);
const button=$('button'), input=$('input');
let id=0, ready=false, reading=false, dirty=false, sending=false, owner;
function status(text){$('#status').textContent=text}
function send(type,message,done){
  const key=String(++id);
  const expected=type.endsWith('.req')?type.slice(0,-4)+'.res':type+'.result';
  pending.set(key,{expected,done});
  ws.send(JSON.stringify({type,id:key,message}));
}
function refresh(){
  if(!ready || ws.readyState!==WebSocket.OPEN) return;
  if(reading){dirty=true;return}
  reading=true;dirty=false;
  send('agent.evaluate',{address,expression:'recent[len-2:len]'},r=>{
    reading=false;
    if(dirty){refresh();return}
    if(r.success){
      $('#view').textContent=r.data.map(m=>`${m.type}: ${m.content??''}`).join('\n');
      button.disabled=sending;
    }
  });
}
function identify(agents){
  const a=agents.find(x=>x.address===address && x.status==='running');
  return a && JSON.stringify([a.creator.address,a.creator.task_id]);
}
ws.onopen=()=>send('connection.register',{client_type:'webui'},r=>{
  if(r.success)send('agent.req',{},list=>{
    if(!list.success)return;
    owner=identify(list.agents);
    if(!owner){status('Start the Agent and reload');return}
    ready=true;status(address);refresh();
  });
});
ws.onmessage=event=>{
  const r=JSON.parse(event.data);
  if(r.type==='agent.sync' && ready && identify(r.agents)!==owner){
    ready=false;button.disabled=true;pending.clear();ws.close();return;
  }
  if(r.type==='agent.block.sync' && r.address===address){refresh();return}
  const p=pending.get(r.id);
  if(!p || p.expected!==r.type)return;
  pending.delete(r.id);
  if(!r.success)status(`${r.error.code}: ${r.error.message}`);
  p.done(r);
};
$('form').onsubmit=e=>{
  e.preventDefault();
  const content=input.value.trim();
  if(!ready || button.disabled || !content || ws.readyState!==WebSocket.OPEN)return;
  input.readOnly=button.disabled=sending=true;
  send('agent.message.send',{address,messages:[{type:'user',content}]},r=>{
    input.readOnly=button.disabled=sending=false;
    if(r.success)input.value='';
  });
};
ws.onclose=()=>{
  ready=false;button.disabled=true;input.readOnly=false;pending.clear();
  status('Connection or Agent changed. Reload and verify the last message.');
};
</script>
</body>
</html>
```

Verify initial empty state, a first send, a second tab retaining a draft, page reload, and same-address restart. The example uses manual reconnection. For long-lived clients add timeouts and a connection generation, query the new instance after registration, and verify uncertain sends before retry. A stale reply must belong to its original connection. For the built-in Assistant render a page of `(history + compact + recent)[len-50:len]`, include tool groups and handle streaming separately. Bundle a framework page to one file with Bun and the project's bundler. `srcdoc` resolves relative URLs against its embedding document.
