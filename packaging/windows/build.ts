// bun packaging/windows/build.ts [--skip-build] [--mxc-archive FILE]
import * as fs from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { createHash } from 'node:crypto';
import { install } from '../../install';

const repo = resolve(import.meta.dir, '../..');
const target = join(repo, 'target');
const dist = join(target, 'dist');
const version = Bun.TOML.parse(fs.readFileSync(join(repo, 'apps/desktop/Cargo.toml'), 'utf8')).package
  .version;
if (process.platform !== 'win32' || process.arch !== 'x64') throw Error('Requires Windows x64');
if (!/^\d+\.\d+\.\d+$/.test(version)) throw Error('Expected a numeric desktop version');
const name = `Margatroid-${version}-windows-x64-setup.exe`;
const output = join(dist, name);
const digest = (file: string) => createHash('sha256').update(fs.readFileSync(file)).digest('hex');
function run(cmd: string[], cwd: string) {
  const result = Bun.spawnSync(cmd, { cwd, stdout: 'inherit', stderr: 'inherit' });
  if (!result.success) throw Error(`${cmd[0]} failed (${result.exitCode})`);
}

function compiler(work: string) {
  const archive = join(target, 'nsis-3.13.zip');
  const system = join(process.env.SystemRoot!, 'System32');
  if (!fs.existsSync(archive)) {
    const download = join(work, 'nsis.zip');
    run(
      [
        join(system, 'curl.exe'),
        '-fsSL',
        '--proto',
        '=https',
        '--max-time',
        '180',
        '-o',
        download,
        'https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip',
      ],
      work,
    );
    fs.renameSync(download, archive);
  }
  if (digest(archive) !== 'ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8') {
    throw Error(`Invalid NSIS archive: ${archive}`);
  }
  run([join(system, 'tar.exe'), '-xf', archive], work);
  return join(work, 'nsis-3.13/makensis.exe');
}

// Generate paired install/delete instructions. Never recursively delete a user's directory.
function manifest(work: string, payload: string) {
  const files: string[] = [],
    dirs: string[] = [],
    remove: string[] = [];
  function walk(dir: string) {
    const sub = relative(payload, dir);
    files.push(`SetOutPath "$INSTDIR${sub ? '\\' + sub : ''}"`);
    const entries = fs.readdirSync(dir, { withFileTypes: true });
    for (const entry of entries) {
      if (!/^[a-z0-9._-]+$/i.test(entry.name) || entry.isSymbolicLink())
        throw Error(`Unexpected entry: ${entry.name}`);
      if (!entry.isFile()) continue;
      const path = join(sub, entry.name);
      files.push(`File "payload\\${path}"`);
      remove.push(`Delete "$INSTDIR\\${path}"`);
    }
    for (const entry of entries) if (entry.isDirectory()) walk(join(dir, entry.name));
    if (sub) dirs.push(`RMDir "$INSTDIR\\${sub}"`);
  }
  walk(payload);
  fs.writeFileSync(join(work, 'install.nsh'), files.join('\n') + '\n');
  fs.writeFileSync(join(work, 'uninstall.nsh'), [...remove, ...dirs].join('\n') + '\n');
}

fs.mkdirSync(dist, { recursive: true });
const work = fs.mkdtempSync(join(target, 'nsis-build-'));
try {
  const payload = join(work, 'payload');
  install(['--desktop', ...process.argv.slice(2)], payload);
  manifest(work, payload);
  fs.copyFileSync(join(import.meta.dir, 'setup.nsi'), join(work, 'setup.nsi'));
  fs.copyFileSync(join(repo, 'apps/desktop/icons/icon.ico'), join(work, 'icon.ico'));
  const makensis = compiler(work);
  if (process.env.MARGATROID_PACKAGE_TEST === '1') {
    run(
      [makensis, '/V2', '/INPUTCHARSET', 'UTF8', `/DVERSION=${version}`, '/DTEST_ONLY', 'setup.nsi'],
      work,
    );
    run([process.execPath, join(import.meta.dir, 'smoke.ts'), work], work);
  }
  run([makensis, '/V2', '/INPUTCHARSET', 'UTF8', `/DVERSION=${version}`, 'setup.nsi'], work);
  fs.renameSync(join(work, 'Margatroid-Installer.exe'), output);
  fs.writeFileSync(`${output}.sha256`, `${digest(output)}  ${name}\n`);
  console.log(output);
} finally {
  fs.rmSync(work, { recursive: true, force: true, maxRetries: 3 });
}
