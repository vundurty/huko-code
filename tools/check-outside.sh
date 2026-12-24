#!/usr/bin/env bash
# Fails if the code names an outside address that isn't in
# tools/outside-addresses.txt. Run by GitHub's checks on every change, so a
# new place Code talks to is always written down (and seen in review).
#
#   tools/check-outside.sh
set -euo pipefail
cd "$(dirname "$0")/.."

allowed=$(sed -e 's/#.*//' tools/outside-addresses.txt | awk 'NF {print $1}' | sort -u)

# Every tracked file except docs, licences, lockfiles and pictures. The VM
# test scripts (phase0/redteam) only ever talk to the test server itself.
mapfile -t files < <(git ls-files | grep -vE '(^|/)(LICENSE|ADDITIONAL-TERMS\.md)$|\.md$|(^|/)[^/]*lock[^/]*$|\.(png|jpe?g|svg|ico|woff2?|ttf)$|^phase0/redteam/')

found=$(grep -oIhE 'https?://[A-Za-z0-9.-]+' "${files[@]}" 2>/dev/null | sed -E 's#^https?://##' | tr 'A-Z' 'a-z' | sort -u)

bad=()
for h in $found; do
  case $h in
    *.) continue ;;                                   # a name being built (ws.$DOMAIN)
    *.*) ;;
    *) continue ;;                                    # Code's own containers (api, runner…)
  esac
  case $h in
    localhost | *.localhost | host.docker.internal) continue ;;
    127.* | 10.* | 192.168.* | 172.1[6-9].* | 172.2[0-9].* | 172.3[01].*) continue ;;
    example.com | *.example.com | *.example.com.* | *.example | *.invalid) continue ;;
  esac
  grep -qxF "$h" <<<"$allowed" || bad+=("$h")
done

if ((${#bad[@]})); then
  echo "The code names outside addresses that aren't in tools/outside-addresses.txt:" >&2
  for h in "${bad[@]}"; do
    echo "  $h   (in: $(grep -lIF "://$h" "${files[@]}" | tr '\n' ' '))" >&2
  done
  echo "If Code really needs to reach it, add it there with the reason, and to README's" >&2
  echo "\"What Code sends, and to whom\"." >&2
  exit 1
fi
echo "Outside addresses: nothing new ($(wc -l <<<"$allowed") listed in tools/outside-addresses.txt)."
