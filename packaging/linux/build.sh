#!/usr/bin/env bash
# Local Linux desktop snapshot. Never run the source installer against user data.
set -euo pipefail
cd -- "$(dirname -- "$0")/../.."
[[ $(uname -sm) == 'Linux x86_64' ]] || { echo 'Requires Linux x86_64' >&2; exit 1; }
pkg-config --exists gtk+-3.0 webkit2gtk-4.1 || { echo 'Missing GTK3 or WebKitGTK 4.1' >&2; exit 1; }
mkdir -p target/dist
work=$(mktemp -d "$PWD/target/linux-build.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
app=$work/Margatroid
bash packaging/stage-unix.sh "$app" "$work"
name=Margatroid-nightly-linux-x64.tar.zst
(cd "$work" && tar --zstd --owner=0 --group=0 -cf "$name" Margatroid && sha256sum "$name" > "$name.sha256")
mv -- "$work/$name" "$work/$name.sha256" target/dist/
echo "Built target/dist/$name"
