#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
out=${1:-"$root/dist"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$root"

arch=$(uname -m)
case "$arch" in
  arm64)
    target=aarch64-apple-darwin
    scanner=tokscale-darwin-arm64
    pin=6e7d93ee932dc96426daebd2318ebd7fdfb9f095b7c1bb3ce91446375f361f1b
    ;;
  x86_64)
    target=x86_64-apple-darwin
    scanner=tokscale-darwin-x64
    pin=b19fc47861d9c3f8f5b75194ed7aa148dea32e30c5cfd6ec4d2959dde0f1980b
    ;;
  *) printf 'Unsupported macOS architecture %s\n' "$arch" >&2; exit 1 ;;
esac
test "$(rustc -vV | sed -n 's/^host: //p')" = "$target"

pin_commit=f939029b4bc8f48412127890c1b9297b83024a26
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bundle="$work/Token Monitor Rust.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
metadata="$work/metadata.json"
cargo metadata --locked --no-deps --format-version 1 > "$metadata"
version=$(python3 -c 'import json, sys; print(next(p["version"] for p in json.load(open(sys.argv[1]))["packages"] if p["name"] == "token-monitor-rust"))' "$metadata")
target_dir=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["target_directory"])' "$metadata")
resource="$bundle/Contents/Resources"
curl --fail --location --silent --show-error \
  "https://github.com/Javis603/tokscale/releases/download/token-monitor-f939029b/$scanner" \
  --output "$resource/tokscale"
(cd "$resource" && printf '%s  tokscale\n' "$pin" > TOKSCALE.sha256 && shasum -a 256 --check TOKSCALE.sha256)
chmod 0755 "$resource/tokscale"
test "$(lipo -archs "$resource/tokscale")" = "$arch"
curl --fail --location --silent --show-error \
  "https://codeload.github.com/Javis603/tokscale/zip/$pin_commit" --output "$work/tokscale-source.zip"
unzip -q "$work/tokscale-source.zip" -d "$work"
python3 scripts/windows_notices.py --target "$target" --output "$resource/THIRD-PARTY-NOTICES.txt" \
  --scanner-source "$work/tokscale-$pin_commit"

cargo build --locked --release --target "$target" --bin token-monitor-rust
exe="$bundle/Contents/MacOS/token-monitor-rust"
cp "$target_dir/$target/release/token-monitor-rust" "$exe"
test "$(lipo -archs "$exe")" = "$arch"

python3 - "$bundle/Contents/Info.plist" "$version" <<'PY'
import plistlib
import sys

path, version = sys.argv[1:]
with open(path, 'wb') as manifest:
    plistlib.dump({
        'CFBundleDevelopmentRegion': 'en',
        'CFBundleDisplayName': 'Token Monitor Rust',
        'CFBundleExecutable': 'token-monitor-rust',
        'CFBundleIdentifier': 'io.github.theminionooo.token-monitor-rust',
        'CFBundleName': 'Token Monitor Rust',
        'CFBundlePackageType': 'APPL',
        'CFBundleShortVersionString': version.split('-', 1)[0],
        'CFBundleVersion': '1',
        'LSMinimumSystemVersion': '13.0',
        'NSHighResolutionCapable': True,
    }, manifest)
PY
plutil -lint "$bundle/Contents/Info.plist"
codesign --force --sign - "$bundle"
codesign --verify --strict "$bundle"
(cd "$resource" && shasum -a 256 --check TOKSCALE.sha256)
archive="token-monitor-rust-v$version-macos-$arch.zip"
ditto -c -k --keepParent "$bundle" "$work/$archive"
(cd "$work" && shasum -a 256 "$archive" > "$archive.sha256")
mv -f "$work/$archive" "$work/$archive.sha256" "$out/"
