#!/usr/bin/env bash
# Exercise the Unix installer against built assets, without touching the real HOME.
set -euo pipefail
cd "$(dirname "$0")/.."
unset MARGATROID_HOME MARGATROID_DATA
work=$(mktemp -d "$PWD/target/source-test.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
export HOME="$work/用户 home"
mkdir -p "$HOME"
./install.sh --skip-build --skip-landstrip
cmp target/release/margatroid "$HOME/.margatroid/bin/margatroid"
[[ ! -e $HOME/.local && ! -e $HOME/.profile && ! -e $HOME/.bashrc && ! -e $HOME/.zshrc ]]
[[ $(PATH="$HOME/.margatroid/bin:$PATH" margatroid --version) == 'Margatroid Nightly' ]]
mkdir -p "$HOME/.local/bin"
printf 'legacy\n' > "$HOME/.local/bin/margatroid"
MARGATROID_HOME="$work/custom" ./install.sh --skip-build --skip-landstrip
cmp target/release/margatroid "$work/custom/bin/margatroid"
[[ $(cat "$HOME/.local/bin/margatroid") == legacy && ! -e $HOME/.local/share ]]
echo 'PASS: isolated source install, custom root, legacy command preserved'
