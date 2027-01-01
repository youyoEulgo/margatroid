// Build distribution notices from the installed, locked dependencies. Run from repo root.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import * as fs from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';

const read = (path: string) => fs.readFileSync(path, 'utf8');
const sha = (path: string) => createHash('sha256').update(fs.readFileSync(path)).digest('hex');
const landArchive = 'landstrip-0.22.5-source.tar.gz';
const landHash = 'b7513da0c8a2858c85afdaf43ebbbdbc40722386cc7be7d2604575e7568dacb8';
function run(...cmd: string[]) {
  const p = Bun.spawnSync(cmd, { stderr: 'inherit', maxBuffer: 32 * 1024 * 1024 });
  if (!p.success) throw Error(`${cmd[0]} failed (${p.exitCode})`);
  return p.stdout.toString();
}

function texts(dir: string) {
  return fs
    .readdirSync(dir, { withFileTypes: true })
    .filter((f) => f.isFile() && /^(licen[cs]e|copying|notice|copyright)([._-]|$)/i.test(f.name))
    .map((f) => f.name)
    .sort()
    .map((name) => read(join(dir, name)).trim())
    .filter(Boolean);
}

// Conservative superset: production dependencies, including their compiler packages.
function frontend() {
  const visited = new Set<string>();
  const result: string[] = [];
  function visit(dir: string) {
    const p = JSON.parse(read(join(dir, 'package.json')));
    if (visited.has(dir)) return;
    visited.add(dir);
    if (p.name !== 'margatroid-ui') {
      const notices = texts(dir);
      assert(p.license && notices.length, `Missing frontend license: ${p.name}`);
      result.push(`${p.name} ${p.version} — ${p.license}\n${notices.join('\n\n')}`);
      if (p.name === 'katex') {
        assert.equal(p.version, '0.18.4', 'Review KaTeX font notices before updating');
        const fonts = fs.readdirSync(join(dir, 'dist/fonts')).filter((f) => f.endsWith('.ttf'));
        assert.equal(fonts.length, 20);
        for (const font of fonts)
          assert(read('licenses/KaTeX-fonts.txt').includes(font.split('-')[0]), font);
      }
    }
    const peers = Object.keys(p.peerDependencies ?? {}).filter(
      (name) => !p.peerDependenciesMeta?.[name]?.optional,
    );
    for (const dep of new Set([...Object.keys(p.dependencies ?? {}), ...peers])) {
      let parent = dir;
      while (!fs.existsSync(join(parent, 'node_modules', dep, 'package.json'))) {
        assert(
          parent !== root && parent !== dirname(parent),
          `Missing installed dependency ${dep}`,
        );
        parent = dirname(parent);
      }
      visit(fs.realpathSync(join(parent, 'node_modules', dep)));
    }
  }
  const root = resolve('ui/margatroid');
  visit(root);
  return [
    'Frontend dependency notices. DOMPurify: Apache-2.0 option. See also KaTeX-fonts.txt.',
    ...result.sort(),
  ].join('\n\n----\n\n');
}

// Some registry crates omit the license file from their monorepo root.
const fallback: Record<string, string> = {
  'sekaio-architecture': 'sekaio',
  'sekaio-async-runtime': 'sekaio',
  'sekaio-debug-protocol': 'sekaio',
  'sekaio-macros': 'sekaio',
  'sekaio-runtime': 'sekaio',
  'sekaio-syntax': 'sekaio',
  'mlua-sys': 'mlua',
  'alloc-stdlib': 'alloc',
  'uuid-simd': 'simd',
  vsimd: 'simd',
  'webview2-com': 'webview',
  'webview2-com-sys': 'webview',
  'webview2-com-macros': 'webview',
  dlopen2: 'dlopen',
  dlopen2_derive: 'dlopen',
  'libappindicator-sys': 'appindicator',
  'defmt-parser': 'defmt',
  selectors: 'MPL-2.0',
};
function rust(out: string, target: string, land?: string) {
  const index: string[] = [];
  const blocks = new Map<string, number>();
  const seen = new Set<string>();
  for (const dir of ['.', 'apps/desktop', ...(land ? [land] : [])]) {
    const lock = Bun.TOML.parse(read(join(dir, 'Cargo.lock'))) as {
      package: { name: string; version: string; checksum: string }[];
    };
    const meta = JSON.parse(
      run(
        'cargo',
        'metadata',
        '--locked',
        '--format-version',
        '1',
        '--filter-platform',
        dir === land ? target.replace('linux-gnu', 'linux-musl') : target,
        '--manifest-path',
        resolve(dir, 'Cargo.toml'),
      ),
    );
    for (const p of meta.packages) {
      if (!p.source) continue; // workspace and separately credited local vt100
      const id = `${p.name}-${p.version}`;
      assert(p.license && p.source.startsWith('registry+'), `Review Rust dependency ${id}`);
      const base = dirname(p.manifest_path);
      if (dir === land || p.license.includes('MPL-2.0')) {
        const archive = resolve(base, '../../..', 'cache', basename(dirname(base)), id + '.crate');
        const info = lock.package.find(
          (c) => c.name === p.name && c.version === p.version && c.checksum,
        );
        assert.equal(sha(archive), info?.checksum, `Source checksum: ${id}`);
        if (dir === land) fs.copyFileSync(archive, join(land!, 'deps', id + '.crate'));
        else fs.copyFileSync(archive, join(out, id + '.crate'));
      }
      if (seen.has(id)) continue;
      seen.add(id);
      const docs = texts(base);
      if (p.name === 'ring') docs.push(...texts(join(base, 'src/polyfill/once_cell')));
      if (!docs.length && fallback[p.name])
        docs.push(read(`licenses/rust/${fallback[p.name]}.txt`));
      if (
        !docs.length &&
        p.repository === 'https://github.com/madsmtm/objc2' &&
        p.license.includes('MIT')
      ) {
        docs.push(
          read('licenses/rust/objc.txt'),
          `MIT License\n\nCopyright (c) ${p.authors.join(', ')} and contributors\n\n` +
            read('LICENSE').split('\n').slice(4).join('\n'),
        );
      }
      assert(docs.length, `Missing Rust license: ${id}`);
      const refs = docs.map((text) => {
        if (!blocks.has(text)) blocks.set(text, blocks.size + 1);
        return blocks.get(text);
      });
      index.push(
        `${id} | ${p.license} | [${refs.join(', ')}] | https://crates.io/crates/${p.name}/${p.version}`,
      );
    }
  }
  assert(index.length);
  return [
    'Rust dependencies (including build and test dependencies).',
    'For MPL-2.0 components, unmodified source is included beside this file as <name>-<version>.crate (tar.gz).',
    'Each package page below also offers its source. License texts are indexed by number.',
    ...index.sort(),
    ...Array.from(blocks, ([text, id]) => `\n[${id}]\n${text}\n`),
  ].join('\n');
}

function landstrip(out: string, tmp: string) {
  const cache = resolve('target/ci-cache', landHash);
  if (!fs.existsSync(cache)) {
    fs.mkdirSync(dirname(cache), { recursive: true });
    const download = join(out, landArchive);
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
      'https://codeload.github.com/landstrip/landstrip/tar.gz/refs/tags/0.22.5',
      '-o',
      download,
    );
    assert.equal(sha(download), landHash, 'Landstrip source mismatch');
    fs.copyFileSync(download, cache);
  }
  assert.equal(sha(cache), landHash, 'Bad cached Landstrip source');
  fs.copyFileSync(cache, join(out, landArchive));
  run('tar', '-xzf', cache, '-C', tmp, 'landstrip-0.22.5/packages/landstrip');
  const land = join(tmp, 'landstrip-0.22.5/packages/landstrip');
  fs.mkdirSync(join(land, 'deps'));
  fs.copyFileSync(join(land, 'LICENSE'), join(out, 'LGPL-2.1.txt'));
  fs.copyFileSync('licenses/Landstrip.txt', join(out, 'Landstrip.txt'));
  return land;
}

export function verifyLicenses(payload: string, windows: boolean) {
  for (const path of [
    'LICENSE',
    'NOTICE',
    'vendor/vt100/LICENSE',
    'licenses/ARTWORK.md',
    'licenses/Frontend.txt',
    'licenses/Rust.txt',
    'licenses/OFL-1.1.txt',
    'licenses/KaTeX-fonts.txt',
    ...(windows
      ? ['bin/MXC-LICENSE.md']
      : [
          'licenses/Landstrip.txt',
          'licenses/LGPL-2.1.txt',
          'licenses/landstrip-crates.tar.gz',
          `licenses/${landArchive}`,
        ]),
  ]) {
    assert(fs.statSync(join(payload, path)).size > 0, `Missing ${path}`);
  }
  const out = join(payload, 'licenses');
  for (const line of read(join(out, 'Rust.txt')).split('\n')) {
    const name = line.match(/^([a-zA-Z0-9_.+-]+) \| [^|]*MPL-2\.0[^|]* \| \[/)?.[1];
    if (name)
      assert(fs.statSync(join(out, name + '.crate')).size > 0, `Missing MPL source: ${name}`);
  }
  if (!windows) {
    assert.equal(sha(join(out, landArchive)), landHash);
    assert(read(join(out, 'LGPL-2.1.txt')).includes('GNU LESSER GENERAL PUBLIC LICENSE'));
    assert(run('tar', '-tzf', join(out, 'landstrip-crates.tar.gz')).includes('.crate'));
  }
}
export function collect(payload: string, target = run('rustc', '-vV').match(/^host: (\S+)/m)![1]) {
  const windows = target.includes('windows');
  const out = resolve(payload, 'licenses');
  fs.mkdirSync(out);
  for (const name of ['ARTWORK.md', 'KaTeX-fonts.txt', 'OFL-1.1.txt'])
    fs.copyFileSync(join('licenses', name), join(out, name));
  fs.writeFileSync(join(out, 'Frontend.txt'), frontend());
  const tmp = fs.mkdtempSync(join(tmpdir(), 'margatroid-notices-'));
  try {
    const land = windows ? undefined : landstrip(out, tmp);
    fs.writeFileSync(join(out, 'Rust.txt'), rust(out, target, land));
    if (land)
      run('tar', '-czf', join(out, 'landstrip-crates.tar.gz'), '-C', join(land, 'deps'), '.');
    verifyLicenses(payload, windows);
    console.log(`Verified license materials: ${target}`);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}
if (import.meta.main) {
  if (process.argv[2] === '--verify') verifyLicenses(process.argv[3], process.platform === 'win32');
  else collect(process.argv[2]);
}
