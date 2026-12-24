#!/usr/bin/env bash
# Makes a release: for the maintainer, on the machine with the release key.
#
#   tools/release.sh 0.2.0
#
# Sets the version, pushes that to main, waits for the checks on GitHub to
# pass, then signs the tag v0.2.0 with the release key and pushes it. Servers
# take only signed releases (phase0/take-release.sh), so nothing reaches them
# without the checks passing and this key.
set -euo pipefail
cd "$(dirname "$0")/.."
# cargo is often only on the PATH of login shells.
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
command -v cargo >/dev/null || { echo "Install Rust (cargo) first." >&2; exit 1; }
v=${1:-}
[[ "$v" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Usage: tools/release.sh 1.2.3" >&2; exit 1; }
key=$(git config user.signingkey || true)
[[ "$(git config gpg.format)" == ssh && -f "${key/#\~/$HOME}" ]] || {
  echo "Set the release key first: git config gpg.format ssh; git config user.signingkey ~/.ssh/huko_release.pub" >&2
  exit 1
}
[[ "$(git branch --show-current)" == main ]] || { echo "Release from main." >&2; exit 1; }
[[ -z "$(git status --porcelain --untracked-files=no)" ]] || { echo "Commit or put back your changes first." >&2; exit 1; }
git fetch --quiet --tags origin
[[ "$(git rev-parse HEAD)" == "$(git rev-parse origin/main)" ]] || { echo "main here isn't the same as on GitHub: pull or push first." >&2; exit 1; }
last=$(git tag -l 'v[0-9]*' --sort=-v:refname | head -1)
if [[ -n "$last" && "$(printf '%s\n%s\n' "${last#v}" "$v" | sort -V | tail -1)" != "$v" || "v$v" == "$last" ]]; then
  echo "v$v isn't newer than $last." >&2
  exit 1
fi

# The version, everywhere it's written.
for f in crates/*/Cargo.toml; do
  sed -i "0,/^version = \".*\"/s//version = \"$v\"/" "$f"
done
cargo metadata --format-version 1 --offline >/dev/null 2>&1 || cargo metadata --format-version 1 >/dev/null
if [[ -n "$(git status --porcelain --untracked-files=no)" ]]; then
  git commit --quiet -am "Release v$v"
  git push --quiet origin main
fi
sha=$(git rev-parse HEAD)

echo "Waiting for the checks on GitHub ($sha)…"
for _ in $(seq 60); do
  run=$(gh run list --commit "$sha" --workflow Checks --json databaseId --jq '.[0].databaseId // empty')
  [[ -n "$run" ]] && break
  sleep 10
done
[[ -n "$run" ]] || { echo "The checks didn't start." >&2; exit 1; }
gh run watch "$run" --exit-status >/dev/null || {
  echo "The checks failed: no release. See the Actions tab." >&2
  exit 1
}

git tag -s "v$v" -m "huko {c}ode v$v"
git -c gpg.ssh.allowedSignersFile=release-signers verify-tag "v$v" >/dev/null 2>&1 || { echo "The tag's signature doesn't check out against release-signers." >&2; git tag -d "v$v"; exit 1; }
git push --quiet origin "v$v"
echo "Released v$v. Servers take it with ./update.sh."
