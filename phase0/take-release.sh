#!/usr/bin/env bash
# Moves this checkout to the newest signed release of Code, or refuses.
#
#   ./take-release.sh          (update.sh runs it: only a newer release that
#                               follows on from this one)
#   ./take-release.sh --fresh  (install.sh runs it once, after the clone)
#
# A release is a tag like v1.2.3, signed with a key in the server's own copy
# of release-signers. That copy is made at install time (from the repository
# as it was then) and kept outside the checkout, in
# ~/.config/huko-code/release-signers, so someone who changes the repository
# or its release-signers file can't get a server to take their version.
set -euo pipefail
cd "$(dirname "$0")/.."
PIN=${HUKO_SIGNERS:-$HOME/.config/huko-code/release-signers}
fresh=0
[[ "${1:-}" == --fresh ]] && fresh=1

if [[ ! -s "$PIN" ]]; then
  # Installs from before releases were signed: trust what's here now, once.
  if [[ ! -s release-signers ]]; then
    echo "No release-signers file to check releases with." >&2
    exit 1
  fi
  mkdir -p "$(dirname "$PIN")"
  cp release-signers "$PIN"
  chmod 644 "$PIN"
  echo "Release keys saved in $PIN (from this copy of Code)."
fi

# Tags are never moved: a tag that changed on GitHub makes this fail.
if ! git fetch --quiet --tags origin 2>/dev/null; then
  echo "Couldn't get the releases from GitHub, or a release there was changed after it came out (releases never change), so nothing was taken." >&2
  exit 1
fi
tag=$(git tag -l 'v[0-9]*' --sort=-v:refname | head -1)
if [[ -z "$tag" ]]; then
  echo "There's no release yet." >&2
  exit 1
fi
if ! git -c gpg.ssh.allowedSignersFile="$PIN" verify-tag "$tag" >/dev/null 2>&1; then
  echo "Release $tag isn't signed by a key this server trusts ($PIN), so it wasn't taken." >&2
  echo "If the release keys really changed, check the new key with the project first." >&2
  exit 1
fi
target=$(git rev-parse "$tag^{commit}")
if [[ $fresh == 0 ]]; then
  if [[ "$(git rev-parse HEAD)" == "$target" ]]; then
    echo "Already on the newest release ($tag)."
    exit 0
  fi
  # Only forward: never an older release, never one from another line.
  if ! git merge-base --is-ancestor HEAD "$target"; then
    echo "Release $tag doesn't follow on from the version here ($(git describe --tags --always)), so it wasn't taken." >&2
    exit 1
  fi
  echo "Updating $(git describe --tags --always) → $tag:"
  git log --oneline --no-decorate "HEAD..$target" | head -20
fi
git -c advice.detachedHead=false checkout --quiet "$tag"
echo "On release $tag (signature checked)."
