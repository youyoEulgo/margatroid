#!/usr/bin/env bash
# Only install inside disposable containers. No host HOME or Docker socket mounts.
set -euo pipefail
cd "$(dirname "$0")/../target/dist"
check='test -x /usr/bin/margatroid-desktop
       test -s /usr/share/applications/Margatroid.desktop
       test -s /usr/share/icons/hicolor/512x512/apps/Margatroid.png
       test -x /opt/margatroid/bin/margatroid-server
       test -x /opt/margatroid/bin/landstrip
       test -s /opt/margatroid/licenses/Frontend.txt
       test -s /opt/margatroid/licenses/Rust.txt
       test -s /opt/margatroid/licenses/landstrip-0.22.5-source.tar.gz
       test -s /opt/margatroid/licenses/landstrip-crates.tar.gz
       test -x /usr/bin/margatroid
       /usr/bin/margatroid --version | grep -Fx "Margatroid Nightly"
       ldd /opt/margatroid/Margatroid > /tmp/linked
       if grep -q "not found" /tmp/linked; then cat /tmp/linked; exit 1; fi'
found=0
for file in Margatroid-nightly-linux-x64.{deb,rpm} margatroid-nightly-*-x86_64.pkg.tar.zst; do
    [[ -f $file ]] || continue
    found=1
    sha256sum -c "$file.sha256"
    case $file in
        *.pkg.tar.zst) image=archlinux:base; install='pacman -Syu --noconfirm && pacman -U --noconfirm /test.pkg.tar.zst'; remove='pacman -R --noconfirm margatroid-nightly' ;;
        *.deb) image=ubuntu:24.04; install='apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends /test.deb'; remove='apt-get remove -y margatroid-nightly' ;;
        *.rpm) image=fedora:43; install='dnf install -y --setopt=install_weak_deps=False /test.rpm'; remove='dnf remove -y margatroid-nightly' ;;
    esac
    suffix=${file##*.}
    if [[ $file == *.pkg.tar.zst ]]; then suffix=pkg.tar.zst; fi
    docker run --rm -v "$PWD/$file:/test.$suffix:ro" "$image" bash -euo pipefail -c "
        $install
        $check
        $remove
        test ! -e /opt/margatroid/Margatroid
        test ! -e /usr/bin/margatroid
        test ! -e /usr/bin/margatroid-desktop"
done
[[ $found == 1 ]] || { echo "No Linux package to verify" >&2; exit 1; }
