#!/usr/bin/env bash
set -euo pipefail

identity=${TOKEN_MONITOR_MAC_SIGN_IDENTITY--}
notary_profile=${TOKEN_MONITOR_MAC_NOTARY_PROFILE-}
if [[ "$identity" =~ ^[[:space:]]*$ ]] ||
  [[ -n "${TOKEN_MONITOR_MAC_NOTARY_PROFILE+x}" && "$notary_profile" =~ ^[[:space:]]*$ ]]; then
  printf '%s\n' 'Supply nonempty signing and notarization settings when using them.' >&2
  exit 1
fi

root=$(cd "$(dirname "$0")/../.." && pwd)
out=${1:-"$root/dist"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$root"
if [[ -n "$notary_profile" && "$identity" == '-' ]]; then
  printf '%s\n' 'Set a Developer ID Application identity for notarization.' >&2
  exit 1
fi

arch=$(uname -m)
case "$arch" in
  arm64)
    target=aarch64-apple-darwin
    scanner=tokscale-darwin-arm64
    pin=3eb05195fe3cbc59fad02040e233e320f7f90491bbfb21bb2995400b36569a5c
    ;;
  x86_64)
    target=x86_64-apple-darwin
    scanner=tokscale-darwin-x64
    pin=2abb15c1f2a044fdef06c90cc360db41281df9baa5ce301ccaf9046dd31bc077
    ;;
  *) printf 'Unsupported macOS architecture %s\n' "$arch" >&2; exit 1 ;;
esac
test "$(rustc -vV | sed -n 's/^host: //p')" = "$target"

pin_commit=8ec6738d3badd303a8ec74c15a70ece08afcea45
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bundle="$work/Token Monitor Rust.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
metadata="$work/metadata.json"
cargo metadata --locked --no-deps --format-version 1 > "$metadata"
version=$(python3 -c 'import json, sys; print(next(p["version"] for p in json.load(open(sys.argv[1]))["packages"] if p["name"] == "token-monitor-rust"))' "$metadata")
target_dir=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["target_directory"])' "$metadata")
resource="$bundle/Contents/Resources"
curl --fail --location --silent --show-error --retry 5 --retry-all-errors --max-time 150 \
  "https://github.com/Javis603/tokscale/releases/download/token-monitor-8ec6738d/$scanner" \
  --output "$resource/tokscale"
(cd "$resource" && printf '%s  tokscale\n' "$pin" > TOKSCALE.sha256 && shasum -a 256 --check TOKSCALE.sha256)
chmod 0755 "$resource/tokscale"
test "$(lipo -archs "$resource/tokscale")" = "$arch"
curl --fail --location --silent --show-error --retry 5 --retry-all-errors --max-time 150 \
  "https://codeload.github.com/Javis603/tokscale/zip/$pin_commit" --output "$work/tokscale-source.zip"
unzip -q "$work/tokscale-source.zip" -d "$work"
cp LICENSE "$resource/"
cp scripts/packaging/token-monitor-rust.icns "$resource/"
python3 scripts/windows_notices.py --target "$target" --output "$resource/THIRD-PARTY-NOTICES.txt" \
  --scanner-source "$work/tokscale-$pin_commit"

cargo build --locked --release --target "$target" --bin token-monitor-rust
exe="$bundle/Contents/MacOS/token-monitor-rust"
cp "$target_dir/$target/release/token-monitor-rust" "$exe"
test "$(lipo -archs "$exe")" = "$arch"

app_id=io.github.theminionooo.token-monitor-rust
sign=(codesign --force --sign "$identity")
group=
if [[ "$identity" != '-' ]]; then
  sign+=(--options runtime)
  if [[ -n "$notary_profile" ]]; then
    sign+=(--timestamp)
  fi
  "${sign[@]}" "$exe"
  signing_details=$(codesign --display --verbose=4 "$exe" 2>&1)
  if [[ -n "$notary_profile" ]] &&
    ! grep -q '^Authority=Developer ID Application:' <<< "$signing_details"; then
    printf '%s\n' 'The app is not signed with a Developer ID Application identity.' >&2
    exit 1
  fi
  team=$(sed -n 's/^TeamIdentifier=//p' <<< "$signing_details")
  if [[ ! "$team" =~ ^[A-Z0-9]{10}$ ]]; then
    printf 'Widget sharing needs a macOS signing identity with a Team ID.\n' >&2
    exit 1
  fi
  group="$team.$app_id.widget-data"
  "${sign[@]}" "$resource/tokscale"
  (cd "$resource" && shasum -a 256 tokscale > TOKSCALE.sha256)
fi

widget="$bundle/Contents/PlugIns/TokenMonitorRustWidget.appex"
frameworks="$bundle/Contents/Frameworks"
mkdir -p "$widget/Contents/MacOS" "$frameworks"
swift=(xcrun swiftc -sdk "$(xcrun --sdk macosx --show-sdk-path)" -target "$arch-apple-macosx14.0" -O -parse-as-library)
sources=native/macos/widget
widget_exe="$widget/Contents/MacOS/TokenMonitorRustWidget"
bridge="$frameworks/libTokenMonitorRustWidgetRefresh.dylib"
"${swift[@]}" -application-extension -module-name TokenMonitorRustWidget \
  "$sources/UsageSnapshot.swift" "$sources/UsageWidgetView.swift" "$sources/UsageWidget.swift" -o "$widget_exe"
"${swift[@]}" -emit-library -module-name TokenMonitorRustWidgetRefresh \
  "$sources/UsageSnapshot.swift" "$sources/WidgetRefresh.swift" -o "$bridge"
test "$(lipo -archs "$widget_exe")" = "$arch"
test "$(lipo -archs "$bridge")" = "$arch"

python3 - "$bundle/Contents/Info.plist" "$widget/Contents/Info.plist" \
  "$work" "$version" "$app_id" "$group" <<'PY'
import plistlib
import sys
from pathlib import Path

app_path, widget_path, work, version, app_id, group = sys.argv[1:]
short_version, _, prerelease = version.partition('-')
major, minor, patch = map(int, short_version.split('.'))
preview = prerelease.removeprefix('preview.') if prerelease.startswith('preview.') else ''
if preview and (not preview.isascii() or not preview.isdecimal() or not 1 <= int(preview) <= 98):
    raise SystemExit('The macOS preview build needs a numeric suffix from 1 to 98')
build = f'{major * 100 + minor + 1}.{patch}.{int(preview) if preview else 99}'
base = {
    'CFBundleDevelopmentRegion': 'en',
    'CFBundleDisplayName': 'Token Monitor Rust',
    'CFBundleName': 'Token Monitor Rust',
    'CFBundleShortVersionString': short_version,
    'CFBundleVersion': build,
}
app = dict(base, CFBundleExecutable='token-monitor-rust', CFBundleIdentifier=app_id,
           CFBundleIconFile='token-monitor-rust', CFBundlePackageType='APPL', LSMinimumSystemVersion='13.0', NSHighResolutionCapable=True)
widget = dict(base, CFBundleExecutable='TokenMonitorRustWidget', CFBundleIdentifier=app_id + '.widget',
              CFBundlePackageType='XPC!', LSMinimumSystemVersion='14.0',
              NSExtension={'NSExtensionPointIdentifier': 'com.apple.widgetkit-extension'})
app_entitlements = {}
if group:
    app['TokenMonitorRustWidgetGroup'] = group
    widget['TokenMonitorRustWidgetGroup'] = group
    app_entitlements['com.apple.security.application-groups'] = [group]
widget_entitlements = dict(app_entitlements)
widget_entitlements['com.apple.security.app-sandbox'] = True
for path, values in ((app_path, app), (widget_path, widget),
                     (Path(work) / 'widget-entitlements.plist', widget_entitlements),
                     (Path(work) / 'app-entitlements.plist', app_entitlements)):
    with open(path, 'wb') as manifest:
        plistlib.dump(values, manifest)
PY
plutil -lint "$bundle/Contents/Info.plist" "$widget/Contents/Info.plist"
"${sign[@]}" "$bridge"
"${sign[@]}" --entitlements "$work/widget-entitlements.plist" "$widget"
if [[ -n "$group" ]]; then
  "${sign[@]}" --entitlements "$work/app-entitlements.plist" "$bundle"
else
  "${sign[@]}" "$bundle"
fi
codesign --verify --deep --strict "$bundle"
(cd "$resource" && shasum -a 256 --check TOKSCALE.sha256)
suffix=
if [[ -n "$notary_profile" ]]; then
  suffix=-notarized
elif [[ "$identity" != '-' ]]; then
  suffix=-signed
fi
archive="token-monitor-rust-v$version$suffix-macos-$arch.zip"
ditto -c -k --keepParent "$bundle" "$work/$archive"
if [[ -n "$notary_profile" ]]; then
  xcrun notarytool submit "$work/$archive" --keychain-profile "$notary_profile" \
    --wait --output-format json > "$work/notary-result.json"
  python3 -c 'import json, sys; sys.exit(json.load(open(sys.argv[1]))["status"] != "Accepted")' "$work/notary-result.json"
  xcrun stapler staple "$bundle"
  xcrun stapler validate "$bundle"
  spctl --assess --type execute "$bundle"
  rm "$work/$archive"
  ditto -c -k --keepParent "$bundle" "$work/$archive"
fi
(cd "$work" && shasum -a 256 "$archive" > "$archive.sha256")
mv -f "$work/$archive" "$work/$archive.sha256" "$out/"
