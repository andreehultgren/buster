#!/usr/bin/env bash
set -euo pipefail

LOCAL_ENV="${BUSTER_HOME:-$HOME/.buster}/ios/local.env"
if [[ -f "$LOCAL_ENV" ]]; then
  set -a
  source "$LOCAL_ENV"
  set +a
fi

TEAM_ID="${1:-${DEVELOPMENT_TEAM:-}}"
BUNDLE_ID="${2:-${PRODUCT_BUNDLE_IDENTIFIER:-dev.buster.ios}}"
METHOD="${EXPORT_METHOD:-release-testing}"

if [[ -z "$TEAM_ID" ]]; then
  echo "Usage: bash apps/ios/scripts/build-ota.sh <APPLE_TEAM_ID> [BUNDLE_ID]" >&2
  exit 1
fi

export DEVELOPER_DIR="/Applications/Xcode.app/Contents/Developer"
ROOT_DIR="$(cd "$(dirname "$0")/../../.." && pwd)"
WORK_DIR="$(mktemp -d)"
ARCHIVE_PATH="$WORK_DIR/Buster.xcarchive"
EXPORT_DIR="$WORK_DIR/export"
EXPORT_PLIST="$WORK_DIR/ExportOptions.plist"
OUT_DIR="${BUSTER_HOME:-$HOME/.buster}/ios"
INFO_PLIST="$ROOT_DIR/apps/ios/BusterApp/Buster/Info.plist"
PLIST_BACKUP="$WORK_DIR/Info.plist.orig"
cp "$INFO_PLIST" "$PLIST_BACKUP"
trap 'cp "$PLIST_BACKUP" "$INFO_PLIST" 2>/dev/null || true' EXIT

TS_DNS=""

TS_BIN="/Applications/Tailscale.app/Contents/MacOS/Tailscale"
if [[ -x "$TS_BIN" ]]; then
  TS_JSON=$("$TS_BIN" status --json 2>/dev/null || true)
  TS_DNS=$(printf '%s' "$TS_JSON" | jq -r '.Self.DNSName // empty' | sed 's/\.$//')
  TS_IP=$(printf '%s' "$TS_JSON" | jq -r '.TailscaleIPs[0] // empty')
  if [[ -n "$TS_DNS" || -n "$TS_IP" ]]; then
    /usr/libexec/PlistBuddy -c "Delete :BusterDefaultServers" "$INFO_PLIST" 2>/dev/null || true
    /usr/libexec/PlistBuddy -c "Add :BusterDefaultServers array" "$INFO_PLIST"
    IDX=0
    if [[ -n "$TS_DNS" ]]; then
      /usr/libexec/PlistBuddy -c "Add :BusterDefaultServers:$IDX string https://${TS_DNS}" "$INFO_PLIST"
      IDX=$((IDX + 1))
    fi
    if [[ -n "$TS_IP" ]]; then
      /usr/libexec/PlistBuddy -c "Add :BusterDefaultServers:$IDX string http://${TS_IP}:7842" "$INFO_PLIST"
    fi
  fi
fi

cat > "$EXPORT_PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>method</key>
  <string>${METHOD}</string>
  <key>signingStyle</key>
  <string>automatic</string>
  <key>teamID</key>
  <string>${TEAM_ID}</string>
</dict>
</plist>
EOF

xcodebuild \
  -project "$ROOT_DIR/apps/ios/BusterApp/Buster.xcodeproj" \
  -scheme Buster \
  -configuration Release \
  -destination 'generic/platform=iOS' \
  -archivePath "$ARCHIVE_PATH" \
  DEVELOPMENT_TEAM="$TEAM_ID" \
  PRODUCT_BUNDLE_IDENTIFIER="$BUNDLE_ID" \
  CODE_SIGN_STYLE=Automatic \
  -allowProvisioningUpdates \
  archive

xcodebuild \
  -exportArchive \
  -archivePath "$ARCHIVE_PATH" \
  -exportPath "$EXPORT_DIR" \
  -exportOptionsPlist "$EXPORT_PLIST" \
  -allowProvisioningUpdates

mkdir -p "$OUT_DIR"
cp "$EXPORT_DIR/Buster.ipa" "$OUT_DIR/Buster.ipa"
if [[ -n "$TS_DNS" ]]; then
  echo "Ready: open https://${TS_DNS}/install on your iPhone."
else
  echo "Ready: exported $OUT_DIR/Buster.ipa"
fi
