#!/usr/bin/env bash
set -euo pipefail

# Packages the compiled aarch64-apple-ios horizon-client binary into an
# unsigned .ipa ready for free sideloading (SideStore / AltStore / Sideloadly / TrollStore).
BIN="${1:?usage: build_ipa.sh <path-to-horizon-client-ios-binary> <version> <build_number> <out_dir>}"
VERSION="${2:?missing version}"
BUILD="${3:?missing build number}"
OUT_DIR="${4:?missing output dir}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
STAGE="$OUT_DIR/stage"
APP="$STAGE/Payload/FreedomSMP.app"

rm -rf "$STAGE"
mkdir -p "$APP"

cp "$BIN" "$APP/FreedomSMP"
chmod 755 "$APP/FreedomSMP"

sed -e "s/@VERSION@/$VERSION/g" -e "s/@BUILD@/$BUILD/g" \
  "$SCRIPT_DIR/Info.plist" > "$APP/Info.plist"
printf 'APPL????' > "$APP/PkgInfo"

if [ -f "$REPO_ROOT/packaging/icons/freedom-512.png" ]; then
  cp "$REPO_ROOT/packaging/icons/freedom-512.png" "$APP/AppIcon60x60@2x.png"
elif [ -f "$REPO_ROOT/packaging/android/res/drawable-xxxhdpi/ic_launcher.png" ]; then
  cp "$REPO_ROOT/packaging/android/res/drawable-xxxhdpi/ic_launcher.png" "$APP/AppIcon60x60@2x.png"
fi

# Strip debug symbols if available to keep IPA compact for wireless SideStore refresh.
if command -v xcrun >/dev/null 2>&1; then
  xcrun --sdk iphoneos strip -x "$APP/FreedomSMP" || true
fi

IPA="$OUT_DIR/Freedom-SMP-Launcher-v${VERSION}-ios-unsigned.ipa"
rm -f "$IPA" "$IPA.sha256"
(cd "$STAGE" && zip -qry "$IPA" Payload)
shasum -a 256 "$IPA" > "$IPA.sha256"
ls -lh "$IPA"
cat "$IPA.sha256"
