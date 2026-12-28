// Native Nightly entry point. No remote API, publishing or system installation.
import { createHash } from 'node:crypto';
import * as fs from 'node:fs';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dir, '..');
process.chdir(root);
const { platform, arch } = process;
const native =
  new Map([
    ['linux', 'linux'],
    ['win32', 'exe'],
    ['darwin', 'dmg'],
  ]).get(platform) ?? '';
const [command = 'all', ...extra] = process.argv.slice(2);
const task = command === 'all' ? native : command;
if (
  !native ||
  extra.length ||
  ![native, 'doctor', ...(native === 'linux' ? ['deb', 'rpm', 'arch'] : [])].includes(task) ||
  !(arch === 'x64' || (arch === 'arm64' && platform === 'darwin'))
) {
  throw Error(
    `Unsupported task/host: ${command} on ${platform}-${arch}. Use doctor or all on a native runner.`,
  );
}
const dist = join(root, 'target/dist');
const env = { ...process.env };
delete env.MARGATROID_HOME;
delete env.MARGATROID_DATA;
function run(...cmd: string[]) {
  console.log('+', ...cmd);
  const p = Bun.spawnSync(cmd, { env, stdout: 'inherit', stderr: 'inherit' });
  if (!p.success) throw Error(`${cmd[0]} failed (${p.exitCode})`);
}
function hash(path: string) {
  return createHash('sha256').update(fs.readFileSync(path)).digest('hex');
}
console.log(`Nightly: ${platform}-${arch}, Bun ${Bun.version}`);
run('git', 'rev-parse', 'HEAD');
run('cargo', '--version');
run('rustc', '--version');
const required =
  platform === 'darwin'
    ? [
        'hdiutil',
        'codesign',
        'plutil',
        'iconutil',
        'sips',
        'shasum',
        'ditto',
        'bash',
        'lipo',
        'xcrun',
      ]
    : platform === 'linux'
      ? ['bash', 'readelf', 'pkg-config', 'zstd', 'desktop-file-validate', 'bsdtar', 'sha256sum']
      : ['powershell.exe'];
const archBuild = task === 'arch' || (task === 'linux' && fs.existsSync('/etc/arch-release'));
if (archBuild) required.push('makepkg', 'pacman', 'fakeroot');
for (const program of ['curl', 'tar', ...required])
  if (!Bun.which(program)) throw Error(`Missing ${program}`);
if (platform === 'linux') run('pkg-config', '--modversion', 'gtk+-3.0', 'webkit2gtk-4.1');
if (platform === 'darwin') run('xcrun', '--show-sdk-path');
if (task === 'doctor') process.exit(0);

fs.mkdirSync(dist, { recursive: true });
const work = fs.mkdtempSync(join(root, 'target/ci-'));
// Cache archives only. Recheck every digest, including local cache hits.
function tool(url: string, digest: string, name: string) {
  const cache = join(root, 'target/ci-cache');
  fs.mkdirSync(cache, { recursive: true });
  const file = join(cache, digest);
  if (!fs.existsSync(file)) {
    const tmp = join(work, name + '.tgz');
    run(
      'curl',
      '-fsSL',
      '--retry',
      '3',
      '--max-time',
      '180',
      '--proto',
      '=https',
      '--proto-redir',
      '=https',
      '-o',
      tmp,
      url,
    );
    if (hash(tmp) !== digest) throw Error(`Bad download: ${name}`);
    fs.renameSync(tmp, file);
  }
  if (hash(file) !== digest) throw Error(`Bad cached archive: ${file}`);
  run('tar', '-xzf', file, '-C', work, name);
  return join(work, name);
}
const outputs: string[] = [];
try {
  if (platform === 'win32') {
    env.MARGATROID_PACKAGE_TEST = '1';
    run(process.execPath, 'packaging/windows/build.ts');
    outputs.push('Margatroid-nightly-windows-x64-setup.exe');
  } else {
    const id = `${platform}-${arch}`;
    const hashes: Record<string, string> = {
      'linux-x64': '08466b3ad78d628615feed71277411b524948c99712faaddd015aafaba0beadf',
      'darwin-arm64': '56ec35308293f550a3ea975d68c6bea950fb35ffe66381062484f56a35d8db26',
      'darwin-x64': '81f62e7b912a79083a229b057920d974c81ef9f198309a31c0fd6e288dd93743',
    };
    env.LANDSTRIP_BIN = tool(
      `https://github.com/landstrip/landstrip/releases/download/0.22.5/landstrip-0.22.5-${id}.tar.gz`,
      hashes[id],
      'landstrip',
    );
    if (platform === 'darwin') {
      run('bash', 'packaging/macos/build.sh', arch);
      outputs.push(`Margatroid-nightly-macos-${arch}.dmg`);
    } else {
      if (task !== 'arch')
        env.NFPM = tool(
          'https://github.com/goreleaser/nfpm/releases/download/v2.41.3/nfpm_2.41.3_Linux_x86_64.tar.gz',
          '22aa6d3bc2ec239d62d3d190bcb036a47f2b24e0c3c6edfccebb6a55fbb2078e',
          'nfpm',
        );
      run('bash', 'packaging/linux/build.sh');
      if (archBuild) {
        run('bash', 'packaging/linux/arch/build.sh', '--repack');
        outputs.push('margatroid-nightly-0.nightly-1-x86_64.pkg.tar.zst');
      } else {
        run('bash', 'packaging/linux/smoke.sh');
      }
      for (const format of task === 'linux' ? ['deb', 'rpm'] : task === 'arch' ? [] : [task]) {
        run('bash', 'packaging/linux/native.sh', format);
        outputs.push(`Margatroid-nightly-linux-x64.${format}`);
      }
    }
  }
  if (platform !== 'win32') run('bash', 'ci/source-install.sh');
  env.MARGATROID_TEST_RUNNER = join(
    root,
    'target/release',
    platform === 'win32' ? 'margatroid.exe' : 'margatroid',
  );
  run(
    'cargo',
    'test',
    '--release',
    '--locked',
    '--manifest-path',
    'apps/desktop/Cargo.toml',
    '--target-dir',
    'apps/desktop/target',
    '--',
    '--include-ignored',
  );
  for (const name of outputs) {
    const path = join(dist, name);
    const digest = hash(path);
    if (
      !fs.statSync(path).size ||
      fs.readFileSync(path + '.sha256', 'utf8').trim() !== `${digest}  ${name}`
    )
      throw Error(`Invalid output: ${name}`);
    console.log(`Verified ${digest}  ${name}`);
  }
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}
