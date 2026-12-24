#!/bin/sh
# A review's checks, run by the runner in a throwaway container: a fresh copy
# of the review's commit from the server's copy (read-only), then the
# project's check command (HUKO_CHECK). Packages come through the package
# proxy; there's no other way out and nothing secret in here. Everything it
# prints is the log the review page shows; its exit code is the result.
set -eu
mkdir -p "$HOME" /work/src
git config --global --replace-all safe.directory '*'
git config --global advice.detachedHead false
cd /work/src
git init -q
git fetch -q /srv/origin.git "refs/reviews/$HUKO_REVIEW"
git checkout -q --detach "$HUKO_COMMIT" 2>/dev/null || {
  echo "This review changed since the check was asked for; it runs again for the new version."
  exit 75
}
echo "\$ $HUKO_CHECK"
exec sh -c "$HUKO_CHECK" 2>&1
