#!/bin/bash
# Invite links can be copied again: stored sealed, shown only to the owner.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1"
H='content-type: application/json'; O='origin: https://code.localhost'
J=$(grep -o "^J=[^;]*" ~/huko-code/phase0/redteam/vm-m5.sh | cut -d= -f2)
ok() { echo "PASS  $1"; }; bad() { echo "FAIL  $1"; F=1; }; F=0
ROLE=$($C -b $J https://code.localhost/api/roles | jq -r '.roles[] | select(.builtin=="developer") | .id')
T=$($C -b $J -H "$H" -H "$O" -d "{\"name\":\"Copy Test\",\"role_id\":$ROLE,\"projects\":[]}" https://code.localhost/api/invites | jq -r .token)
[ ${#T} -ge 20 ] && ok "invite made" || bad "no invite: $T"
L=$($C -b $J https://code.localhost/api/people | jq -r '.invites[] | select(.name=="Copy Test") | .token')
[ "$L" = "$T" ] && ok "owner's list gives the same link again" || bad "list token '$L'"
ROW=$(docker run --rm -v huko-code-phase0_code-data:/d:ro alpine:3 sh -c "apk add -q sqlite >/dev/null 2>&1; sqlite3 /d/code.db \"select link from invites where name='Copy Test'\"")
[[ $ROW == v1:* && $ROW != *"$T"* ]] && ok "database holds it sealed (v1:…), not readable" || bad "stored as '$ROW'"
$C -o /dev/null -w "%{http_code}" https://code.localhost/api/people | grep -q 401 && ok "signed out: no list" || bad "list open signed out"
$C -o /dev/null -w "%{http_code}" https://code.localhost/api/invite/$T | grep -q 200 && ok "the copied link opens the join page" || bad "copied link doesn't work"
ID=$($C -b $J https://code.localhost/api/people | jq -r '.invites[] | select(.name=="Copy Test") | .id')
T2=$($C -b $J -H "$O" -X POST https://code.localhost/api/invites/$ID/link | jq -r .token)
[ "$($C -o /dev/null -w '%{http_code}' https://code.localhost/api/invite/$T)" != 200 ] && ok "New link: old link stops working" || bad "old link still works"
L2=$($C -b $J https://code.localhost/api/people | jq -r ".invites[] | select(.id==$ID) | .token")
[ "$L2" = "$T2" ] && ok "list now gives the new link" || bad "list token after renew '$L2'"
$C -b $J -H "$O" -X DELETE https://code.localhost/api/invites/$ID >/dev/null
[ "$($C -o /dev/null -w '%{http_code}' https://code.localhost/api/invite/$T2)" != 200 ] && ok "cancelled: link gone" || bad "cancelled link works"
[ $F = 0 ] && echo "ALL PASS" || echo "SOME FAILED"
