#!/bin/sh
set -eu

export PATH="${MARGATROID_HOME:?MARGATROID_HOME is required}/bin${PATH:+:$PATH}"

resource_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)

case "$(uname -s)" in
    Linux)
        exec landstrip run --backend container -p "$resource_dir/policy.json" -- "$@"
        ;;
    Darwin)
        exec landstrip run -p "$resource_dir/policy.json" -- "$@"
        ;;
    *)
        printf 'Unsupported platform: %s\n' "$(uname -s)" >&2
        exit 1
        ;;
esac
