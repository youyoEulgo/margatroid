#!/bin/sh
set -eu

export PATH="${MARGATROID_HOME:?MARGATROID_HOME is required}/bin${PATH:+:$PATH}"

resource_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)

# Keep application data private while allowing executables and tool resources.
app_home_yaml=$(printf '%s' "$MARGATROID_HOME" | sed "s/'/''/g")

case "$(uname -s)" in
    Linux)
        set -- landstrip run --backend container -p "$resource_dir/policy.json" -p /dev/fd/3 --policy-format yaml -- "$@"
        ;;
    Darwin)
        set -- landstrip run -p "$resource_dir/policy.json" -p /dev/fd/3 --policy-format yaml -- "$@"
        ;;
    *)
        printf 'Unsupported platform: %s\n' "$(uname -s)" >&2
        exit 1
        ;;
esac

exec "$@" 3<<POLICY
filesystem:
  denyRead:
    - literal: '$app_home_yaml'
  allowRead:
    - literal: '$app_home_yaml/bin'
    - literal: '$app_home_yaml/tools'
POLICY
