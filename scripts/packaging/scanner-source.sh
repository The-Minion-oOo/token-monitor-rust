#!/usr/bin/env bash
# scanner-source.sh COMMIT FOLDER: fetches the source of the scanner for its license texts.
# Git checks every file against the commit, so this needs no checksum of its own.
set -euo pipefail
git init --quiet "$2"
for attempt in 1 2 3 4 5; do
  if git -C "$2" fetch --quiet --depth 1 https://github.com/Javis603/tokscale "$1"; then
    break
  fi
  [[ $attempt != 5 ]]
  sleep 5
done
git -C "$2" checkout --quiet "$1"
