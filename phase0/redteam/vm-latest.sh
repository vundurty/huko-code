#!/bin/bash
# A developer whose folders are all hidden gets an empty workspace; when the
# owner opens folders, the workspace sees main move on (what the {c}ode
# extension tells them about) and, opened again, has the files by itself.
# A workspace with work of its own is never moved.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1"
H='content-type: application/json'
J=/tmp/jar-lto; D=/tmp/jar-ltd; rm -f $J $D
ok() { echo "PASS  $1"; }
bad() { echo "FAIL  $1"; FAILED=1; }
FAILED=0
api() { $C -b $J "https://code.localhost/api$1"; }
post() { local b=${2:-}; [ -n "$b" ] || b='{}'; $C -b $J -H "$H" -X "${3:-POST}" -d "$b" "https://code.localhost/api$1"; }
dapi() { $C -b $D "https://code.localhost/api$1"; }
dpost() { local b=${2:-}; [ -n "$b" ] || b='{}'; $C -b $D -H "$H" -X "${3:-POST}" -d "$b" "https://code.localhost/api$1"; }
rules() { post /projects/1/access "{\"subject\":\"user:$DEV\",\"rules\":$1}" PUT; }
inws() { docker exec huko-ws-$WS sh -c "cd /workspace/project && $1"; }
open_ws() {
  R=$(dpost /projects/1/workspace); WS=$(echo "$R" | jq -r '.id // empty')
  [ -n "$WS" ] || { bad "open: $R"; exit 1; }
  for i in $(seq 1 90); do dapi /workspaces | jq -e --argjson w "$WS" '.workspaces[] | select(.id == $w) | .ready' | grep -q true && return 0; sleep 2; done
  bad "workspace $WS not ready"; exit 1
}
stop_ws() { dpost /workspaces/$WS/stop >/dev/null; sleep 3; }

$C -c $J -H "$H" -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login >/dev/null
api /state | grep -q '"owner":true' && ok "owner signed in" || { bad "login"; exit 1; }
DEVROLE=$(api /roles | jq -r '.roles[] | select(.builtin == "developer") | .id')
OLD=$(api /people | jq -r '.people[] | select(.username == "devlt") | .id')
[ -n "$OLD" ] && post /people/$OLD '' DELETE >/dev/null
TOKEN=$(post /invites "{\"name\":\"Dev Latest\",\"role_id\":$DEVROLE,\"projects\":[1]}" | jq -r .token)
$C -c $D -H "$H" -d "{\"token\":\"$TOKEN\",\"name\":\"Dev Latest\",\"username\":\"devlt\",\"password\":\"dev-password-123\"}" https://code.localhost/api/join >/dev/null
$C -c $D -H "$H" -d '{"username":"devlt","password":"dev-password-123"}' https://code.localhost/api/login >/dev/null
DEV=$(api /people | jq -r '.people[] | select(.username == "devlt") | .id')
[ -n "$DEV" ] && ok "developer devlt (#$DEV)" || { bad "developer"; exit 1; }

# Everything hidden: an empty workspace.
TOP=$(api "/projects/1/access?subject=user:$DEV" | jq -c '[.folders[].path] | map({(.): "Hidden"}) | add + {"/": "Hidden"}')
rules "$TOP" | jq -e .ok >/dev/null && ok "all folders Hidden for devlt" || bad "rules"
open_ws
[ "$(inws 'ls -A | grep -v "^.git$" | wc -l')" = 0 ] && ok "workspace opens empty" || bad "not empty: $(inws 'ls -A' | paste -sd' ')"

# The owner opens everything: the workspace sees main move on.
rules '{"/":"Edit"}' | jq -e .ok >/dev/null && ok "owner opens everything (top folder Edit)" || bad "rules"
sleep 2
AHEAD=$(inws 'git fetch -q origin && git rev-list --count HEAD..@{upstream}')
[ "$AHEAD" -gt 0 ] && ok "workspace sees $AHEAD new on main (the extension's prompt)" || bad "nothing new seen: $AHEAD"

# Opened again: the files are there by themselves.
stop_ws; open_ws
N=$(inws 'ls -A | grep -v "^.git$" | wc -l')
[ "$N" -gt 0 ] && ok "reopened: $N files and folders, no button needed" || bad "still empty after reopening"
[ "$(inws 'git rev-list --count HEAD..@{upstream}')" = 0 ] && ok "up to date with main" || bad "still behind"

# The owner hides folders again: gone from the workspace once it reopens.
rules "$TOP" >/dev/null; sleep 2
stop_ws; open_ws
[ "$(inws 'ls -A | grep -v "^.git$" | wc -l')" = 0 ] && ok "hidden again: gone after reopening" || bad "hidden folders still there: $(inws 'ls -A' | paste -sd' ')"

# Work of their own is never moved.
rules '{"/":"Edit"}' >/dev/null; sleep 2
inws 'echo mine > mine.txt'
BEFORE=$(inws 'git rev-parse HEAD')
stop_ws; open_ws
[ "$(inws 'git rev-parse HEAD')" = "$BEFORE" ] && ok "with an unsaved file: not moved" || bad "moved over their work"
[ "$(inws 'cat mine.txt')" = mine ] && ok "their file is still there" || bad "their file is gone"

stop_ws
post /people/$DEV '' DELETE >/dev/null
[ $FAILED = 0 ] && echo "== ALL PASS" || echo "== SOME FAILED"
