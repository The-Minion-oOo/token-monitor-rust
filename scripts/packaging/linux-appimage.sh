#!/usr/bin/env bash
set -euo pipefail

signing_key=${TOKEN_MONITOR_LINUX_SIGN_KEY-}
if [[ -n "${TOKEN_MONITOR_LINUX_SIGN_KEY+x}" && ! "$signing_key" =~ ^([[:xdigit:]]{40}|[[:xdigit:]]{64})$ ]]; then
  printf '%s\n' 'Set a full OpenPGP signing key fingerprint.' >&2
  exit 1
fi

root=$(cd "$(dirname "$0")/../.." && pwd)
out=${1:-"$root/dist"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$root"

target=x86_64-unknown-linux-gnu
test "$(rustc -vV | sed -n 's/^host: //p')" = "$target"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
appdir="$work/Token Monitor Rust.AppDir"
bin="$appdir/usr/bin"
docs="$appdir/usr/share/doc/token-monitor-rust"
sources="$docs/appimage-runtime"
mkdir -p "$bin" "$sources"

fetch() {
  local url=$1 destination=$2 digest=$3
  curl --fail --location --silent --show-error --retry 5 --retry-all-errors --max-time 90 "$url" --output "$destination"
  printf '%s  %s\n' "$digest" "$destination" | sha256sum --check
}

scanner_commit=8ec6738d3badd303a8ec74c15a70ece08afcea45
scanner_sha=7ac738f38b6c53b9526d99cd44bde37e45e589d017cbb58d62b17205e933f6c0
fetch https://github.com/Javis603/tokscale/releases/download/token-monitor-8ec6738d/tokscale-linux-x64 \
  "$bin/tokscale" "$scanner_sha"
printf '%s  tokscale\n' "$scanner_sha" > "$docs/TOKSCALE.sha256"
chmod 0755 "$bin/tokscale"
curl --fail --location --silent --show-error --retry 5 --retry-all-errors --max-time 90 \
  "https://codeload.github.com/Javis603/tokscale/tar.gz/$scanner_commit" --output "$work/tokscale-source.tar.gz"
tar -xzf "$work/tokscale-source.tar.gz" -C "$work"
cp LICENSE "$docs/"
python3 scripts/windows_notices.py --target "$target" --output "$docs/THIRD-PARTY-NOTICES.txt" \
  --scanner-source "$work/tokscale-$scanner_commit"

tool="$work/appimagetool-x86_64.AppImage"
runtime="$work/runtime-x86_64"
fetch https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
  "$tool" ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
fetch https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
  "$runtime" 2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
chmod 0755 "$tool"

runtime_commit=dd6cebedcbddde9c82f89b011e8e1d40b6e43868
fetch "https://codeload.github.com/AppImage/type2-runtime/tar.gz/$runtime_commit" \
  "$sources/type2-runtime-20251108.tar.gz" f5fec23be76e50e2445ed2d018bac49b367490fc483c62c4637e99ec705d27ba
fetch https://github.com/libfuse/libfuse/releases/download/fuse-3.15.0/fuse-3.15.0.tar.xz \
  "$sources/fuse-3.15.0.tar.xz" 70589cfd5e1cff7ccd6ac91c86c01be340b227285c5e200baa284e401eea2ca0
fetch https://github.com/vasi/squashfuse/archive/0.5.2.tar.gz \
  "$sources/squashfuse-0.5.2.tar.gz" db0238c5981dabbd80ee09ae15387f390091668ca060a7bc38047912491443d3
fetch https://raw.githubusercontent.com/ifduyue/musl/v1.2.5/COPYRIGHT \
  "$sources/musl-COPYRIGHT.txt" f9bc4423732350eb0b3f7ed7e91d530298476f8fec0c6c427a1c04ade22655af
fetch https://raw.githubusercontent.com/madler/zlib/v1.3.1/LICENSE \
  "$sources/zlib-LICENSE.txt" 845efc77857d485d91fb3e0b884aaa929368c717ae8186b66fe1ed2495753243
fetch https://raw.githubusercontent.com/facebook/zstd/v1.5.6/LICENSE \
  "$sources/zstd-LICENSE.txt" 7055266497633c9025b777c78eb7235af13922117480ed5c674677adc381c9d8
fetch https://raw.githubusercontent.com/microsoft/mimalloc/v2.1.7/LICENSE \
  "$sources/mimalloc-LICENSE.txt" 19c99805e7a44a34b297a75d1edea9985e300066dfc024d5c99d4236d4573b5d
tar -xOzf "$sources/type2-runtime-20251108.tar.gz" "type2-runtime-$runtime_commit/LICENSE" > "$sources/type2-runtime-LICENSE.txt"
tar -xOzf "$sources/squashfuse-0.5.2.tar.gz" squashfuse-0.5.2/LICENSE > "$sources/squashfuse-LICENSE.txt"
tar -xOJf "$sources/fuse-3.15.0.tar.xz" fuse-3.15.0/LGPL2.txt > "$sources/libfuse-LGPL2.txt"
cp scripts/packaging/appimage-runtime.txt "$sources/README.txt"

cargo metadata --locked --no-deps --format-version 1 > "$work/metadata.json"
version=$(python3 -c 'import json, sys; print(next(p["version"] for p in json.load(open(sys.argv[1]))["packages"] if p["name"] == "token-monitor-rust"))' "$work/metadata.json")
target_dir=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["target_directory"])' "$work/metadata.json")
cargo build --locked --release --features linux-desktop --bin token-monitor-rust
cp "$target_dir/release/token-monitor-rust" "$bin/"
for executable in "$bin/token-monitor-rust" "$bin/tokscale" "$runtime"; do
  LC_ALL=C readelf -h "$executable" | grep -E 'Machine: +Advanced Micro Devices X86-64$'
done

cp scripts/packaging/appimage-launcher.sh "$appdir/AppRun"
chmod 0755 "$appdir/AppRun"
cat > "$appdir/token-monitor-rust.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Token Monitor Rust
Comment=Track local token usage and estimated cost
Exec=token-monitor-rust
Icon=token-monitor-rust
Categories=Utility;
Terminal=false
DESKTOP
cp scripts/packaging/token-monitor-rust.svg "$appdir/"
rsvg-convert --width=128 --height=128 "$appdir/token-monitor-rust.svg" --output "$appdir/.DirIcon"
desktop-file-validate "$appdir/token-monitor-rust.desktop"

archive="token-monitor-rust-v$version-linux-x86_64.AppImage"
if [[ -n "$signing_key" ]]; then
  archive="${archive%.AppImage}-signed.AppImage"
fi
env -u TARGET_APPIMAGE -u APPIMAGE_EXTRACT_AND_RUN -u NO_CLEANUP \
  TMPDIR="$work" ARCH=x86_64 VERSION="$version" "$tool" --appimage-extract-and-run \
  --no-appstream --runtime-file "$runtime" "$appdir" "$work/$archive"
LC_ALL=C readelf -SW "$runtime" > "$work/runtime-sections.txt"
python3 - "$runtime" "$work/$archive" "$work/runtime-sections.txt" <<'PY'
import re
import sys
from pathlib import Path

runtime, archive, sections = map(Path, sys.argv[1:])
original = runtime.read_bytes()
with archive.open('rb') as package:
    prefix = package.read(len(original))
section = re.search(r'\.digest_md5\s+\S+\s+\S+\s+([a-f0-9]+)\s+([a-f0-9]+)', sections.read_text())
if section is None:
    raise SystemExit('The runtime digest section is missing')
offset, size = (int(value, 16) for value in section.groups())
if (size != 16 or offset + size > len(original) or prefix[8:11] != b'AI\x02'
        or prefix[:offset] != original[:offset] or prefix[offset + size:] != original[offset + size:]):
    raise SystemExit('The packaged runtime changed outside its digest section')
PY
chmod 0755 "$work/$archive"
(cd "$work" && sha256sum "$archive" > "$archive.sha256")
artifacts=("$work/$archive" "$work/$archive.sha256")
if [[ -n "$signing_key" ]]; then
  signature="$work/$archive.asc"
  gpg --batch --local-user "$signing_key!" --armor --output "$signature" --detach-sign "$work/$archive"
  gpg --batch --status-fd 1 --verify "$signature" "$work/$archive" > "$work/signature.status"
  awk -v key="$signing_key" '$2 == "VALIDSIG" && toupper($3) == toupper(key) { valid = 1 } END { exit !valid }' "$work/signature.status"
  artifacts+=("$signature")
fi
mv -f "${artifacts[@]}" "$out/"
