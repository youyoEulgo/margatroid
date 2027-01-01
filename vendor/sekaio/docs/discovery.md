# Static definition discovery

Run from the Sekaio workspace:

```sh
cargo run --offline --locked -q -p cargo-warudoo --no-default-features -- discover --json --manifest-path Cargo.toml
```

Replace the final argument with a local application's manifest to scan it. The scanner calls `cargo metadata --no-deps --offline` and parses Rust files. It does not build or run the target application. Inside Warudoo, call `warudoo_core::discovery::discover(manifest)` and inspect `definitions` and `diagnostics`. The tool is not linked into Sekaio applications.

The JSON output is sorted by package, target, target kind, file and one-based location. It covers `sekaio` and direct consumers (including renamed dependencies), following Cargo target roots, inline and external modules and literal `#[path]` overrides. Source shared by targets appears once per target context. Files outside a module tree are not declarations. Conditional declarations are included with their enclosing conditions; inclusion is not a claim that the current build enables them.

The index records the six definition macro forms, literal documentation, event listener policy, schedule lifetime, system activation and declared relations. The `shape` object describes visibility, a signature summary and name/type pairs for struct fields or enum variants, without evaluating expressions or reading runtime values. `sekaio-syntax` supplies the same option and relation parsers to discovery and proc macros. A repeated type within a list or shared and mutable declarations for the same spelling are errors. An event may appear in both `on` and `emits`. Comparisons are syntactic: aliases and differently qualified paths need not compare equal.

Treat results as source candidates, not compiler output. Bare macro names are matched by spelling and can collide with unrelated imports. The scanner does not resolve re-exports, expand macros or `include!`, interpret `cfg_attr`, discover handwritten trait implementations, or validate Rust signatures and trait bounds. Conditions are not evaluated, so missing platform-specific modules can produce diagnostics. Malformed sources and invalid contracts yield partial JSON plus a nonzero exit status. `cargo check` is still authoritative.

`compose!` describes assembly rather than a definition. It is parsed separately by the [Compose Inspector](warudoo.md#compose-inspector); its registrations are not entries in the definition index.
