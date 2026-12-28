import assert from 'node:assert/strict';
import { verifyLicenses } from '../licenses';
import * as fs from 'node:fs';
import { join } from 'node:path';

const [app, home] = process.argv.slice(2);
const contents = join(app, 'Contents');
const resources = join(contents, 'Resources');
verifyLicenses(resources, false);
const data = join(home, 'Library/Application Support/Margatroid');
for (const binary of [
  'MacOS/Margatroid',
  'Resources/bin/margatroid-server',
  'Resources/bin/tool_runner',
  'Resources/bin/shell-client',
  'Resources/bin/landstrip',
  'Resources/tools/margatroid/mcp-register/dev/bin/mcp-client',
]) {
  fs.accessSync(join(contents, binary), fs.constants.X_OK);
}
for (const ui of ['ui', 'subagent-ui'])
  assert(
    fs.statSync(join(resources, 'agent-drivers/margatroid/assistant/dev', ui, 'index.html')).size,
  );
fs.mkdirSync(data, { recursive: true });
fs.writeFileSync(join(data, 'config.toml'), '[server]\nbind="127.0.0.1:0"\n', { flag: 'wx' });
const env = { ...process.env };
env.HOME = home;
delete env.MARGATROID_HOME;
delete env.MARGATROID_DATA;
const server = Bun.spawn([join(resources, 'bin/margatroid-server'), '--desktop-parent'], {
  cwd: home,
  env,
  stdin: 'pipe',
  stdout: 'pipe',
  stderr: 'inherit',
});
try {
  const reader = server.stdout.getReader();
  const ready = await Promise.race([reader.read(), Bun.sleep(15000).then(() => null)]);
  const addr =
    ready &&
    new TextDecoder().decode(ready.value).match(/^MARGATROID_READY (127\.0\.0\.1:\d+)\r?\n/);
  assert(addr, 'Missing local server ready message');
  const response = await fetch(`http://${addr[1]}/`, { signal: AbortSignal.timeout(5000) });
  assert(response.ok && /<html/i.test(await response.text()));
  server.stdin.end();
  assert.equal(await Promise.race([server.exited, Bun.sleep(15000).then(() => -1)]), 0);
  assert(fs.existsSync(join(data, 'models.toml')) && fs.existsSync(join(data, 'workspaces')));
  assert(
    !fs.existsSync(join(resources, 'workspaces')) && !fs.existsSync(join(home, '.margatroid')),
  );
  console.log('PASS: macOS bundle, Application Support, WebUI and shutdown');
} finally {
  if (server.exitCode === null) {
    server.kill();
    await server.exited;
  }
}
