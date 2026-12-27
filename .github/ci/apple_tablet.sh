#!/usr/bin/env bash
# A release archive carries a local integrity signature. Installation on a
# device still requires the user's own signing identity and provisioning.
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ -d mobile/apple/Build/VVCore.xcframework ]] || bash .github/ci/apple_core.sh ipad
cd mobile/apple
xcodegen generate
args=(-project VVRemote.xcodeproj -scheme VVRemote -derivedDataPath "$PWD/Build/Derived")
version_args=("CURRENT_PROJECT_VERSION=${VV_BUILD_NUMBER:-1}")
if [[ "${GITHUB_REF_TYPE:-}" == tag ]]; then
  version_args+=("VV_RELEASE_TAG=$GITHUB_REF_NAME")
fi
if [[ -n "${VV_PRODUCT_VERSION:-}" ]]; then
  version_args+=("MARKETING_VERSION=$VV_PRODUCT_VERSION")
fi
xcodebuild "${args[@]}" -configuration Release -destination 'generic/platform=iOS' \
    CODE_SIGNING_ALLOWED=NO "${version_args[@]}" build
app="$PWD/Build/Derived/Build/Products/Release-iphoneos/VVRemote.app"
test -x "$app/VVRemote"
python3 - "$app/Info.plist" <<'PY'
import os, plistlib, sys
with open(sys.argv[1], "rb") as f:
    info = plistlib.load(f)
for key, variable in (("CFBundleShortVersionString", "VV_PRODUCT_VERSION"), ("CFBundleVersion", "VV_BUILD_NUMBER")):
    if os.environ.get(variable) and info.get(key) != os.environ[variable]:
        raise SystemExit(f"Unexpected iPad {key} in the built app")
if info.get("UIDeviceFamily") != [2] or info["MinimumOSVersion"] != "17.0":
    raise SystemExit("Check the VVRemote iPad deployment settings")
PY
for locale in en zh-Hans; do
  for name in Localizable InfoPlist Session; do
    plutil -lint "$app/$locale.lproj/$name.strings"
    test -s "$app/$locale.lproj/$name.strings"
  done
done
if [[ "${GITHUB_REF_TYPE:-}" == tag ]]; then
  stage="$(mktemp -d "$RUNNER_TEMP/vv-ipad.XXXXXXXX")"
  mkdir -p "$stage/Payload"
  bundle="$stage/Payload/VVRemote.app"
  ditto "$app" "$bundle"
  test ! -e "$bundle/embedded.mobileprovision"
  codesign --force --sign - --timestamp=none "$bundle"
  codesign --verify --deep --strict "$bundle"
  ipa="$PWD/Build/VVRemote-iPadOS-resign-required.ipa"
  (cd "$stage" && /usr/bin/zip -q -r -y "$ipa" Payload)
  unzip -tq "$ipa"
  (cd Build && shasum -a 256 "VVRemote-iPadOS-resign-required.ipa" > SHA256SUMS-ipados.txt && shasum -a 256 -c SHA256SUMS-ipados.txt)
else
  ditto -c -k --keepParent "$app" Build/VVRemote-iPadOS-unsigned.zip
fi
device="$(xcrun simctl list devices available --json | python3 -c '
import json, sys
devices = json.load(sys.stdin)["devices"]
pads = [d for runtime, items in devices.items() if "iOS-" in runtime for d in items if d["name"].startswith("iPad")]
if not pads:
    raise SystemExit("No iPad simulator installed")
print(pads[-1]["udid"])')"
xcodebuild "${args[@]}" -configuration Debug -destination "platform=iOS Simulator,id=$device" \
    -parallel-testing-enabled NO "${version_args[@]}" test
