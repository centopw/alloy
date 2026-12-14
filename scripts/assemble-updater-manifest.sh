#!/usr/bin/env bash
# Deterministically assemble and validate Tauri's latest.json from per-platform updater fragments.
#
# Usage:
#   scripts/assemble-updater-manifest.sh \
#     --version <X.Y.Z> \
#     --notes-file <path/to/notes.md> \
#     --assets-dir <path/to/dist> \
#     --out <path/to/latest.json> \
#     <fragment1.json> [fragment2.json ...]
set -euo pipefail

usage() {
  echo "usage: $0 --version <X.Y.Z> --notes-file <file> --assets-dir <dir> --out <file> <fragment.json>..." >&2
  exit 2
}

die() {
  echo "assemble-updater-manifest: $*" >&2
  exit 1
}

version=""
notes_file=""
assets_dir=""
out_file=""
pub_date=""
fragments=()

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version) version="${2:-}"; shift 2 ;;
    --notes-file) notes_file="${2:-}"; shift 2 ;;
    --assets-dir) assets_dir="${2:-}"; shift 2 ;;
    --out) out_file="${2:-}"; shift 2 ;;
    --pub-date) pub_date="${2:-}"; shift 2 ;;
    -h|--help) usage ;;
    -*) echo "unknown option: $1" >&2; usage ;;
    *) fragments+=("$1"); shift ;;
  esac
done

[ -n "$version" ] && [ -n "$notes_file" ] && [ -n "$assets_dir" ] && [ -n "$out_file" ] || usage
[ "${#fragments[@]}" -gt 0 ] || die "at least one updater fragment JSON is required"
[ -f "$notes_file" ] || die "notes file not found: $notes_file"
[ -d "$assets_dir" ] || die "assets directory not found: $assets_dir"

version="${version#v}"
[ -n "$pub_date" ] || pub_date="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

for f in "${fragments[@]}"; do
  [ -f "$f" ] || die "fragment file not found: $f"
done

# Reject duplicate platform keys before merging.
dup_check="$(jq -rs '[.[].platform] | length == (unique | length)' "${fragments[@]}")"
[ "$dup_check" = "true" ] || die "duplicate platform entries detected across updater fragments"

mkdir -p "$(dirname "$out_file")"
jq -s \
  --arg version "$version" \
  --arg pub_date "$pub_date" \
  --rawfile notes "$notes_file" \
  '{
    version: $version,
    notes: $notes,
    pub_date: $pub_date,
    platforms: (
      sort_by(.platform)
      | map({ key: .platform, value: { signature: .signature, url: .url } })
      | from_entries
    )
  }' "${fragments[@]}" > "$out_file"

# Validate required top-level fields and all four desktop platform entries.
jq -e '
  (.version | type == "string" and length > 0) and
  (.notes | type == "string" and length > 0) and
  (.pub_date | type == "string" and length > 0) and
  (["darwin-aarch64", "darwin-x86_64", "linux-x86_64", "windows-x86_64"] | all(
    . as $p |
    ($p | in($root.platforms)) and
    ($root.platforms[$p].url | type == "string" and length > 0) and
    ($root.platforms[$p].signature | type == "string" and length > 0)
  ))
' --argjson root "$(cat "$out_file")" "$out_file" >/dev/null \
  || die "manifest validation failed: $out_file is missing version, notes, or one of the four required platforms"

# Verify every platform URL references an asset actually staged in assets_dir.
for p in darwin-aarch64 darwin-x86_64 linux-x86_64 windows-x86_64; do
  url="$(jq -r --arg p "$p" '.platforms[$p].url' "$out_file")"
  asset_name="${url##*/}"
  [ -f "$assets_dir/$asset_name" ] || die "platform $p references missing staged asset: $assets_dir/$asset_name"
done

echo "Assembled and validated $out_file for version $version"
