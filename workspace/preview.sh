#!/bin/sh
# A preview, run by the runner in its own container: the commit to show
# (HUKO_COMMIT, at HUKO_REF in the server's copy, read-only here), then the
# project's preview command (HUKO_RUN), which serves on $PORT. /work stays
# between previews of the same work, so installed packages (node_modules and
# other ignored files) are kept and the next start is quicker. Packages come
# through the package proxy; nothing else is reachable and no keys are here.
set -eu
mkdir -p "$HOME" /work/src
git config --global --replace-all safe.directory '*'
git config --global advice.detachedHead false
cd /work/src
[ -d .git ] || git init -q
git fetch -q /srv/origin.git "$HUKO_REF"
if ! git checkout -q -f --detach "$HUKO_COMMIT" 2>/dev/null; then
  echo "This work changed since the preview was asked for. Start the preview again."
  exit 75
fi
git clean -q -fd
echo "\$ $HUKO_RUN"
exec sh -c "$HUKO_RUN" 2>&1
