#!/usr/bin/env bash
# From the repository root: bash scripts/prepare-warudoo.sh desktop|server
# Requires Git, Bun (install ui/margatroid's frozen dev dependencies once),
# cached locked Cargo dependencies for the selected workspace(s), native build
# prerequisites, and a trusted Landstrip 0.22.5. No downloads or app launches.
# At launch only, Warudoo sets absolute MARGATROID_HOME=<profile>/resources
# and MARGATROID_DATA=<profile>/data, keeping the repository root as cwd.
set -euo pipefail
umask 077
unset MARGATROID_HOME MARGATROID_DATA CDPATH

die() { echo "prepare-warudoo: $*" >&2; exit 1; }
[[ $# == 1 && ($1 == desktop || $1 == server) ]] || die "usage: $0 desktop|server"
profile=$1
[[ -f packaging/stage-unix.sh && $(git rev-parse --show-toplevel) == "$(pwd -P)" ]] ||
    die 'run from the Margatroid repository root'
base=target/warudoo
out=$base/$profile
cargo_dir=$base/cargo

# Check ancestors before mkdir or handing output paths to build tools.
no_link() {
    local path=$1
    while :; do
        [[ ! -L $path ]] || die "refusing symlink: $path"
        [[ $path == */* ]] || break
        path=${path%/*}
    done
}
no_links_in() {
    local link
    no_link "$1"
    if [[ -d $1 ]]; then
        link=$(find "$1" -type l -print -quit)
        [[ -z $link ]] || die "refusing symlink: $link"
    fi
}
no_links_in "$out"
no_link "$cargo_dir/debug"
for ui in margatroid driver subagent; do no_links_in "ui/$ui/dist"; done
[[ -x ui/margatroid/node_modules/.bin/vite && -x ui/margatroid/node_modules/.bin/vue-tsc ]] ||
    die 'first run: (cd ui/margatroid && NODE_ENV=development bun install --frozen-lockfile)'

landstrip=${LANDSTRIP_BIN:-}
if [[ -z $landstrip ]]; then
    landstrip=$HOME/.margatroid/bin/landstrip
    if [[ ! -x $landstrip ]]; then landstrip=$(type -P landstrip || true); fi
fi
[[ -f $landstrip && -x $landstrip && ! -L $landstrip ]] ||
    die 'set LANDSTRIP_BIN to a trusted Landstrip 0.22.5 executable (not a symlink)'
[[ $landstrip == */* ]] || landstrip=./$landstrip
no_link "$landstrip"
version=$("$landstrip" --version) || die 'cannot check Landstrip version'
[[ $version == 'landstrip 0.22.5' ]] || die "expected landstrip 0.22.5, got $version"

# Both profiles share the UI output and Cargo cache. Serialize preparation.
mkdir -p "$out"
mkdir "$base/.preparing" || die "check for another preparation or stale $base/.preparing"
work=''
published=no
cleanup() {
    if [[ -n $work && -d $work/old && $published == no ]]; then
        echo "Publication interrupted; recover previous output from $work/old" >&2
    elif [[ -n $work ]]; then
        rm -rf "$work"
    fi
    rmdir "$base/.preparing"
}
trap cleanup EXIT
work=$(mktemp -d "$base/.stage.XXXXXXXX")

# Only replace our own unchanged output. A fresh tree drops obsolete tracked
# files; added or edited files cause a refusal, never a recursive profile wipe.
inventory() (
    cd "$1"
    [[ -d bin && -d resources ]] || die "incomplete staging in $1"
    local special
    special=$(find bin resources ! -type d ! -type f -print -quit)
    [[ -z $special ]] || die "unexpected file type: $special"
    find bin resources -type d -print | LC_ALL=C sort
    find bin resources -type f -exec cksum {} + | LC_ALL=C sort
)
if [[ -e $out/bin || -e $out/resources || -e $out/.staged ]]; then
    [[ -f $out/.staged ]] || die "unmanaged output in $out; move it aside first"
    inventory "$out" > "$work/previous"
    cmp -s "$out/.staged" "$work/previous" || die "modified output in $out; move it aside first"
fi

config=$out/data/config.toml
if [[ -e $config ]]; then
    [[ -f $config ]] || die "not a file: $config"
    bun --no-install -e 'if (Bun.TOML.parse(await Bun.file(process.argv.at(-1)).text()).server?.bind !== "127.0.0.1:0") process.exit(1)' "$config" ||
        die "expected [server] bind = '127.0.0.1:0' in $config; not overwriting it"
fi

put() {
    no_link "$2"
    [[ -f $2 && -s $2 ]] || die "missing or empty: $2"
    mkdir -p "${3%/*}"
    install -m "$1" "$2" "$3"
}
git ls-files -z -- resources/ > "$work/tracked"
while IFS= read -r -d '' file; do
    put 644 "$file" "$work/$file"
done < "$work/tracked"
driver=$work/resources/agent-drivers/margatroid/assistant/dev
[[ -s $driver/main.lua ]] || die 'missing tracked Assistant driver'

# ui_plugin consumes ui/margatroid/dist directly; the two driver pages are resources.
for ui in margatroid driver subagent; do
    (cd "ui/$ui" && bun run build)
    [[ -s ui/$ui/dist/index.html ]] || die "missing $ui UI"
done
put 644 ui/driver/dist/index.html "$driver/ui/index.html"
put 644 ui/subagent/dist/index.html "$driver/subagent-ui/index.html"

export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
build=(cargo build --offline --locked --target-dir "$cargo_dir")
bins=(margatroid tool_runner shell-client mcp-client)
if [[ $profile == desktop ]]; then bins+=(margatroid-desktop); fi
for bin in "${bins[@]}"; do no_link "$cargo_dir/debug/$bin"; done
if [[ $profile == desktop ]]; then
    "${build[@]}" --manifest-path apps/desktop/Cargo.toml --features warudoo
    put 755 "$cargo_dir/debug/margatroid-desktop" "$work/bin/margatroid-desktop"
fi
"${build[@]}" -p margatroid --features margatroid/warudoo -p tool_plugin -p shell-client -p mcp-client --bins
# Source-mode desktop and tool_plugin resolve siblings of current_exe().
for bin in margatroid tool_runner shell-client; do
    put 755 "$cargo_dir/debug/$bin" "$work/bin/$bin"
done
put 755 "$landstrip" "$work/bin/landstrip"
# Bash tools use $MARGATROID_HOME/bin directly; wrappers prepend it to PATH.
for bin in shell-client landstrip; do
    put 755 "$work/bin/$bin" "$work/resources/bin/$bin"
done
put 755 "$cargo_dir/debug/mcp-client" "$work/resources/tools/margatroid/mcp-register/dev/bin/mcp-client"
inventory "$work" > "$work/.staged"

no_links_in "$out"
mkdir -p "$out/data"
if [[ ! -e $config ]]; then
    (set -C; printf "[server]\nbind = '127.0.0.1:0'\n" > "$config")
fi
if [[ -f $work/previous ]]; then
    inventory "$out" > "$work/current"
    cmp -s "$work/previous" "$work/current" || die 'output changed during build'
    cmp -s "$out/.staged" "$work/current" || die 'inventory changed during build'
    mkdir "$work/old"
    mv "$out/bin" "$out/resources" "$out/.staged" "$work/old/"
else
    for name in bin resources .staged; do
        [[ ! -e $out/$name ]] || die "unexpected output: $out/$name"
    done
fi
mv "$work/bin" "$work/resources" "$work/.staged" "$out/"
published=yes
echo "Prepared Warudoo $profile in $out"
