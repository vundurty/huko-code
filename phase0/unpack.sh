#!/usr/bin/env bash
# Opens a Code backup into the plain .tar.gz inside it, so you can look at
# what it holds or take your data out without Code. Changes nothing in Code.
#
#   ./unpack.sh <backup.hkcb | name of one in Code's backups> <recovery-key.txt> <out.tar.gz>
#
# The recovery key is the file the owner downloaded from Backups in the
# console. The .tar.gz holds code.db (SQLite: people, roles, projects,
# reviews, chats; AI keys and two-step secrets in it stay sealed), repos/
# and views/ (git) and deploy/ (the GitHub deploy keys, in the clear): keep
# it as safe as the recovery key, and delete it when you're done.
#
# Run it on the server, from this folder, after try.sh has set Code up.
set -euo pipefail
cd "$(dirname "$0")"

if [[ $# -ne 3 ]]; then
  sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'
  exit 2
fi
backup=$1 key=$2 out=$3
dc() { docker compose -f compose.yaml -f try.yaml "$@"; }

[[ -f .env ]] || { echo "Run ./try.sh first: Code isn't set up on this server yet." >&2; exit 1; }
[[ -f "$key" ]] || { echo "No recovery key file at $key." >&2; exit 1; }
[[ ! -e "$out" && ! -e "$out.part" ]] || { echo "$out is already there; give a new name." >&2; exit 1; }

# The key goes into the keys volume (readable only by Code's user there) for
# the length of the run, never onto the command line.
inside() { dc run --rm --no-deps -T --entrypoint sh api -c "$1"; }
cleanup() { inside 'rm -f /keys/.unpack-key' </dev/null 2>/dev/null || true; }
trap cleanup EXIT
inside 'umask 077; cat > /keys/.unpack-key' < "$key"

umask 077
if [[ -f "$backup" ]]; then
  ok=0; dc run --rm --no-deps -T api unpack - /keys/.unpack-key - < "$backup" > "$out.part" || ok=$?
elif [[ "$backup" =~ ^code-[0-9]{8}-[0-9]{6}-(daily|asked|update)\.hkcb$ ]]; then
  ok=0; dc run --rm --no-deps -T api unpack "/backups/$backup" /keys/.unpack-key - </dev/null > "$out.part" || ok=$?
else
  echo "No backup at $backup. Give a file, or the name of one in Code's backups:" >&2
  inside 'ls /backups' </dev/null >&2 || true
  exit 1
fi
if [[ $ok -ne 0 ]]; then
  rm -f "$out.part"
  exit 1
fi
mv -n "$out.part" "$out"
echo "Unpacked into $out (only you can read it). Look inside: tar -tzf $out"
echo "It holds the GitHub deploy keys in the clear: delete it when you're done."
