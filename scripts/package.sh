#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$(uname -s)" != Darwin ]]; then
  printf >&2 'The desktop build requires macOS.\n'
  exit 1
fi
# Upload only when the publisher explicitly asks. A local build never contacts
# Apple's notarization service, even if the profile is set in the environment.
identity="${SUPERMAIL_SIGN_IDENTITY:--}"
notarize=false
local_signing=false
signing_pin="$HOME/Library/Application Support/Supermail/build-signing-identity"
if [[ "$#" -gt 1 || ( "$#" == 1 && "${1:-}" != --notarize && "${1:-}" != --development ) ]]; then
  echo "Usage: ./scripts/package.sh [--development | --notarize]" >&2
  exit 2
fi
if [[ "${1:-}" == --notarize ]]; then
  notarize=true
  if [[ "$identity" == "-" || -z "${SUPERMAIL_NOTARY_PROFILE:-}" ]]; then
    echo "Set SUPERMAIL_SIGN_IDENTITY and SUPERMAIL_NOTARY_PROFILE to sign and notarize." >&2
    exit 2
  fi
  # Require an exact match to prevent an ambiguous team choice in Keychain.
  identity="$(security find-identity -v -p codesigning | python3 -c '
import os, re, sys
want = os.environ["SUPERMAIL_SIGN_IDENTITY"]
identities = re.findall(r"([A-F0-9]{40}) \"(Developer ID Application: [^\"]+)\"", sys.stdin.read())
matches = [sha for sha, name in identities if want in (sha, name)]
if len(matches) != 1:
    sys.exit("Choose one valid Developer ID Application identity by full name or SHA-1 hash.")
print(matches[0])
')"
  xcrun --find notarytool >/dev/null
  xcrun --find stapler >/dev/null
elif [[ "${1:-}" == --development || ( -z "${SUPERMAIL_SIGN_IDENTITY:-}" && -f "$signing_pin" ) ]]; then
  # Remember only a public certificate fingerprint. Silently falling back to
  # ad hoc signing would give the next build a new Keychain identity.
  local_signing=true
  want="${SUPERMAIL_SIGN_IDENTITY:-}"
  if [[ -z "$want" && -f "$signing_pin" ]]; then
    want="$(cat "$signing_pin")"
    [[ "$want" =~ ^[A-F0-9]{40}$ ]] || { echo "Invalid local signing fingerprint." >&2; exit 1; }
  fi
  identity="$(security find-identity -v -p codesigning | python3 -c '
import re, sys
want = sys.argv[1]
identities = re.findall(r"([A-F0-9]{40}) \"(Apple Development: [^\"]+)\"", sys.stdin.read())
matches = {sha for sha, name in identities if not want or want in (sha, name)}
if len(matches) != 1:
    sys.exit("Select a valid Apple Development certificate with SUPERMAIL_SIGN_IDENTITY and --development.")
print(matches.pop())
' "$want")"
  echo "Using the local Apple Development signing identity."
fi
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-13.0}"
SUPERMAIL_ACTIVITY_ORIGIN="$(python3 scripts/hosted-origin.py)"
export SUPERMAIL_ACTIVITY_ORIGIN
SUPERMAIL_GOOGLE_PROJECT_NUMBER="$(python3 scripts/hosted-origin.py --google-project-number)"
export SUPERMAIL_GOOGLE_PROJECT_NUMBER
if [[ -n "$SUPERMAIL_ACTIVITY_ORIGIN" ]]; then
  echo "Including hosted tracking with automatic private feeds."
else
  echo "No shared receiver configured. Only local activity configurations will work."
fi
cargo build --locked --release --bin supermail
mkdir -p dist
workdir="$(mktemp -d "$PWD/dist/package.XXXXXXXX")"
trap 'rm -rf "$workdir"' EXIT
app="$workdir/Supermail.app"
icons="$workdir/Supermail.iconset"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$icons"
cp resources/fonts/Inter-LICENSE.txt "$app/Contents/Resources/"
cp resources/Info.plist "$app/Contents/Info.plist"
cp "${CARGO_TARGET_DIR:-target}/release/supermail" "$app/Contents/MacOS/Supermail"
for n in 16 32 128 256 512; do
  sips -z "$n" "$n" resources/Supermail.png --out "$icons/icon_${n}x${n}.png" >/dev/null
  sips -z "$((n * 2))" "$((n * 2))" resources/Supermail.png --out "$icons/icon_${n}x${n}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/Supermail.icns"
plutil -lint "$app/Contents/Info.plist"
if [[ "$identity" == "-" ]]; then
  codesign --force --sign - "$app"
elif $local_signing; then
  codesign --force --options runtime --timestamp=none --sign "$identity" "$app"
else
  codesign --force --options runtime --timestamp --sign "$identity" "$app"
fi
codesign --verify --strict --verbose=2 "$app"
if $local_signing && [[ "${1:-}" == --development ]]; then
  mkdir -p "$(dirname "$signing_pin")"
  temp_pin="$(mktemp "$signing_pin.XXXXXX")"
  printf '%s\n' "$identity" >"$temp_pin"
  mv -f "$temp_pin" "$signing_pin"
fi
if $notarize; then
  ditto -c -k --sequesterRsrc --keepParent "$app" "$workdir/submission.zip"
  xcrun notarytool submit "$workdir/submission.zip" \
    --keychain-profile "$SUPERMAIL_NOTARY_PROFILE" --wait --output-format json \
    > "$workdir/notary.json"
  python3 - "$workdir/notary.json" <<'PY'
import json, sys
with open(sys.argv[1]) as result:
    response = json.load(result)
print("Apple notarization", response.get("id"), response.get("status"))
if response.get("status") != "Accepted":
    sys.exit("Apple did not accept the app. Inspect the submission with xcrun notarytool log.")
PY
  xcrun stapler staple "$app"
  xcrun stapler validate "$app"
  codesign --verify --strict --verbose=2 "$app"
  spctl --assess --type execute --verbose=2 "$app"
fi
# Build the download from the final app, after stapling. Keep the previous
# release in place until the entire signing and archive process succeeds.
archive="Supermail-macOS-$(uname -m).zip"
ditto -c -k --sequesterRsrc --keepParent "$app" "$workdir/$archive"
if [[ -e dist/Supermail.app ]]; then
  [[ "$(plutil -extract CFBundleIdentifier raw dist/Supermail.app/Contents/Info.plist)" == app.supermail.desktop ]]
  mv dist/Supermail.app "$workdir/prior.app"
fi
mv "$app" dist/Supermail.app
mv "$workdir/$archive" "dist/$archive"
du -sh dist/Supermail.app "dist/$archive"
