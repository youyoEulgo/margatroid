# Checking a Sekaio release

The public entry point is `sekaio`. A minimal consumer should not need an
executor, a frame driver, the architecture checker or the workbench. Every
public package uses the same version. The initial supported Rust baseline is
1.96; this is a test policy, not a claim that older compilers cannot build it.
The local debug transport is Unix-only. The inspector is opt-in.

## Local checks (no uploads)

From a clean checkout, use stable Cargo with multi-package packaging and Python 3.9+:

```sh
cargo fmt --all -- --check
cargo test --locked -p sekaio --no-default-features
cargo test --locked -p cargo-warudoo --no-default-features
cargo check --locked -p cargo-warudoo
cargo test --locked --workspace --exclude cargo-warudoo --no-default-features
cargo test --locked --workspace --exclude cargo-warudoo --all-features
python3 scripts/check-release.py
```

The script runs `cargo package` for all publishable workspace members together,
verifying Warudoo headlessly and the libraries with their runtime features.
Cargo verifies their normalized manifests using a temporary registry. A separate
consumer then uses the extracted packages via `[patch.crates-io]`, not the source
tree. It runs the README example with only `sekaio`, checks the dependency tree,
checks manual scheduling without macros and renamed standard phases,
and runs the request/reply example with renamed dependencies and inspection on.
Use `CARGO_NET_OFFLINE=true` with a populated Cargo cache. This does not test
registry permissions or docs.rs infrastructure.

## Before tagging

- Confirm the public repository URL and add it to the manifests. Check registry
  ownership and names again. A missing name is not a reservation.
- Review `sekaio`'s re-exports, derives, `compose!` expansion and feature names
  as public API. Keep one activation per registration, immediate World writes,
  next-tick notifications and explicit shutdown covered by tests. Do not require
  a new runtime or tool for the manual example.
- Set the workspace version and all internal dependency requirements together.
  Refresh the lock file and change README installation instructions to the
  registry version. Verify again on the exact release commit. Do not publish a
  development version to reserve names.
- Check CI results, crate contents and rendered documentation. Keep the MIT
  notice with redistributed sources. Verify docs links against the public repo.
- After approval, publish dependencies before dependents, waiting for indexing:
  `sekaio-syntax`, `sekaio-debug-protocol` and `sekaio-architecture`; then
  `sekaio-macros` and `cargo-warudoo`; then `sekaio`; finally `sekaio-runtime`
  and `sekaio-async-runtime`. Only `sekaio-workspace-check` stays private.
- Test installation without patches in a new project before changing any
  downstream application. Keep Warudoo installation separate.
