#!/usr/bin/env bash
# Sign a release-built (unsigned) APK so it can be installed.
#   scripts/sign-android-apk.sh [--require-keystore] <unsigned.apk> <signed.apk>
# With ANDROID_KEYSTORE_BASE64, ANDROID_KEYSTORE_PASSWORD, ANDROID_KEY_ALIAS and
# ANDROID_KEY_PASSWORD set it signs with that release key.
# With --require-keystore, all four variables must be set and non-empty or the script fails
# immediately without creating an output APK (used by release.yml).
# Without --require-keystore and without ANDROID_KEYSTORE_BASE64 it signs with a throwaway
# key: the APK installs, but each build has a different signature, so testers must uninstall
# before updating. Never publish such an APK as a stable release.
set -euo pipefail

usage() {
  echo "usage: $0 [--require-keystore] <unsigned.apk> <signed.apk>" >&2
}

require_keystore=false
positional=()
for arg in "$@"; do
  case "$arg" in
    --require-keystore) require_keystore=true ;;
    -h|--help)
      usage
      exit 0
      ;;
    -*)
      echo "unknown option: $arg" >&2
      usage
      exit 2
      ;;
    *) positional+=("$arg") ;;
  esac
done

if [ "$require_keystore" = true ]; then
  missing=()
  for var in ANDROID_KEYSTORE_BASE64 ANDROID_KEYSTORE_PASSWORD ANDROID_KEY_ALIAS ANDROID_KEY_PASSWORD; do
    if [ -z "${!var:-}" ]; then
      missing+=("$var")
    fi
  done
  if [ "${#missing[@]}" -gt 0 ]; then
    echo "error: --require-keystore is set, but required signing secret(s) are empty: ${missing[*]}" >&2
    exit 1
  fi
fi

if [ "${#positional[@]}" -ne 2 ]; then
  usage
  exit 2
fi

in="${positional[0]}"
out="${positional[1]}"
apksigner=$(find "${ANDROID_HOME:?ANDROID_HOME is required}/build-tools" -name apksigner | sort -V | tail -n 1)
[ -n "$apksigner" ] || { echo "error: apksigner not found under ${ANDROID_HOME}/build-tools" >&2; exit 1; }
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
if [ -n "${ANDROID_KEYSTORE_BASE64:-}" ]; then
  echo "$ANDROID_KEYSTORE_BASE64" | base64 -d > "$tmp/release.keystore"
  ks="$tmp/release.keystore"; pass="$ANDROID_KEYSTORE_PASSWORD"; alias="$ANDROID_KEY_ALIAS"; keypass="$ANDROID_KEY_PASSWORD"
else
  echo "No release keystore configured: signing with a throwaway key" >&2
  ks="$tmp/throwaway.keystore"; pass=android; alias=alloy; keypass=android
  keytool -genkeypair -keystore "$ks" -storepass "$pass" -keypass "$keypass" -alias "$alias" \
    -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=Alloy Test,O=Alloy,C=US" >/dev/null 2>&1
fi
"$apksigner" sign --ks "$ks" --ks-pass "pass:$pass" --ks-key-alias "$alias" --key-pass "pass:$keypass" --out "$out" "$in"
"$apksigner" verify "$out"
