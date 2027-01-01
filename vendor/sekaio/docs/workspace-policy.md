# Workspace architecture policy

Set the policy once in the workspace root:

```toml
[workspace.metadata.sekaio]
architecture = "strict"
```

Omitted or `off` skips layer checks. `warn` reports all violations without failing the check. `strict` reports all violations and fails. Invalid workspace settings are errors; when enabled, unknown package settings and roles are errors even in `warn`. There is no per-package exception list or mode override.

Set a role on each business package in its own manifest:

```toml
[package.metadata.sekaio]
role = "plugin"
```

| Source | Allowed workspace dependencies |
| --- | --- |
| Untagged foundation | Other untagged foundations |
| `core` | Foundations |
| `plugin` | Foundations, core |
| `compose` | Foundations, core, plugins |
| `app` | Foundations, core, plugins, composition packages |

Only untagged libraries may depend on peers. Lower layers may be used directly. For example, when a test needs two sibling plugins, place it in a composition package rather than adding a dev-dependency between plugins.

## Running the check

From the Sekaio repository:

```sh
cargo check --workspace --offline --locked
cargo run --offline --locked -q -p sekaio-architecture -- Cargo.toml --json
```

The second command also accepts a different workspace or member manifest. Omit `--json` for human-readable diagnostics. The CLI checks fresh metadata every time; it does not compile the workspace being inspected. A failed report returns a nonzero exit code.

The checker uses `cargo metadata --no-deps --offline` to inspect declared path dependencies from workspace members, including direct dependencies with role metadata in separate local workspaces. It matches normalized member directories, not package names. It includes inherited, renamed, normal, build, dev, optional and target-specific declarations, even when disabled on this host. Registry and Git dependencies, untagged external packages, and replacements introduced only through Cargo resolution (e.g. `[patch]`) are outside this declared-edge check. Cargo must accept the manifests before policy validation can run.

## Build integration

Metadata alone cannot install a Cargo hook. Sekaio uses a private member, `sekaio-workspace-check`, selected by `default-members` and `--workspace`. It also hosts cross-plugin integration tests. The facade does not depend on the checker.

For another local workspace, add a build dependency to a selected member, using the actual relative path to the tool:

```toml
[build-dependencies]
sekaio-architecture = { path = "../sekaio/crates/architecture" }
```

Call the checker in that member's `build.rs`:

```rust
fn main() {
    sekaio_architecture::check_build();
}
```

The script watches the workspace manifest and every known member manifest. Its diagnostics use `cargo::error` (Cargo 1.84+). A command that excludes the gate, such as `cargo check -p sekaio-core`, does not run it. For CI, invoke the CLI explicitly to cover partial builds and new members discovered through globs without edits to existing manifests.
