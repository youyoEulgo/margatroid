#!/usr/bin/env bash
# Run on a disposable Ubuntu runner with a fresh checkout. Only the package
# manager runs as root in the container; makepkg must run unprivileged.
set -euo pipefail
cd "$(dirname "$0")/.."
docker run --rm -v "$PWD:/repo" -w /repo \
    -v "$(command -v bun):/usr/local/bin/bun:ro" \
    -e BUILD_UID="$(id -u)" archlinux:base-devel bash -euc '
        pacman -Syu --needed --noconfirm git rust gtk3 webkit2gtk-4.1 \
            libayatana-appindicator desktop-file-utils curl zstd
        useradd -m -u "$BUILD_UID" builder
        runuser -u builder -- env HOME=/home/builder bun ci/main.ts arch
    '
