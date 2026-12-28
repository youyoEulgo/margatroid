#!/usr/bin/env bash
# Repackage the same tested payload for Ubuntu 24.04 and Fedora.
set -euo pipefail
cd -- "$(dirname -- "$0")/../.."
case ${1:-} in deb|rpm) format=$1 ;; *) exit 2 ;; esac
archive=Margatroid-nightly-linux-x64.tar.zst
(cd target/dist && sha256sum -c "$archive.sha256")
work=$(mktemp -d "$PWD/target/native.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
tar --zstd -xf "target/dist/$archive" -C "$work"
cp packaging/linux/common/{Margatroid.desktop,margatroid,margatroid-desktop} "$work/"
cp packaging/linux/nfpm.yaml "$work/"
name=Margatroid-nightly-linux-x64.$format
(
    cd "$work"
    # Never advertise an Arch-built binary as usable with an older libc.
    glibc=$(LC_ALL=C readelf --version-info Margatroid/{Margatroid,bin/*,tools/margatroid/mcp-register/dev/bin/mcp-client} |
        grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' | sort -Vu | tail -1)
    echo "Required $glibc"
    sed -i "s/@GLIBC@/${glibc#GLIBC_}/g" nfpm.yaml
    "${NFPM:-nfpm}" package --packager "$format" --target "$name"
    mkdir extracted
    if [[ $format == deb ]]; then
        bsdtar -xOf "$name" data.tar.gz | bsdtar -xf - -C extracted
    else
        bsdtar -xf "$name" -C extracted
    fi
    diff -qr Margatroid extracted/opt/margatroid
    for file in Margatroid bin/{landstrip,shell-client,tool_runner,margatroid-server} tools/margatroid/mcp-register/dev/bin/mcp-client; do
        test -x "extracted/opt/margatroid/$file"
    done
    cmp margatroid extracted/usr/bin/margatroid
    test -x extracted/usr/bin/margatroid
    test -x extracted/usr/bin/margatroid-desktop
    desktop-file-validate extracted/usr/share/applications/Margatroid.desktop
    cmp Margatroid/icon.png extracted/usr/share/icons/hicolor/512x512/apps/Margatroid.png
    sha256sum "$name" > "$name.sha256"
)
mv "$work/$name"{,.sha256} target/dist/
