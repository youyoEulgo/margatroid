#!/usr/bin/env bash
# Local ad-hoc Nightly, not Developer ID signed or notarized.
set -euo pipefail
cd "$(dirname "$0")/../.."
case "$(uname -sm):${1:-}" in
    'Darwin arm64:arm64'|'Darwin x86_64:x64') ;;
    *) echo 'Use bun ci/main.ts dmg with native macOS Bun' >&2; exit 1 ;;
esac
mkdir -p target/dist
work=$(mktemp -d "$PWD/target/dmg-build.XXXXXXXX")
mount=$work/mounted
mounted=0
cleanup() {
    if [[ $mounted == 1 ]]; then
        hdiutil detach "$mount" || return 1
    fi
    rm -rf "$work"
}
trap cleanup EXIT
name=Margatroid-nightly-macos-$1.dmg
app=$work/image/Margatroid.app
res=$app/Contents/Resources
mkdir -p "$app/Contents/MacOS" "$work/App.iconset" "$mount"
bash packaging/stage-unix.sh "$res" "$work"
mv "$res/Margatroid" "$app/Contents/MacOS/Margatroid"
install -m 644 packaging/macos/Info.plist "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
for size in 16 32 128 256 512; do
    for factor in 1 2; do
        suffix=''
        if [[ $factor == 2 ]]; then suffix='@2x'; fi
        pixels=$((size * factor))
        sips -z "$pixels" "$pixels" apps/desktop/icons/1024.png --out "$work/App.iconset/icon_${size}x${size}${suffix}.png" >/dev/null
    done
done
iconutil -c icns "$work/App.iconset" -o "$res/Margatroid.icns"
# Xcode 16 treats every argument after -verify_arch as an architecture.
arch=$(uname -m)
for helper in "$res"/bin/* "$res/tools/margatroid/mcp-register/dev/bin/mcp-client"; do
    lipo "$helper" -verify_arch "$arch"
    codesign --force --sign - "$helper"
done
lipo "$app/Contents/MacOS/Margatroid" -verify_arch "$arch"
codesign --force --sign - "$app"
ln -s /Applications "$work/image/Applications"
hdiutil create -volname 'Margatroid Nightly' -srcfolder "$work/image" -format UDZO -fs HFS+ "$work/$name"
hdiutil verify "$work/$name"
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$mount" "$work/$name"
mounted=1
test "$(readlink "$mount/Applications")" = /Applications
# Simulate drag installation in an isolated, non-ASCII directory, never /Applications.
copy=$work/'测试 Applications'/Margatroid.app
mkdir -p "$(dirname "$copy")"
ditto "$mount/Margatroid.app" "$copy"
hdiutil detach "$mount"
mounted=0
codesign --verify --deep --strict "$copy"
bun packaging/macos/smoke.ts "$copy" "$work/home"
(cd "$work" && shasum -a 256 "$name" > "$name.sha256")
mv "$work/$name" "$work/$name.sha256" target/dist/
