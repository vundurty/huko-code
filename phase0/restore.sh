#!/usr/bin/env bash
# Puts Code back as it was in a backup: its people, roles, projects, folder
# rules, chats, reviews, AI settings and GitHub deploy keys.
#
#   ./restore.sh <backup.hkcb | name of one in Code's backups> <recovery-key.txt>
#
# The recovery key is the file the owner downloaded from Backups in the
# console. Without it no backup can be opened.
#
# Run it on the server, from this folder, after try.sh has set Code up there
# (on a new server: run try.sh first, then this). What's there now is moved
# aside, not deleted: the script says where. Work in workspaces that wasn't
# sent before the backup was made is not in it; workspaces that the backup
# doesn't know are removed when Code starts again. Everyone signs in again.
set -euo pipefail
cd "$(dirname "$0")"

if [[ $# -ne 2 ]]; then
  sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'
  exit 2
fi
backup=$1 key=$2
dc() { docker compose -f compose.yaml -f try.yaml "$@"; }

[[ -f .env ]] || { echo "Run ./try.sh first: Code isn't set up on this server yet." >&2; exit 1; }
[[ -f "$key" ]] || { echo "No recovery key file at $key." >&2; exit 1; }

# The files go into Code's own volumes, readable only by Code's user there:
# the backup with the backups, the key with the master key. Removed after.
inside() { dc run --rm --no-deps -T --entrypoint sh api -c "$1"; }
cleanup() { inside 'rm -f /backups/.restore.hkcb /keys/.restore-key' </dev/null 2>/dev/null || true; }
trap cleanup EXIT
if [[ -f "$backup" ]]; then
  inside 'umask 077; cat > /backups/.restore.hkcb' < "$backup"
  file=/backups/.restore.hkcb
elif [[ "$backup" =~ ^code-[0-9]{8}-[0-9]{6}-(daily|asked|update)\.hkcb$ ]]; then
  file=/backups/$backup
  inside "test -f $file" </dev/null || { echo "Code has no backup called $backup." >&2; exit 1; }
else
  echo "No backup at $backup. Give a file, or the name of one in Code's backups:" >&2
  inside 'ls /backups' </dev/null >&2 || true
  exit 1
fi
inside 'umask 077; cat > /keys/.restore-key' < "$key"

echo
echo "This replaces everything Code holds on this server with the backup."
read -r -p "Type restore to go on: " answer
[[ "$answer" == restore ]] || { echo "Nothing changed."; exit 1; }

echo "Stopping Code…"
ids=$(docker ps -aq --filter label=huko.workspace; docker ps -aq --filter label=huko.preview; docker ps -aq --filter label=huko.check)
[[ -z "$ids" ]] || docker rm -f $ids >/dev/null
dc stop api runner >/dev/null

echo "Restoring…"
if ! dc run --rm --no-deps -T api restore "$file" /keys/.restore-key </dev/null; then
  echo "The restore didn't happen; Code is starting again as it was." >&2
  dc up -d --wait api runner >/dev/null
  exit 1
fi

echo "Starting Code…"
dc up -d --wait api runner >/dev/null
echo "Done. Sign in again at https://$(grep -E '^DOMAIN=' .env | cut -d= -f2 | sed 's/^/code./')"
