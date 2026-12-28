#!/usr/bin/env bash
# Shared staging for Linux and macOS. Called from the repository root.
set -euo pipefail
app=$1
work=$2
mkdir -p "$app"
for file in Cargo.toml apps/desktop/Cargo.toml; do
    grep -qx 'version = "0.0.0-nightly"' "$file" || { echo 'Nightly only' >&2; exit 1; }
done
landstrip=${LANDSTRIP_BIN:-$HOME/.margatroid/bin/landstrip}
[[ -x $landstrip && $("$landstrip" --version) == 'landstrip 0.22.5' ]] || {
    echo 'Set LANDSTRIP_BIN to a trusted Landstrip 0.22.5 executable' >&2; exit 1;
}
cargo build --release --locked --manifest-path apps/desktop/Cargo.toml --target-dir apps/desktop/target
(cd ui/margatroid && NODE_ENV=development bun install --frozen-lockfile)
for ui in margatroid driver subagent; do
    (cd "ui/$ui" && bun run build)
    test -s "ui/$ui/dist/index.html"
done
cargo build --release --locked --target-dir target -p margatroid -p tool_plugin -p shell-client -p mcp-client --bins
[[ $(target/release/margatroid --version) == 'Margatroid Nightly' ]]
# BSD install (macOS) does not implement GNU install -D.
put() {
    mkdir -p "$(dirname "$3")"
    install -m "$1" "$2" "$3"
}
# Only tracked resources: local tool builds and settings must not leak into the bundle.
git ls-files -z -- resources/ > "$work/files"
while IFS= read -r -d '' file; do
    [[ -f $file && ! -L $file ]] || exit 1
    put 644 "$file" "$app/${file#resources/}"
done < "$work/files"
driver=$app/agent-drivers/margatroid/assistant/dev
test -s "$driver/main.lua"
put 644 ui/driver/dist/index.html "$driver/ui/index.html"
put 644 ui/subagent/dist/index.html "$driver/subagent-ui/index.html"
put 755 target/release/mcp-client "$app/tools/margatroid/mcp-register/dev/bin/mcp-client"
put 755 target/release/margatroid "$app/bin/margatroid-server"
install -m755 target/release/{shell-client,tool_runner} "$app/bin/"
install -m755 "$landstrip" "$app/bin/landstrip"
install -m755 apps/desktop/target/release/margatroid-desktop "$app/Margatroid"
install -m644 LICENSE apps/desktop/icons/icon.png "$app/"
put 644 NOTICE "$app/NOTICE"
put 644 vendor/vt100/LICENSE "$app/vendor/vt100/LICENSE"
bun packaging/licenses.ts "$app"
