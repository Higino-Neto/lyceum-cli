#!/usr/bin/env bash
# Times lyceum-cli on some books, and another converter on the same ones if
# asked, with the time and the most memory each conversion took.
#
#   scripts/bench.sh [--against 'COMMAND {in} {out}'] [--to epub,pdf,azw3] BOOK...
#
# Prints a Markdown table. Each conversion runs three times; the fastest counts.
# Needs GNU time (/usr/bin/time).
set -euo pipefail

against=""
formats="epub,pdf,azw3"
books=()
while [ $# -gt 0 ]; do
  case "$1" in
    --against) against="$2"; shift 2 ;;
    --to) formats="$2"; shift 2 ;;
    -h|--help) sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) books+=("$1"); shift ;;
  esac
done
[ ${#books[@]} -gt 0 ] || { echo "no books given" >&2; exit 2; }

here="$(cd "$(dirname "$0")/.." && pwd)"
cargo build --release -q -p lyceum-cli --manifest-path "$here/Cargo.toml"
cli="$here/target/release/lyceum-cli"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Seconds and kilobytes of the fastest of three runs, or "failed".
measure() {
  local best="" memory=""
  for _ in 1 2 3; do
    if ! /usr/bin/time -f '%e %M' -o "$work/time" "$@" >/dev/null 2>&1; then
      echo "failed"; return
    fi
    read -r seconds kilobytes < "$work/time"
    if [ -z "$best" ] || awk "BEGIN{exit !($seconds < $best)}"; then
      best="$seconds"; memory="$kilobytes"
    fi
  done
  echo "$best s, $((memory / 1024)) MB"
}

if [ -n "$against" ]; then
  echo "| Book | To | lyceum-cli | other |"
  echo "|---|---|---|---|"
else
  echo "| Book | To | lyceum-cli |"
  echo "|---|---|---|"
fi
IFS=',' read -ra targets <<< "$formats"
for book in "${books[@]}"; do
  name="$(basename "$book")"
  for to in "${targets[@]}"; do
    ours="$(measure "$cli" convert -q "$book" "$work/out.$to")"
    if [ -n "$against" ]; then
      command="${against//\{in\}/$book}"
      command="${command//\{out\}/$work/other.$to}"
      theirs="$(measure bash -c "$command")"
      echo "| $name | $to | $ours | $theirs |"
    else
      echo "| $name | $to | $ours |"
    fi
  done
done
