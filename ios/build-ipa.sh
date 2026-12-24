#!/bin/sh
# Builds dist/AriaTUI.ipa for TrollStore. It is signed ad hoc, with the
# entitlements embedded: TrollStore keeps those, and the share extension needs
# the app group to see your devices. No developer account is involved.
set -eu
cd "$(dirname "$0")"
out="$PWD/../dist"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

xcodebuild -project AriaTUI.xcodeproj -scheme AriaTUI -configuration Release \
  -destination 'generic/platform=iOS' -derivedDataPath "$work/build" -quiet \
  ARCHS=arm64 CODE_SIGNING_ALLOWED=NO DEPLOYMENT_POSTPROCESSING=YES build

mkdir -p "$work/ipa/Payload" "$out"
app="$work/ipa/Payload/AriaTUI.app"
cp -R "$work/build/Build/Products/Release-iphoneos/AriaTUI.app" "$app"
# Inside out: signing the app seals the extension.
for bundle in "$app/PlugIns/Share.appex" "$app"; do
  codesign --force --sign - --generate-entitlement-der \
    --entitlements Config/AriaTUI.entitlements "$bundle"
done
rm -f "$out/AriaTUI.ipa"
(cd "$work/ipa" && zip -qry -9 "$out/AriaTUI.ipa" Payload)
ls -lh "$out/AriaTUI.ipa"
