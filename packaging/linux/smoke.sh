#!/usr/bin/env bash
# Test the local build without connecting to a user's running service.
set -euo pipefail
cd -- "$(dirname -- "$0")/../../target/dist"
name=Margatroid-nightly-linux-x64.tar.zst
sha256sum -c "$name.sha256"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/测试 目录"
tar --zstd -xf "$name" -C "$tmp/测试 目录"
app="$tmp/测试 目录/Margatroid"
bun ../../packaging/licenses.ts --verify "$app"
unset MARGATROID_HOME MARGATROID_DATA
export HOME="$tmp/home" XDG_DATA_HOME="$tmp/用户 数据"
data=$XDG_DATA_HOME/margatroid
mkdir -p "$data" "$HOME"
printf '[server]\nbind = "127.0.0.1:0"\n' > "$data/config.toml"
for exe in Margatroid bin/{landstrip,margatroid-server,shell-client,tool_runner} tools/margatroid/mcp-register/dev/bin/mcp-client; do
    test -x "$app/$exe"
done
for ui in ui subagent-ui; do
    test -s "$app/agent-drivers/margatroid/assistant/dev/$ui/index.html"
done
LC_ALL=C ldd "$app/Margatroid" > "$tmp/linked"
if LC_ALL=C grep -q 'not found' "$tmp/linked"; then cat "$tmp/linked"; exit 1; fi
coproc SERVER { exec "$app/bin/margatroid-server" --desktop-parent; }
pid=$SERVER_PID
read -r -t 15 ready addr <&"${SERVER[0]}"
[[ $ready == MARGATROID_READY && $addr =~ ^127\.0\.0\.1:[0-9]+$ ]]
curl --noproxy '*' -fsS --max-time 5 "http://$addr/" -o "$tmp/web.html"
grep -qi '<html' "$tmp/web.html"
input=${SERVER[1]}
exec {input}>&-
wait "$pid"
[[ -d $data/workspaces && -f $data/models.toml && ! -e $app/workspaces && ! -e $HOME/.margatroid ]]
echo 'PASS: checksum, bundle, XDG data, local WebUI and shutdown'
