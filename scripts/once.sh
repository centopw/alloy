#!/usr/bin/env bash
# Runs a check so that several agents (or terminals) sharing this machine do not multiply its cost:
#   - one heavy check at a time, at low priority; the others wait their turn;
#   - a check that already passed on exactly these files is not run again.
# Only passes are remembered, and only if no file changed while the check ran.
# Usage: scripts/once.sh <command> [args...]     FORCE=1 runs it regardless.
set -uo pipefail
[ $# -gt 0 ] || { echo "usage: scripts/once.sh <command> [args...]" >&2; exit 2; }
root=$(git rev-parse --show-toplevel) || exit 2
state=/tmp/alloy-once-$(id -u)

# Everything git sees: the commit, uncommitted edits and untracked files.
key() {
  {
    printf '%s\0' "$PWD" "$@"
    printf '%s\0' "${CI:-}" "${CARGO_TARGET_DIR:-}" "${RUSTFLAGS:-}"
    cd "$root" && git rev-parse HEAD && GIT_OPTIONAL_LOCKS=0 git diff HEAD --binary &&
      git ls-files -zo --exclude-standard | xargs -0 shasum
  } | shasum | cut -c1-40
}

if [ -z "${ALLOY_ONCE_LOCKED:-}" ]; then
  mkdir -p "$state" || exit 2
  export ALLOY_ONCE_LOCKED=1
  if command -v lockf >/dev/null; then exec lockf -k "$state/lock" "$0" "$@"
  elif command -v flock >/dev/null; then exec flock "$state/lock" "$0" "$@"
  fi # neither (Windows): run without waiting
fi

find "$state" -type f ! -name lock -mtime +1 -delete
before=$(key "$@")
if [ -z "${FORCE:-}" ] && [ -f "$state/$before" ]; then
  echo "Already passed on exactly these files at $(cat "$state/$before"); not run again (FORCE=1 to run): $*"
  exit 0
fi

log=$(mktemp "$state/log.XXXXXX")
trap 'rm -f "$log"' EXIT
nice -n 10 "$@" >"$log" 2>&1
code=$?
if [ $code -eq 0 ]; then
  tail -n 12 "$log"
  [ "$(key "$@")" = "$before" ] && date '+%H:%M:%S' >"$state/$before"
else
  tail -n 200 "$log"
  echo "FAILED ($code): $*" >&2
fi
exit $code
