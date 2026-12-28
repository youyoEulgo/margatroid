#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "$0")/../../.."
case "$*" in
    '') packaging/linux/build.sh ;;
    --repack) ;; # Use the previously built local Linux snapshot.
    *) echo 'usage: packaging/linux/arch/build.sh [--repack]' >&2; exit 2 ;;
esac
packaging/linux/smoke.sh
desktop-file-validate packaging/linux/common/Margatroid.desktop
work=$(mktemp -d "$PWD/target/arch-build.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
archive=Margatroid-nightly-linux-x64.tar.zst
read -r MARGATROID_ARCHIVE_SHA256 _ < "target/dist/$archive.sha256"
export MARGATROID_ARCHIVE_SHA256
cp -- "target/dist/$archive" packaging/linux/arch/PKGBUILD packaging/linux/common/{Margatroid.desktop,margatroid,margatroid-desktop} NOTICE "$work/"
cp vendor/vt100/LICENSE "$work/LICENSE.vt100"
(
    cd "$work"
    export PKGDEST=$work SRCDEST=$work BUILDDIR=$work PKGEXT=.pkg.tar.zst
    makepkg --nosign --noconfirm
    packages=(*.pkg.tar.zst)
    [[ ${#packages[@]} == 1 && -f ${packages[0]} ]]
    pacman -Qp "${packages[0]}"
    mkdir extracted
    bsdtar -xf "${packages[0]}" -C extracted
    bsdtar -xf "$archive"
    diff -qr Margatroid extracted/opt/margatroid
    cmp margatroid extracted/usr/bin/margatroid
    test -x extracted/usr/bin/margatroid
    test -x extracted/usr/bin/margatroid-desktop
    test -x extracted/opt/margatroid/bin/margatroid-server
    test -x extracted/opt/margatroid/bin/landstrip
    sha256sum "${packages[0]}" > "${packages[0]}.sha256"
)
mv "$work"/*.pkg.tar.zst{,.sha256} target/dist/
