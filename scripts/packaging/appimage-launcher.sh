#!/bin/sh
set -eu

directory=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
if [ ! "${APPDIR:-}" -ef "$directory" ]; then
    unset APPIMAGE
fi
export APPDIR="$directory"
exec "$APPDIR/usr/bin/token-monitor-rust" "$@"
