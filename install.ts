// Windows source installer. All subprocesses receive argument arrays, not shell text.
import * as fs from 'node:fs';
import { join, resolve, basename, dirname, parse, relative, isAbsolute, sep } from 'node:path';
import { tmpdir } from 'node:os';
import { createHash, randomUUID } from 'node:crypto';

const repo = import.meta.dir;
const version = '1.3.0';
const archiveHash = '870330d01db201fc87e3c131e40854238ad06eff2e39e7c0a5c4bba63ebc9402';
const exeHash = '99d697f3a29b16432ed6e53b339302acb554cf7750526a9815416e4311bc1bb5';
const licenseHash = 'd9a1b1e30d633d5732ea18e3cba9538d293ebc53e1a9e4e96ab739e0c5c4f1cb';
const system = (name: string) => join(process.env.SystemRoot!, 'System32', name);

function options(args: string[]) {
  let skipBuild = false,
    update = false,
    archive: string | undefined;
  while (args.length) {
    const arg = args.shift()!;
    switch (arg) {
      case '--skip-build':
        skipBuild = true;
        break;
      case '--update-resources':
        update = true;
        break;
      case '--mxc-archive': {
        const path = args.shift();
        if (!path || path.startsWith('-')) throw Error(`${arg} requires a local .tgz file`);
        archive = resolve(path);
        break;
      }
      case '-h':
      case '--help':
      case '/?':
        console.log(`install.cmd [--skip-build] [--update-resources] [--mxc-archive FILE]
  --skip-build        Install existing release binaries and Driver pages
  --update-resources  Overwrite matching resources, including local edits
  --mxc-archive FILE  Force installation from an offline mxc-sdk-${version}.tgz
Target: MARGATROID_HOME (default: %USERPROFILE%\\.margatroid). Restart the service after updating.`);
        process.exit(0);
      default:
        throw Error(`Unknown option: ${arg}. See install.cmd --help`);
    }
  }
  return { skipBuild, update, archive };
}

// Never traverse a symlink or junction during installation.
function exists(path: string, directory: boolean): boolean {
  const parent = dirname(path);
  if (parent !== path && !exists(parent, true)) return false;
  const stat = fs.lstatSync(path, { throwIfNoEntry: false });
  if (!stat) return false;
  if (stat.isSymbolicLink() || !(directory ? stat.isDirectory() : stat.isFile())) {
    throw Error(`Expected a regular ${directory ? 'directory' : 'file'}: ${path}`);
  }
  return true;
}

function requireFile(path: string) {
  if (!exists(path, false) || !fs.statSync(path).size) throw Error(`Missing or empty file: ${path}`);
}
function sha256(path: string) {
  return createHash('sha256').update(fs.readFileSync(path)).digest('hex');
}
function verify(path: string, hash: string) {
  requireFile(path);
  if (sha256(path) !== hash) {
    throw Error(`SHA-256 mismatch: ${path}`);
  }
}
function run(cwd: string, cmd: string[], env = process.env) {
  console.log(`[${cwd}] ${cmd.join(' ')}`);
  const result = Bun.spawnSync(cmd, {
    cwd,
    env,
    stdout: 'inherit',
    stderr: 'inherit',
    stdin: 'inherit',
  });
  if (!result.success) throw Error(`${cmd[0]} failed in ${cwd} (exit ${result.exitCode})`);
}
function build() {
  const ui = join(repo, 'ui');
  const shared = join(ui, 'margatroid');
  run(shared, [process.execPath, 'install', '--frozen-lockfile'], {
    ...process.env,
    NODE_ENV: 'development',
  });
  for (const name of ['margatroid', 'driver', 'subagent']) {
    const dir = join(ui, name);
    // Driver build scripts share Vite from the workbench. A junction works
    // without the Windows developer-mode privilege required for symlinks.
    const modules = join(dir, 'node_modules');
    if (name !== 'margatroid' && !fs.lstatSync(modules, { throwIfNoEntry: false })) {
      fs.symlinkSync(join(shared, 'node_modules'), modules, 'junction');
    }
    run(dir, [process.execPath, 'run', 'build']);
    requireFile(join(dir, 'dist', 'index.html'));
  }
  run(repo, [
    'cargo.exe',
    'build',
    '--locked',
    '--release',
    '--bins',
    '-p',
    'margatroid',
    '-p',
    'tool_plugin',
    '-p',
    'shell-client',
    '-p',
    'mcp-client',
  ]);
}

// Only remove images previously set aside by this installer, never arbitrary .old files.
function cleanRetired(dest: string) {
  if (!exists(dest, false)) return;
  const prefix = `.${basename(dest)}.retired-`;
  for (const name of fs.readdirSync(dirname(dest))) {
    if (!name.startsWith(prefix)) continue;
    const hash = name.slice(prefix.length);
    if (!/^[0-9a-f]{64}$/.test(hash)) continue;
    const path = join(dirname(dest), name);
    verify(path, hash);
    try {
      fs.unlinkSync(path);
    } catch {
      throw Error(`Cannot clean up ${path}. Restart the previous instance before updating again.`);
    }
  }
}

function installFile(src: string, dest: string) {
  const present = exists(dest, false);
  fs.mkdirSync(dirname(dest), { recursive: true });
  const previous = present ? sha256(dest) : undefined;
  if (previous && sha256(src) === previous) return;
  const stage = join(dirname(dest), `.install-${randomUUID()}`);
  fs.copyFileSync(src, stage, fs.constants.COPYFILE_EXCL);
  try {
    try {
      fs.renameSync(stage, dest);
    } catch (error) {
      // Windows can rename an in-use executable but cannot unlink it until exit.
      const code = (error as NodeJS.ErrnoException).code;
      if (!dest.endsWith('.exe') || !previous || !['EPERM', 'EBUSY', 'EACCES'].includes(code ?? ''))
        throw error;
      const retired = join(dirname(dest), `.${basename(dest)}.retired-${previous}`);
      if (exists(retired, false)) throw error;
      fs.renameSync(dest, retired);
      try {
        fs.renameSync(stage, dest);
      } catch (failure) {
        fs.renameSync(retired, dest);
        throw failure;
      }
      console.log(`Replaced running image: ${dest}. Restart to use the new version.`);
    }
  } finally {
    fs.rmSync(stage, { force: true });
  }
}

function install() {
  const { skipBuild, update, archive } = options(process.argv.slice(2));
  if (process.platform !== 'win32' || process.arch !== 'x64') throw Error('Requires Windows x64.');
  const input =
    process.env.MARGATROID_HOME ??
    (process.env.USERPROFILE && join(process.env.USERPROFILE, '.margatroid'));
  if (!input || !/^[A-Za-z]:[\\/][^:]*$/.test(input))
    throw Error('Expected an absolute local MARGATROID_HOME.');
  const root = resolve(input);
  if (parse(root).root === root) throw Error('Refusing to install at a drive root.');
  const resources = join(repo, 'resources');
  const rel = relative(resources, root);
  if (!isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + sep))
    throw Error('Choose a target outside resources.');
  const workspaces = join(root, 'workspaces');
  exists(workspaces, true);
  if (archive) verify(archive, archiveHash);
  if (!skipBuild) build();
  const release = join(repo, 'target', 'release');
  const plan = new Map<string, string>();
  function add(src: string, dest: string, resource = false) {
    if (resource) {
      if (!exists(src, false)) throw Error(`Missing resource: ${src}`);
      if (exists(dest, false) && !update) return;
    } else {
      requireFile(src);
      exists(dest, false);
    }
    plan.set(dest, src);
  }
  function tree(src: string, dest: string) {
    if (!exists(src, true)) throw Error(`Missing directory: ${src}`);
    exists(dest, true);
    for (const entry of fs.readdirSync(src, { withFileTypes: true })) {
      if (entry.name === '.DS_Store' || entry.name.startsWith('._')) continue;
      if (
        entry.name === 'bin' &&
        /^tools\/margatroid\/[^/]+\/dev$/.test(relative(resources, src).split(sep).join('/'))
      )
        continue;
      const from = join(src, entry.name),
        to = join(dest, entry.name);
      if (entry.isDirectory()) tree(from, to);
      else add(from, to, true);
    }
  }
  for (const name of ['agent-drivers', 'messages', 'tools', 'wrappers', 'skills'])
    tree(join(resources, name), join(root, name));
  for (const name of ['driver', 'subagent']) {
    add(
      join(repo, 'ui', name, 'dist', 'index.html'),
      join(
        root,
        'agent-drivers/margatroid/assistant/dev',
        name === 'driver' ? 'ui' : 'subagent-ui',
        'index.html',
      ),
    );
  }
  const bin = join(root, 'bin');
  add(
    join(release, 'mcp-client.exe'),
    join(root, 'tools/margatroid/mcp-register/dev/bin/mcp-client.exe'),
  );
  for (const name of ['shell-client.exe', 'tool_runner.exe']) add(join(release, name), join(bin, name));
  requireFile(join(release, 'margatroid.exe'));
  const work = fs.mkdtempSync(join(tmpdir(), 'margatroid-'));
  try {
    const installed = join(bin, 'wxc-exec.exe');
    const license = join(bin, 'MXC-LICENSE.md');
    let exe = installed;
    if (!archive && exists(installed, false) && exists(license, false) &&
        sha256(installed) === exeHash && sha256(license) === licenseHash) {
      console.log(`Reusing verified Microsoft MXC ${version}.`);
    } else {
      const tgz = join(work, 'mxc.tgz');
      if (archive) fs.copyFileSync(archive, tgz, fs.constants.COPYFILE_EXCL);
      else {
        console.log(`Downloading Microsoft MXC ${version}...`);
        run(work, [
          system('curl.exe'),
          '-fsSL',
          '--proto',
          '=https',
          '--max-time',
          '120',
          `https://registry.npmjs.org/@microsoft/mxc-sdk/-/mxc-sdk-${version}.tgz`,
          '-o',
          tgz,
        ]);
      }
      verify(tgz, archiveHash);
      run(work, [system('tar.exe'), '-xzf', tgz, 'package/bin/x64/wxc-exec.exe', 'package/LICENSE.md']);
      exe = join(work, 'package/bin/x64/wxc-exec.exe');
      const sourceLicense = join(work, 'package/LICENSE.md');
      verify(sourceLicense, licenseHash);
      add(exe, installed);
      add(sourceLicense, license);
    }
    verify(exe, exeHash);
    console.log(
      'Microsoft MXC may send required diagnostics: https://github.com/microsoft/mxc/blob/v1.3.0/docs/telemetry.md',
    );
    const probe = Bun.spawnSync([exe, '--probe'], { cwd: work, stderr: 'inherit', timeout: 30000 });
    if (!probe.success || JSON.parse(probe.stdout.toString()).tier !== 'base-container')
      throw Error('MXC ProcessContainer is unavailable. Check your Windows version and updates.');
    add(join(release, 'margatroid.exe'), join(bin, 'margatroid.exe'));
    for (const dest of new Set([...plan.keys(), installed])) {
      if (dest.endsWith('.exe')) cleanRetired(dest);
    }
    console.log(`Updating ${root} (${plan.size} files checked)`);
    fs.mkdirSync(workspaces, { recursive: true });
    for (const [dest, src] of plan) installFile(src, dest);
    console.log(`Installation complete. Start or restart: "${join(bin, 'margatroid.exe')}"`);
  } finally {
    fs.rmSync(work, { force: true, recursive: true });
  }
}
try {
  install();
} catch (err) {
  console.error('Installation failed:', err instanceof Error ? err.message : err);
  process.exitCode = 1;
}
