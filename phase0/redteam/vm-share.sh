#!/bin/bash
# Code's share of the server on the VM: only the owner sees or sets it, odd
# values are refused, a memory share lets one workspace in and refuses the
# next one that wouldn't fit, no share falls back to MAX_WORKSPACES, and a
# disk share that's used up refuses new starts.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1"
H='content-type: application/json'
O=/tmp/jar-sho; M=/tmp/jar-shm; rm -f $O $M
ok() { echo "PASS  $1"; }
bad() { echo "FAIL  $1"; FAILED=1; }
FAILED=0
api() { $C -b $O "https://code.localhost/api$1"; }
post() { $C -b $O -H "$H" -H 'origin: https://code.localhost' -X POST -d "$2" "https://code.localhost/api$1"; }
code() { $C -o /dev/null -w '%{http_code}' "$@"; }
share() { post /server/share "$1"; }
stopall() { for id in $(api /workspaces | jq -r '.workspaces[] | select(.running) | .id'); do post /workspaces/$id/stop '{}' >/dev/null; done; sleep 3; }

$C -c $O -H "$H" -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login >/dev/null
$C -c $M -H "$H" -d '{"username":"budgettest","password":"member-password-123"}' https://code.localhost/api/login >/dev/null
api /state | grep -q '"owner":true' && ok "owner signed in" || { bad "owner login"; exit 1; }
$C -b $M https://code.localhost/api/state | grep -q '"username":"budgettest"' && ok "member signed in" || { bad "member login"; exit 1; }
share '{"memory_gb":null,"disk_gb":null}' >/dev/null
stopall

S=$(api /server)
echo "$S" | jq -e '.share.memory_mb == 0 and .share.disk_mb == 0' >/dev/null && ok "no share to start with" || bad "share: $(echo "$S" | jq -c .share)"
echo "$S" | jq -e '.using.core_mb > 0 and .using.disk_mb > 0' >/dev/null && ok "Code's use: services $(echo "$S" | jq .using.core_mb) MB, disk $(echo "$S" | jq .using.disk_mb) MB" || bad "using: $(echo "$S" | jq -c .using)"

# Owner only, and only from the console.
[ "$(code -b $M https://code.localhost/api/server)" = 403 ] && ok "member can't see the card" || bad "member saw the card"
[ "$(code -b $M -H "$H" -H 'origin: https://code.localhost' -X POST -d '{"memory_gb":4}' https://code.localhost/api/server/share)" = 403 ] && ok "member can't set the share" || bad "member set the share"
[ "$(code -b $O -H "$H" -H 'origin: https://preview.code.localhost' -X POST -d '{"memory_gb":4}' https://code.localhost/api/server/share)" = 403 ] && ok "not from a preview's address" || bad "share set from another address"

# Odd values.
for b in '{"memory_gb":1}' '{"memory_gb":100000}' '{"disk_gb":5}' '{"memory_gb":-3}' '{"disk_gb":100000}'; do
  R=$(share "$b"); echo "$R" | jq -e '.error' >/dev/null && ok "refused $b: $(echo "$R" | jq -r .error)" || bad "accepted $b"
done
[ "$(code -b $O -H "$H" -H 'origin: https://code.localhost' -X POST -d '{"memory_gb":"lots"}' https://code.localhost/api/server/share)" -ge 400 ] && ok "refused a word" || bad "accepted a word"

# A memory share with room for one workspace.
CORE=$(api /server | jq .using.core_mb)
R=$(share '{"memory_gb":2.5,"disk_gb":null}'); echo "$R" | jq -e '.share.memory_mb == 2560' >/dev/null && ok "share set to 2.5 GB" || bad "set: $R"
api /audit | jq -e '[.entries[].action] | index("Set Code'"'"'s share of the server") != null' >/dev/null && ok "audited" || bad "not audited"
if [ "$CORE" -le 1000 ]; then
  R=$($C -b $O -H 'origin: https://code.localhost' -X POST https://code.localhost/api/projects/1/workspace); echo "$R" | jq -e .id >/dev/null && ok "first workspace fits ($CORE MB + 1.5 GB)" || bad "first workspace refused: $R"
  sleep 3
  R=$($C -b $M -H 'origin: https://code.localhost' -X POST https://code.localhost/api/projects/1/workspace)
  echo "$R" | jq -r '.error // empty' | grep -q "memory share" && ok "second refused: $(echo "$R" | jq -r .error)" || bad "second workspace not refused: $R"
  api /server | jq -e '.using.committed_mb == 1536' >/dev/null && ok "card counts the open one (1.5 GB)" || bad "committed: $(api /server | jq -c .using)"
else
  bad "Code's services use $CORE MB here: too much for this test"
fi

# No share: MAX_WORKSPACES decides again, so the second one opens.
share '{"memory_gb":null,"disk_gb":null}' >/dev/null
R=$($C -b $M -H 'origin: https://code.localhost' -X POST https://code.localhost/api/projects/1/workspace); echo "$R" | jq -e .id >/dev/null && ok "no share: second workspace opens" || bad "no share, still refused: $R"
stopall

# A disk share that's used up refuses new starts. Code's use is pushed past
# the smallest share (10 GB) with a throwaway volume named like Code's.
USED=$(api /server | jq .using.disk_mb)
FILL=0
if [ "$USED" -lt 10500 ]; then
  FILL=$(( 10500 - USED ))
  docker run --rm -v huko-share-fill:/f alpine:3 sh -c "head -c ${FILL}m /dev/zero > /f/x" && echo "      (filled $FILL MB in huko-share-fill)"
  sleep 62  # Code reads its disk use once a minute
fi
share '{"memory_gb":null,"disk_gb":10}' >/dev/null
R=$($C -b $O -H 'origin: https://code.localhost' -X POST https://code.localhost/api/projects/1/workspace)
echo "$R" | jq -r '.error // empty' | grep -q "disk share" && ok "disk share used up: $(echo "$R" | jq -r .error)" || bad "disk share not enforced: $R"
api /server | jq -e '.using.disk_mb >= 10240' >/dev/null && ok "card shows Code over its disk share" || bad "disk use: $(api /server | jq -c .using)"
[ "$FILL" -gt 0 ] && docker volume rm huko-share-fill >/dev/null

share '{"memory_gb":null,"disk_gb":null}' >/dev/null
stopall
[ $FAILED = 0 ] && echo "== ALL PASS" || echo "== SOME FAILED"
