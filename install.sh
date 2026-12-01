#!/usr/bin/env bash
set -euo pipefail

PROJECT_ROOT="$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
LANDSTRIP_VERSION=0.22.5
SKIP_BUILD=0
SKIP_LANDSTRIP=0
UPDATE_RESOURCES=0
WORK_DIR=''
STAGING=''
STAGING_PARENT=''

fail() { printf 'margatroid installer: %s\n' "$*" >&2; exit 1; }
while (($#)); do
    case "$1" in
        --skip-build) SKIP_BUILD=1 ;;
        --skip-landstrip) SKIP_LANDSTRIP=1 ;;
        --update-resources) UPDATE_RESOURCES=1 ;;
        *) printf 'Unknown option: %s\n' "$1" >&2; exit 2 ;;
    esac
    shift
done

normalize_absolute() {
    local remaining="$1" result='' component
    [[ "$remaining" == /* ]] || fail 'MARGATROID_HOME must be an absolute path'
    remaining=${remaining#/}
    while [[ -n "$remaining" ]]; do
        component=${remaining%%/*}
        if [[ "$remaining" == */* ]]; then remaining=${remaining#*/}; else remaining=''; fi
        case "$component" in
            ''|.) ;;
            ..) result=${result%/*} ;;
            *) result="$result/$component" ;;
        esac
    done
    printf '%s\n' "${result:-/}"
}
if [[ ${MARGATROID_HOME+x} ]]; then
    DATA_ROOT=$(normalize_absolute "$MARGATROID_HOME")
else
    [[ -n ${HOME:-} ]] || fail 'HOME is not set'
    DATA_ROOT=$(normalize_absolute "$HOME/.margatroid")
fi
[[ "$DATA_ROOT" != / ]] || fail 'MARGATROID_HOME must identify an application directory'
BIN_DIR="$DATA_ROOT/bin"
[[ -n ${HOME:-} ]] || fail 'HOME is not set'
COMMAND_BIN_DIR=$(normalize_absolute "$HOME/.local/bin")

reject_symlinks() {
    local path="$1"
    while :; do
        [[ ! -L "$path" ]] || fail "Refusing symlinked installation path: $path"
        [[ "$path" != / ]] || break
        path=${path%/*}
        [[ -n "$path" ]] || path=/
    done
}
check_destination() {
    local target="$1"
    case "$target" in
        "$DATA_ROOT"|"$DATA_ROOT"/*|"$COMMAND_BIN_DIR"|"$COMMAND_BIN_DIR/margatroid") ;;
        *) fail 'Installation target escapes permitted directories' ;;
    esac
    reject_symlinks "$target"
}
make_directory() {
    check_destination "$1"
    mkdir -p -- "$1"
    [[ "$(CDPATH='' cd -- "$1" && pwd -P)" == "$1" ]] || fail "Unexpected installation directory: $1"
}
cleanup() {
    if [[ -n "$STAGING" ]]; then
        case "$STAGING" in "$STAGING_PARENT"/.margatroid-install.*)
            if [[ "$STAGING_PARENT" == "$DATA_ROOT"/* || "$STAGING_PARENT" == "$COMMAND_BIN_DIR" ]]; then
                [[ ! -L "$STAGING" ]] && rm -f -- "$STAGING"
            fi
            ;;
        esac
    fi
    if [[ -n "$WORK_DIR" ]]; then
        case "$WORK_DIR" in "$TEMP_PARENT"/margatroid-installer.*)
            [[ "$WORK_DIR" != "$TEMP_PARENT" && ! -L "$WORK_DIR" ]] && rm -rf -- "$WORK_DIR"
            ;;
        esac
    fi
    return 0
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

install_file() {
    local source="$1" target="$2" mode="$3" parent
    [[ -f "$source" && ! -L "$source" ]] || fail "Expected regular source file: $source"
    check_destination "$target"
    [[ ! -e "$target" || -f "$target" ]] || fail "Installation target is not a regular file: $target"
    parent=${target%/*}
    make_directory "$parent"
    STAGING_PARENT=$parent
    STAGING=$(mktemp "$parent/.margatroid-install.XXXXXX")
    cp -- "$source" "$STAGING"
    if [[ "$mode" == executable ]]; then chmod 755 "$STAGING"; else chmod "$mode" "$STAGING"; fi
    check_destination "$target"
    [[ "${STAGING%/*}" == "$parent" && "$(CDPATH='' cd -- "$parent" && pwd -P)" == "$parent" ]] || fail 'Unexpected staging path'
    mv -f -- "$STAGING" "$target"
    STAGING=''
}
copy_resources() {
    local source="$1" destination="$2" entry target
    [[ -d "$source" && ! -L "$source" ]] || fail "Expected resource directory: $source"
    make_directory "$destination"
    for entry in "$source"/*; do
        [[ -e "$entry" || -L "$entry" ]] || continue
        [[ ! -L "$entry" ]] || fail "Refusing source symlink: $entry"
        target="$destination/${entry##*/}"
        check_destination "$target"
        if [[ -d "$entry" ]]; then
            copy_resources "$entry" "$target"
        elif [[ -f "$entry" ]]; then
            if [[ -e "$target" && "$UPDATE_RESOURCES" == 0 ]]; then continue; fi
            # Keep ordinary resource permission bits during atomic replacement.
            install_file "$entry" "$target" "$(file_mode "$entry")"
        fi
    done
}
file_mode() {
    local mode
    case "$PLATFORM" in
        linux) mode=$(stat -c '%a' -- "$1") ;;
        darwin) mode=$(stat -f '%Lp' "$1") ;;
    esac
    printf '%o\n' "$((8#$mode & 0777))"
}
matching_landstrip() {
    local output
    [[ -x "$BIN_DIR/landstrip" ]] || return 1
    output=$("$BIN_DIR/landstrip" --version 2>/dev/null) || return 1
    [[ "$output" == "landstrip $LANDSTRIP_VERSION" ]]
}

case "$(uname -s)" in
    Linux) PLATFORM=linux ;;
    Darwin) PLATFORM=darwin ;;
    *) fail 'This installer supports Linux and macOS' ;;
esac
reject_symlinks "$DATA_ROOT"
check_destination "$COMMAND_BIN_DIR/margatroid"
if (( ! SKIP_BUILD )); then
    command -v cargo >/dev/null || fail 'Install the Rust toolchain first'
    printf 'Building Margatroid...\n'
    (cd -- "$PROJECT_ROOT" && cargo build --locked --release -p margatroid -p tool_plugin -p shell-client -p mcp-client --bins)
fi
for binary in margatroid tool_runner shell-client mcp-client; do
    [[ -f "$PROJECT_ROOT/target/release/$binary" && -x "$PROJECT_ROOT/target/release/$binary" ]] || fail "Missing executable build: $binary"
done
for entry in ui/dist/index.html resources/agent-drivers/margatroid/assistant/dev/ui/index.html resources/agent-drivers/margatroid/assistant/dev/subagent-ui/index.html; do
    [[ -f "$PROJECT_ROOT/$entry" ]] || fail "Missing precompiled UI: $entry"
done
# Validate destination paths before downloading or writing any installed files.
for directory in bin workspaces agent-drivers prompts sandboxes tools; do check_destination "$DATA_ROOT/$directory"; done

if (( ! SKIP_LANDSTRIP )); then
    reject_symlinks "$BIN_DIR/landstrip"
    if matching_landstrip; then
        printf 'Landstrip %s already installed at %s; skipping download and installation.\n' "$LANDSTRIP_VERSION" "$BIN_DIR/landstrip"
    else
        command -v curl >/dev/null || fail 'curl is required to download Landstrip'
        command -v tar >/dev/null || fail 'tar is required to extract Landstrip'
        if command -v sha256sum >/dev/null; then HASH_COMMAND=sha256sum
        elif command -v shasum >/dev/null; then HASH_COMMAND=shasum
        else fail 'sha256sum or shasum is required to verify Landstrip'; fi
        case "$(uname -m)" in
            x86_64|amd64) ARCH=x64 ;;
            aarch64|arm64) ARCH=arm64 ;;
            *) fail 'Unsupported Landstrip architecture; use --skip-landstrip' ;;
        esac
        TEMP_PARENT="$(CDPATH='' cd -- "${TMPDIR:-/tmp}" && pwd -P)"
        WORK_DIR=$(mktemp -d "$TEMP_PARENT/margatroid-installer.XXXXXX")
        ASSET="landstrip-$LANDSTRIP_VERSION-$PLATFORM-$ARCH.tar.gz"
        ASSET_URL="https://github.com/landstrip/landstrip/releases/download/$LANDSTRIP_VERSION/$ASSET"
        printf 'Downloading and verifying Landstrip %s...\n' "$LANDSTRIP_VERSION"
        curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --connect-timeout 30 --max-time 120 \
            "$ASSET_URL.sha256" -o "$WORK_DIR/checksum"
        DIGEST=''
        CHECKSUM_NAME=''
        read -r DIGEST CHECKSUM_NAME < "$WORK_DIR/checksum" || [[ -n "$DIGEST" ]]
        CHECKSUM_NAME=${CHECKSUM_NAME#\*}
        [[ ${#DIGEST} == 64 && "$DIGEST" != *[!0-9a-f]* && "$CHECKSUM_NAME" == "$ASSET" ]] || fail 'Invalid release SHA256 or asset name'
        curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --connect-timeout 30 --max-time 120 \
            "$ASSET_URL" -o "$WORK_DIR/landstrip.tar.gz"
        if [[ "$HASH_COMMAND" == sha256sum ]]; then ACTUAL_DIGEST=$(sha256sum "$WORK_DIR/landstrip.tar.gz")
        else ACTUAL_DIGEST=$(shasum -a 256 "$WORK_DIR/landstrip.tar.gz"); fi
        ACTUAL_DIGEST=${ACTUAL_DIGEST%% *}
        [[ "$ACTUAL_DIGEST" == "$DIGEST" ]] || fail 'Landstrip SHA256 mismatch'
        tar -tzf "$WORK_DIR/landstrip.tar.gz" > "$WORK_DIR/members.txt"
        tar -tvzf "$WORK_DIR/landstrip.tar.gz" > "$WORK_DIR/member-types.txt"
        while IFS= read -r entry; do
            case "$entry" in -*|d*) ;; *) fail 'Release archive contains a non-regular entry' ;; esac
        done < "$WORK_DIR/member-types.txt"
        EXECUTABLE_ENTRY=''
        while IFS= read -r entry; do
            case "$entry" in /*|-*|../*|*/../*|*/..|..) fail 'Unsafe release archive path' ;; esac
            if [[ "${entry##*/}" == landstrip ]]; then
                [[ -z "$EXECUTABLE_ENTRY" ]] || fail 'Multiple release executables'
                EXECUTABLE_ENTRY=$entry
            fi
        done < "$WORK_DIR/members.txt"
        [[ -n "$EXECUTABLE_ENTRY" ]] || fail 'Release has no Landstrip executable'
        TYPE=$(tar -tvzf "$WORK_DIR/landstrip.tar.gz" -- "$EXECUTABLE_ENTRY")
        [[ "$TYPE" == -* && "$TYPE" != *$'\n'* ]] || fail 'Landstrip archive entry must be one regular file'
        tar -xOzf "$WORK_DIR/landstrip.tar.gz" -- "$EXECUTABLE_ENTRY" > "$WORK_DIR/landstrip"
        install_file "$WORK_DIR/landstrip" "$BIN_DIR/landstrip" executable
        matching_landstrip || fail 'Installed Landstrip version validation failed'
        if [[ "$PLATFORM" == linux ]]; then "$BIN_DIR/landstrip" doctor --backend container
        else "$BIN_DIR/landstrip" doctor; fi
    fi
fi

printf 'Installing executables and resources...\n'
make_directory "$BIN_DIR"
install_file "$PROJECT_ROOT/target/release/margatroid" "$COMMAND_BIN_DIR/margatroid" executable
for binary in tool_runner shell-client; do
    install_file "$PROJECT_ROOT/target/release/$binary" "$BIN_DIR/$binary" executable
done
shopt -s dotglob nullglob
for directory in agent-drivers prompts sandboxes tools; do
    copy_resources "$PROJECT_ROOT/resources/$directory" "$DATA_ROOT/$directory"
done
install_file "$PROJECT_ROOT/target/release/mcp-client" "$DATA_ROOT/tools/margatroid/mcp-register/dev/bin/mcp-client" executable
make_directory "$DATA_ROOT/workspaces"
printf 'Installation complete. Start %s/margatroid\n' "$COMMAND_BIN_DIR"
