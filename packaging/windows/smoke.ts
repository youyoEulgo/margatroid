// Run only the user-mode test build. No writes to HKLM, Program Files or shortcuts.
import assert from 'node:assert/strict';
import { verifyLicenses } from '../licenses';
import * as fs from 'node:fs';
import { join } from 'node:path';
import { once } from 'node:events';
import { createServer } from 'node:net';

const work = process.argv[2];
const home = join(work, '自定义 Program Files', 'Margatroid');
const roaming = join(work, '用户数据', 'Roaming');
const data = join(roaming, 'Margatroid');
const setup = join(work, 'Fixture.exe');
const server = join(home, 'bin', 'margatroid-server.exe');
const env = { ...process.env, APPDATA: roaming, MARGATROID_FIXTURE: home };
delete env.MARGATROID_HOME;
delete env.MARGATROID_DATA;
function run(program: string, ...args: string[]) {
  const result = Bun.spawnSync([program, ...args], { env, cwd: work, timeout: 60000 });
  assert.equal(result.exitCode, 0, program);
}
run(setup);
verifyLicenses(home, true);
assert(!fs.existsSync(data));
for (const path of [
  'margatroid.exe',
  'bin/margatroid-server.exe',
  'agent-drivers/margatroid/assistant/dev/ui/index.html',
  'tools/margatroid/mcp-register/dev/bin/mcp-client.exe',
  'bin/wxc-exec.exe',
  'bin/MXC-LICENSE.md',
]) {
  assert(fs.readFileSync(join(home, path)).equals(fs.readFileSync(join(work, 'payload', path))), path);
}
const listener = createServer().listen(0, '127.0.0.1');
await once(listener, 'listening');
const host = `127.0.0.1:${listener.address().port}`;
await new Promise<void>((done) => listener.close(() => done()));
fs.mkdirSync(data, { recursive: true });
const config = `[server]\nbind='${host}'\n`;
fs.writeFileSync(join(data, 'config.toml'), config);
const child = Bun.spawn([server, '--desktop-parent'], {
  env,
  cwd: work,
  stdin: 'pipe',
  stdout: 'pipe',
  stderr: 'inherit',
});
try {
  const ready = await Promise.race([child.stdout.getReader().read(), Bun.sleep(15000).then(() => null)]);
  assert(ready && new TextDecoder().decode(ready.value).includes(`MARGATROID_READY ${host}`));
  assert.equal((await fetch(`http://${host}/`)).status, 200);
  child.stdin.end();
  assert.equal(await Promise.race([child.exited, Bun.sleep(15000).then(() => -1)]), 0);
} finally {
  if (child.exitCode === null) {
    child.kill();
    await child.exited;
  }
}
assert.deepEqual(fs.readdirSync(data).sort(), ['config.toml', 'models.toml', 'workspaces']);
for (const name of fs.readdirSync(data)) assert(!fs.existsSync(join(home, name)));
const marker = join(data, 'workspaces', 'preserve.txt');
fs.writeFileSync(marker, 'keep');
fs.writeFileSync(join(home, 'user.txt'), 'mine');
run(setup);
assert.equal(fs.readFileSync(join(data, 'config.toml'), 'utf8'), config);
// NSIS relaunches its uninstaller from a temporary location.
run(join(home, 'Uninstall.exe'), '/S');
for (let i = 0; i < 150 && fs.existsSync(join(home, 'Uninstall.exe')); i++) await Bun.sleep(100);
assert(!fs.existsSync(join(home, 'Uninstall.exe')));
assert(!fs.existsSync(server));
assert(!fs.existsSync(join(home, 'margatroid.exe')));
assert.equal(fs.readFileSync(marker, 'utf8'), 'keep');
assert.equal(fs.readFileSync(join(home, 'user.txt'), 'utf8'), 'mine');
console.log('PASS: clean install, split roots, embedded UI, upgrade and uninstall');
