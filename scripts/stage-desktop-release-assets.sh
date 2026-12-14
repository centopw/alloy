#!/usr/bin/env bash
# Stage built Tauri desktop bundles for one matrix leg and emit a per-platform updater fragment JSON.
# Runs on macOS (bash 3.2), Linux, and Windows (Git Bash) without writing to GitHub Releases.
#
# Usage:
#   scripts/stage-desktop-release-assets.sh \
#     --platform <darwin-aarch64|darwin-x86_64|linux-x86_64|windows-x86_64> \
#     --bundle-dir <path/to/release/bundle> \
#     --tag <vX.Y.Z> \
#     --repo <owner/repo> \
#     --out-dir <stage_dir>
set -euo pipefail
shopt -s nullglob

usage() {
  echo "usage: $0 --platform <target> --bundle-dir <dir> --tag <vX.Y.Z> --repo <owner/repo> --out-dir <dir>" >&2
  exit 2
}

die() {
  echo "stage-desktop-release-assets: $*" >&2
  exit 1
}

platform=""
bundle_dir=""
tag=""
repo=""
out_dir=""

while [ "$#" -gt 0 ]; do
  case "$1" in
    --platform) platform="${2:-}"; shift 2 ;;
    --bundle-dir) bundle_dir="${2:-}"; shift 2 ;;
    --tag) tag="${2:-}"; shift 2 ;;
    --repo) repo="${2:-}"; shift 2 ;;
    --out-dir) out_dir="${2:-}"; shift 2 ;;
    -h|--help) usage ;;
    *) echo "unknown argument: $1" >&2; usage ;;
  esac
done

[ -n "$platform" ] && [ -n "$bundle_dir" ] && [ -n "$tag" ] && [ -n "$repo" ] && [ -n "$out_dir" ] || usage
[ -d "$bundle_dir" ] || die "bundle directory not found: $bundle_dir"

assets_dir="$out_dir/assets"
rm -rf "$out_dir"
mkdir -p "$assets_dir"

updater_asset=""
updater_sig_file=""

case "$platform" in
  darwin-aarch64|darwin-x86_64)
    if [ "$platform" = "darwin-aarch64" ]; then
      arch="aarch64"
    else
      arch="x64"
    fi

    dmgs=("$bundle_dir"/dmg/*.dmg)
    [ "${#dmgs[@]}" -ge 1 ] || die "no .dmg installer found under $bundle_dir/dmg"
    for f in "${dmgs[@]}"; do
      cp "$f" "$assets_dir/$(basename "$f")"
    done

    tarballs=("$bundle_dir"/macos/*.app.tar.gz)
    [ "${#tarballs[@]}" -eq 1 ] || die "expected 1 .app.tar.gz under $bundle_dir/macos, found ${#tarballs[@]}"
    tarball="${tarballs[0]}"
    sig="${tarball}.sig"
    [ -f "$sig" ] || die "missing updater signature: $sig"

    # Both macOS architectures emit Alloy.app.tar.gz; qualify with arch so release assets never collide.
    updater_asset="Alloy_${arch}.app.tar.gz"
    cp "$tarball" "$assets_dir/$updater_asset"
    cp "$sig" "$assets_dir/${updater_asset}.sig"
    updater_sig_file="$assets_dir/${updater_asset}.sig"
    ;;

  linux-x86_64)
    debs=("$bundle_dir"/deb/*.deb)
    for f in "${debs[@]}"; do
      cp "$f" "$assets_dir/$(basename "$f")"
    done

    rpms=("$bundle_dir"/rpm/*.rpm)
    for f in "${rpms[@]}"; do
      cp "$f" "$assets_dir/$(basename "$f")"
    done

    appimages=("$bundle_dir"/appimage/*.AppImage "$bundle_dir"/appimage/*.AppImage.tar.gz)
    [ "${#appimages[@]}" -ge 1 ] || die "no AppImage found under $bundle_dir/appimage"
    for f in "${appimages[@]}"; do
      cp "$f" "$assets_dir/$(basename "$f")"
      if [ -f "${f}.sig" ]; then
        cp "${f}.sig" "$assets_dir/$(basename "$f").sig"
      fi
    done

    sigs=("$assets_dir"/*.AppImage.sig "$assets_dir"/*.AppImage.tar.gz.sig)
    [ "${#sigs[@]}" -eq 1 ] || die "expected 1 Linux updater .sig file, found ${#sigs[@]}"
    updater_sig_file="${sigs[0]}"
    updater_asset="$(basename "${updater_sig_file%.sig}")"
    [ -f "$assets_dir/$updater_asset" ] || die "missing Linux updater archive for $updater_sig_file"
    ;;

  windows-x86_64)
    nsis_exes=("$bundle_dir"/nsis/*-setup.exe)
    for f in "${nsis_exes[@]}"; do
      cp "$f" "$assets_dir/$(basename "$f")"
      if [ -f "${f}.sig" ]; then
        cp "${f}.sig" "$assets_dir/$(basename "$f").sig"
      fi
    done

    msis=("$bundle_dir"/msi/*.msi)
    for f in "${msis[@]}"; do
      cp "$f" "$assets_dir/$(basename "$f")"
      if [ -f "${f}.sig" ]; then
        cp "${f}.sig" "$assets_dir/$(basename "$f").sig"
      fi
    done

    nsis_sigs=("$assets_dir"/*-setup.exe.sig)
    msi_sigs=("$assets_dir"/*.msi.sig)
    if [ "${#nsis_sigs[@]}" -eq 1 ]; then
      updater_sig_file="${nsis_sigs[0]}"
    elif [ "${#msi_sigs[@]}" -eq 1 ]; then
      updater_sig_file="${msi_sigs[0]}"
    else
      die "expected 1 Windows updater .sig file (nsis or msi), found ${#nsis_sigs[@]} nsis and ${#msi_sigs[@]} msi"
    fi
    updater_asset="$(basename "${updater_sig_file%.sig}")"
    [ -f "$assets_dir/$updater_asset" ] || die "missing Windows updater archive for $updater_sig_file"
    ;;

  *)
    die "unsupported updater platform: $platform"
    ;;
esac

encoded_asset="$(jq -rn --arg f "$updater_asset" '$f | @uri')"
url="https://github.com/${repo}/releases/download/${tag}/${encoded_asset}"
fragment="$out_dir/updater-fragment-${platform}.json"

jq -n \
  --arg platform "$platform" \
  --arg url "$url" \
  --rawfile raw_sig "$updater_sig_file" \
  '{
    platform: $platform,
    url: $url,
    signature: ($raw_sig | sub("[\r\n]+$"; ""))
  }' > "$fragment"

jq -e '(.platform | length > 0) and (.url | length > 0) and (.signature | length > 0)' "$fragment" >/dev/null \
  || die "generated updater fragment is missing required fields: $fragment"

echo "Staged $platform assets in $assets_dir and wrote $fragment"
ls -la "$assets_dir"
