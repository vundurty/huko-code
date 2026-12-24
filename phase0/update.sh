#!/usr/bin/env bash
# Updates Code on this server, safely:
#   1. a backup first (refuses to go on if it fails), kept as "Before an update",
#   2. the new version from GitHub (only if it follows on from this one),
#   3. try.sh: the safety checks, then Code started on the new version.
# If something goes wrong, it says how to go back.
#
#   ./update.sh [domain]          (the same domain you gave try.sh, if any)
#
# Run it as the user that runs try.sh, from this folder.
set -euo pipefail
cd "$(dirname "$0")"
dc() { docker compose -f compose.yaml -f try.yaml "$@"; }

if [[ ! -f .env ]]; then
  echo "Code isn't set up here yet: run ./try.sh first." >&2
  exit 1
fi

# 1. A backup of what's here now.
if dc ps --status running --services 2>/dev/null | grep -qx api; then
  echo "Backing up first…"
  if ! name=$(dc exec -T api code-api backup </dev/null); then
    echo "The backup failed, so nothing was updated. See Backups in the console." >&2
    exit 1
  fi
  echo "Backed up: $name"
else
  echo "Code isn't running, so there's nothing new to back up (its last backup stands)."
  name=""
fi

# 2. The new version.
old=""
if git -C .. rev-parse --git-dir >/dev/null 2>&1; then
  old=$(git -C .. rev-parse --short HEAD)
  if [[ -n "$(git -C .. status --porcelain --untracked-files=no)" ]]; then
    echo "Files here were changed by hand (git status shows them). Put them back or commit them, then try again." >&2
    exit 1
  fi
  echo "Getting the new version…"
  git -C .. pull --ff-only --quiet
  new=$(git -C .. rev-parse --short HEAD)
  if [[ "$old" == "$new" ]]; then
    echo "Already the newest version ($new). Starting it again anyway."
  else
    echo "Updating $old → $new:"
    git -C .. log --oneline --no-decorate "$old..$new" | head -20
  fi
else
  echo "This folder isn't a git checkout: using the files as they are."
fi

# 3. Checks, then the new version.
if ! ./try.sh "$@"; then
  echo >&2
  echo "The update didn't finish." >&2
  [[ -n "$old" ]] && echo "To go back: git -C .. checkout $old && ./try.sh $*" >&2
  [[ -n "$name" ]] && echo "If Code's data needs going back too: ./restore.sh $name <recovery-key.txt>" >&2
  exit 1
fi
echo "Updated."
