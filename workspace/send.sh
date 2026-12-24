#!/bin/sh
# "Send for review": the runner runs this inside the workspace and passes on
# what it prints to Code's API. Unsaved changes are saved first (as a commit
# titled HUKO_TITLE); then the commits the server doesn't have yet are
# printed as one git bundle. Only the bundle goes to stdout; git's messages
# go to stderr. Exit 3: nothing new to send. HUKO_DIR: a chat's worktree
# instead of the editor's checkout.
#
# With HUKO_PREVIEW=1 it's a snapshot for a preview instead: nothing is
# committed here. The working tree (saved or not) becomes a commit made on a
# temporary index, kept at refs/huko/preview, and the bundle carries that.
set -eu
cd "${HUKO_DIR:-/workspace/project}"
exec 3>&1 1>&2

# Catch up with the server's copy (read-only here), so the bundle holds only
# commits the server is missing.
git fetch -q origin

if [ "${HUKO_PREVIEW:-}" = 1 ]; then
  index=$(mktemp -u)
  trap 'rm -f "$index"' EXIT
  if [ -f .git/index ]; then cp .git/index "$index"; fi
  GIT_INDEX_FILE=$index git add -A
  tree=$(GIT_INDEX_FILE=$index git write-tree)
  if [ "$tree" = "$(git rev-parse 'HEAD^{tree}')" ]; then
    snap=$(git rev-parse HEAD)
  else
    snap=$(git -c user.name="${HUKO_NAME:-Code}" -c user.email="${HUKO_USERNAME:-code}@users.code.local" \
      commit-tree "$tree" -p HEAD -m "Preview")
  fi
  git update-ref refs/huko/preview "$snap"
  if [ -z "$(git rev-list -n 1 "$snap" --not --remotes=origin)" ]; then
    echo "Nothing new: the preview shows main."
    exit 3
  fi
  git bundle create -q - refs/huko/preview --not --remotes=origin >&3
  exit 0
fi

if [ -n "$(git status --porcelain)" ]; then
  git add -A
  git commit -q -m "${HUKO_TITLE:-Work for review}"
fi

if [ -z "$(git rev-list -n 1 HEAD --not --remotes=origin)" ]; then
  echo "Nothing to send."
  exit 3
fi
git bundle create -q - HEAD --not --remotes=origin >&3
