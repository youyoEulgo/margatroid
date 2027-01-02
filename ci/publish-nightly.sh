#!/usr/bin/env bash
set -euo pipefail
notes="$PWD/ci/nightly.md"
cd target/nightly
packages=(
    Margatroid-nightly-linux-x64.deb
    Margatroid-nightly-linux-x64.rpm
    Margatroid-nightly-macos-arm64.dmg
    Margatroid-nightly-windows-x64-setup.exe
    margatroid-nightly-0.nightly-1-x86_64.pkg.tar.zst
)
: > SHA256SUMS
for file in "${packages[@]}"; do
    sum=$(sha256sum "$file")
    if [[ ! -s $file || $sum != "$(cat "$file.sha256")" ]]; then
        echo "Missing or invalid package: $file" >&2
        exit 1
    fi
    echo "$sum" >> SHA256SUMS
done

repo="repos/${GH_REPO}"
head=$(gh api "$repo/git/ref/${GITHUB_REF#refs/}" --jq .object.sha)
if [[ $head != "$GITHUB_SHA" ]]; then
    echo 'Branch has moved; skipping this build.'
    exit 0
fi
files=("${packages[@]}" SHA256SUMS)
options=(--title 'Margatroid Nightly' --notes-file "$notes" --prerelease --latest=false)
if ! gh release view nightly --json isPrerelease,isDraft > release.json; then
    gh release create nightly --target "$GITHUB_SHA" "${options[@]}" "${files[@]}"
    exit 0
fi
jq -e '.isPrerelease and (.isDraft | not)' release.json >/dev/null

# Keep the current downloads available until every new upload is verified.
for file in "${files[@]}"; do ln "$file" "next-$file"; done
gh release upload nightly --clobber "${files[@]/#/next-}"
gh api "$repo/releases/tags/nightly" --jq '.assets' > assets.json
for file in "${files[@]}"; do
    sum=$(sha256sum "$file")
    jq -e --arg name "next-$file" --arg digest "sha256:${sum%% *}" \
        'any(.[]; .name == $name and .state == "uploaded" and .digest == $digest)' assets.json >/dev/null
done

asset_id() { jq -r --arg name "$1" '.[] | select(.name == $name) | .id' assets.json; }
rename_asset() { gh api --silent -X PATCH "$repo/releases/assets/$1" -f name="$2"; }
for file in "${files[@]}"; do
    old=$(asset_id "$file")
    backup=$(asset_id "prev-$file")
    # A retry may find a backup left by an interrupted swap.
    if [[ -n $old ]]; then
        if [[ -n $backup ]]; then gh api -X DELETE "$repo/releases/assets/$backup"; fi
        rename_asset "$old" "prev-$file"
        backup=$old
    fi
    if ! rename_asset "$(asset_id "next-$file")" "$file"; then
        if [[ -n $backup ]]; then rename_asset "$backup" "$file"; fi
        exit 1
    fi
    if [[ -n $backup ]]; then gh api -X DELETE "$repo/releases/assets/$backup"; fi
done
gh api --silent -X PATCH "$repo/git/refs/tags/nightly" -f sha="$GITHUB_SHA" -F force=true
gh release edit nightly "${options[@]}"
