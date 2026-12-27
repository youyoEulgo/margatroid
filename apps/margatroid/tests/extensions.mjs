// Run with Bun after building margatroid and mcp-client. No real model or home is used.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { once } from 'node:events';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';

async function echoServer() {
  for await (const line of createInterface({ input: process.stdin })) {
    const { id, method, params } = JSON.parse(line);
    if (id == null) continue;
    const result = {
      initialize: () => ({
        protocolVersion: '2025-06-18',
        capabilities: { tools: {} },
        serverInfo: { name: 'fixture', version: '1' },
      }),
      'tools/list': () => ({ tools: [{ name: 'echo', inputSchema: { type: 'object' } }] }),
      'tools/call': () => ({ content: [{ type: 'text', text: params.arguments.text }] }),
    }[method]();
    console.log(JSON.stringify({ jsonrpc: '2.0', id, result }));
  }
}

async function connect(daemon, host) {
  for (let i = 0; i < 100; i++) {
    assert.equal(daemon.exitCode, null, 'daemon exited during startup');
    const socket = new WebSocket(`ws://${host}/ws`);
    try {
      await new Promise((resolve, reject) => {
        socket.onopen = resolve;
        socket.onerror = reject;
        socket.onclose = reject;
      });
      return socket;
    } catch {
      socket.close();
      await Bun.sleep(100);
    }
  }
  throw Error('daemon startup timed out');
}

async function check() {
  const repo = resolve(import.meta.dir, '../../..');
  const bin = resolve(repo, process.argv[2] ?? 'target/release');
  const exe = process.platform === 'win32' ? '.exe' : '';
  const temp = fs.mkdtempSync(join(tmpdir(), 'margatroid-ext-'));
  const home = join(temp, '应用 home & !');
  const data = join(temp, '用户数据');
  fs.mkdirSync(data);
  const project = join(temp, '项目');
  const address = '/check/assistant';
  let daemon,
    socket,
    seq = 0;
  function request(type, message) {
    const id = `req-${++seq}`;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(Error(`timeout: ${type}`)), 15000);
      socket.onmessage = (event) => {
        const r = JSON.parse(event.data);
        if (r.id !== id) return;
        clearTimeout(timer);
        if (r.success) resolve(r);
        else reject(Error(`${type}: ${JSON.stringify(r.error)}`));
      };
      socket.send(JSON.stringify({ type, id, message }));
    });
  }
  async function call(tool_name, args, expected) {
    const tool_calls = [{ id: `call-${seq}`, tool_name, arguments: JSON.stringify(args) }];
    const result = await request('agent.tool.call', {
      address,
      messages: [{ type: 'assistant', tool_calls }],
    });
    const row = result.data[0];
    assert(!row.failed && row.content.includes(expected), `${tool_name}: ${row.content}`);
  }
  try {
    fs.cpSync(join(repo, 'resources'), home, { recursive: true });
    const driver = join(home, 'agent-drivers/margatroid/assistant/dev');
    const config = join(driver, 'setting.toml');
    // Only the fixture runs directly, so its stdio server can launch Bun without MXC/Landstrip.
    fs.writeFileSync(
      config,
      fs.readFileSync(config, 'utf8').replace(/^wrapper = "workspace_write"$/m, ''),
    );
    const client = join(home, 'tools/margatroid/mcp-register/dev/bin');
    fs.mkdirSync(client, { recursive: true });
    fs.copyFileSync(join(bin, `mcp-client${exe}`), join(client, `mcp-client${exe}`));
    const skill = join(project, '资料 目录/demo-skill');
    fs.mkdirSync(join(skill, 'references'), { recursive: true });
    fs.writeFileSync(
      join(skill, 'SKILL.md'),
      '---\nname: demo-skill\ndescription: 本地测试\n---\n入口',
    );
    fs.writeFileSync(join(skill, 'references/详情.md'), '资源读取正常');
    const listener = createServer().listen(0, '127.0.0.1');
    await once(listener, 'listening');
    const host = `127.0.0.1:${listener.address().port}`;
    await new Promise((done) => listener.close(done));
    fs.writeFileSync(join(data, 'config.toml'), `[server]\nbind='${host}'\n`);
    daemon = Bun.spawn([join(bin, `margatroid${exe}`)], {
      env: { ...process.env, MARGATROID_HOME: home, MARGATROID_DATA: data },
      stdout: 'ignore',
      stderr: 'inherit',
    });
    socket = await connect(daemon, host);
    await request('connection.register', { client_type: 'webui' });
    await request('workspace.create', { address: '/check', alias: 'Check', project_root: project });
    await request('agent.start', {
      mode: 'new',
      workspace: '/check',
      tool_path: join(driver, 'main.lua'),
      arguments: { node_name: 'assistant', path: '.' },
    });
    await call('skill_register', { path: '资料 目录/demo-skill/SKILL.md' }, '详情.md');
    const server = {
      transport: 'stdio',
      command: process.execPath,
      args: [import.meta.path, '--echo-server'],
    };
    await call('mcp_register', { server }, 'mcp_echo');
    await call('mcp_echo', { text: '初次调用' }, '初次调用');
    await call('mcp_update', { server, alias_prefix: 'next_' }, 'next_echo');
    for (const restart of [false, true]) {
      if (restart)
        await request('agent.start', {
          mode: 'existing',
          workspace: '/check',
          node_name: 'assistant',
        });
      await call('demo-skill', {}, '入口');
      await call('demo-skill', { path: 'references/详情.md' }, '资源读取正常');
      await call('next_echo', { text: '中文回显' }, '中文回显');
      await request('agent.stop', { address });
    }
    assert.deepEqual(fs.readdirSync(data).sort(), ['config.toml', 'models.toml', 'workspaces']);
    assert(fs.existsSync(join(data, 'workspaces/check/workspace.sqlite')));
    for (const name of ['config.toml', 'models.toml', 'workspaces']) {
      assert(!fs.existsSync(join(home, name)));
    }
    console.log('Skill and MCP registration, update and restart passed');
  } finally {
    socket?.close();
    if (daemon) {
      daemon.kill();
      await daemon.exited;
    }
    fs.rmSync(temp, { recursive: true, force: true, maxRetries: 3 });
  }
}

if (process.argv[2] === '--echo-server') await echoServer();
else await check();
