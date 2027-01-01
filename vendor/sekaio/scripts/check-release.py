"""Verify Cargo archives and compile external consumers. Never publish anything."""
import json
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def cargo(*args, cwd=ROOT):
    return subprocess.check_output(['cargo', *args], cwd=cwd, text=True)


meta = json.loads(cargo('metadata', '--locked', '--format-version', '1', '--no-deps'))
packages = {p['name']: p for p in meta['packages'] if p['publish'] != []}
version = packages['sekaio']['version']
selection = []
for name, package in packages.items():
    if not package['description'] or not package['license'] or package['version'] != version:
        raise SystemExit(f'Check metadata and version of {name}')
    selection.extend(['-p', name])

# Cargo verifies the normalized manifests against a temporary registry. Keep the
# consumer outside this workspace; only use the extracted, verified packages.
# The GUI needs platform libraries. Verify the CLI archive without GPUI here.
cargo('package', '--locked', '--no-default-features', '--features',
      'sekaio/macros,sekaio/async,sekaio/inspector,sekaio-runtime/debug-ipc,sekaio-async-runtime/inspector',
      *selection)
archives = Path(meta['target_directory']) / 'package'
with tempfile.TemporaryDirectory() as tmp:
    project = Path(tmp)
    (project / 'src').mkdir()

    def run(source, aliases, expected, inspect=False, minimal=False):
        lines = ['[workspace]', '[package]', 'name="consumer"', 'version="0.0.0"',
                 'edition="2021"', '[dependencies]']
        for alias, name in aliases.items():
            feature = ', features=["inspector"]' if inspect else ''
            if minimal:
                feature = ', default-features=false'
            lines.append(f'{alias} = {{ package="{name}", version="={version}"{feature} }}')
        lines.append('[patch.crates-io]')
        for name in packages:
            if name in ('cargo-warudoo', 'sekaio-architecture'):
                continue
            if len(aliases) == 1 and name not in ('sekaio', 'sekaio-macros', 'sekaio-syntax'):
                continue
            path = archives / f'{name}-{version}'
            lines.append(f'{name} = {{ path={json.dumps(str(path), ensure_ascii=False)} }}')
        (project / 'Cargo.toml').write_text('\n'.join(lines) + '\n', encoding='utf8')
        (project / 'src/main.rs').write_text(source, encoding='utf8')
        output = cargo('run', '--offline', '--quiet', cwd=project).strip()
        if output != expected:
            raise SystemExit(f'Expected {expected!r}, got {output!r}')
        print(output)

    readme = (archives / f'sekaio-{version}/README.md').read_text(encoding='utf8')
    run(readme.split('```rust\n', 1)[1].split('```', 1)[0], {'sekaio': 'sekaio'}, 'replies: 2')
    tree = cargo('tree', '--offline', '--prefix', 'none', '--format', '{p}', cwd=project)
    for line in tree.splitlines():
        if line.startswith(('tokio ', 'sekaio-runtime', 'sekaio-async-runtime', 'gpui ',
                            'sekaio-architecture ', 'sekaio-debug-protocol ')):
            raise SystemExit(f'Unexpected default dependency: {line}')
    run("""use sekaio::prelude::*;
fn main() {
    let mut step = Schedule::new(Update);
    step.add_system(system(|_| println!("manual")).always());
    App::from_parts(World::new(), vec![step]).tick();
}""", {'sekaio': 'sekaio'}, 'manual', minimal=True)
    run("""use ecs::prelude::*;
#[system(always)] fn hello(_: &mut World) { println!("startup"); }
compose! { pub Test { schedules { Startup { hello } Update {} } } }
fn main() { let mut app = Test::build(); app.tick(); app.tick(); }
""", {'ecs': 'sekaio'}, 'startup')
    example = (ROOT / 'crates/workspace-check/examples/request_reply.rs').read_text(encoding='utf8')
    run(example.replace('use sekaio::', 'use ecs::'),
        {'ecs': 'sekaio', 'driver': 'sekaio-runtime', 'worker': 'sekaio-async-runtime'},
        'score = 42', inspect=True)
