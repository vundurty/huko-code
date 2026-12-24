#!/bin/bash
# M4 end to end on the VM: a developer with folder rules (server/ Hidden,
# docs/ Read, web/ Edit) works from a view. Their workspace never holds a
# hidden file; sends outside web/ are refused; what they send becomes a real
# commit; merges and GitHub syncs reach their view; a role change makes the
# workspace start fresh. "GitHub" is a bare repo in the API's data volume.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1"
H='content-type: application/json'
J=/tmp/jar-m4o; D=/tmp/jar-m4d; rm -f $J $D
ok() { echo "PASS  $1"; }
bad() { echo "FAIL  $1"; FAILED=1; }
FAILED=0
cd ~/huko-code/phase0
dc() { docker compose -f compose.yaml -f try.yaml "$@"; }
api() { $C -b $J "https://code.localhost/api$1"; }
post() { local b=${2:-}; [ -n "$b" ] || b='{}'; $C -b $J -H "$H" -X "${3:-POST}" -d "$b" "https://code.localhost/api$1"; }
dapi() { $C -b $D "https://code.localhost/api$1"; }
dpost() { local b=${2:-}; [ -n "$b" ] || b='{}'; $C -b $D -H "$H" -X "${3:-POST}" -d "$b" "https://code.localhost/api$1"; }
inapi() { dc exec -T api sh -c "$1"; }
SECRET=TOPSECRET-M4-7f3a

$C -c $J -H "$H" -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login >/dev/null
api /state | grep -q '"owner":true' && ok "logged in as owner" || { bad "login"; exit 1; }
BRANCH=$(api /projects | jq -r '.projects[] | select(.id == 1) | .branch')

# Stand-in GitHub with the three folders.
inapi "set -e
  R=/data/repos/1.git
  git -C \$R remote get-url origin > /data/m4-orig-url
  rm -rf /data/fakegh /tmp/gh && mkdir -p /data/fakegh
  git clone -q --bare \$R /data/fakegh/1.git
  git -C \$R remote set-url origin /data/fakegh/1.git
  git clone -q /data/fakegh/1.git /tmp/gh && cd /tmp/gh && git checkout -q $BRANCH
  mkdir -p server docs web && echo $SECRET > server/keys.txt && echo 'guide' > docs/guide.md && echo 'app v1' > web/app.txt
  git add . && git -c user.name=GH -c user.email=gh@x commit -qm 'M4 folders' && git push -q origin $BRANCH" \
  && ok "stand-in GitHub with server/ docs/ web/" || { bad "fake GitHub"; exit 1; }
gh() { inapi "git -C /data/fakegh/1.git $*"; }
ghedit() { inapi "set -e; cd /tmp/gh && git pull -q && $1 && git -c user.name=GH -c user.email=gh@x commit -qam '$2' && git push -q origin $BRANCH"; }
post /projects/1/sync >/dev/null
BLOB=$(inapi "printf '$SECRET\n' | git hash-object --stdin")

# A developer with folder rules.
DEVROLE=$(api /roles | jq -r '.roles[] | select(.builtin == "developer") | .id')
MAINT=$(api /roles | jq -r '.roles[] | select(.builtin == "maintainer") | .id')
OLD=$(api /people | jq -r '.people[] | select(.username == "devm4") | .id')
[ -n "$OLD" ] && post /people/$OLD '' DELETE >/dev/null
TOKEN=$(post /invites "{\"name\":\"Dev M4\",\"role_id\":$DEVROLE,\"projects\":[1]}" | jq -r .token)
$C -c $D -H "$H" -d "{\"token\":\"$TOKEN\",\"name\":\"Dev M4\",\"username\":\"devm4\",\"password\":\"dev-password-123\"}" https://code.localhost/api/join >/dev/null
$C -c $D -H "$H" -d '{"username":"devm4","password":"dev-password-123"}' https://code.localhost/api/login >/dev/null
DEV=$(api /people | jq -r '.people[] | select(.username == "devm4") | .id')
[ -n "$DEV" ] && dapi /state | grep -q devm4 && ok "developer devm4 (#$DEV) signed in" || { bad "developer: $(dapi /state)"; exit 1; }
R=$(post /projects/1/access "{\"subject\":\"user:$DEV\",\"rules\":{\"server/\":\"Hidden\",\"docs/\":\"Read\",\"web/\":\"Edit\",\"/\":\"Read\"}}" PUT)
echo "$R" | jq -e .ok >/dev/null && ok "rules: server/ Hidden, docs/ Read, web/ Edit, top files Read" || bad "rules: $R"
dapi /projects | jq -e '.projects[] | select(.id == 1) | .can_open' | grep -q true && ok "the project can be opened" || bad "can_open: $(dapi /projects | jq -c '.projects[] | select(.id==1) | {can_open,why_not}')"

# Their workspace, from the view.
R=$(dpost /projects/1/workspace); WS=$(echo "$R" | jq -r '.id // empty')
[ -n "$WS" ] || { bad "open: $R"; exit 1; }
for i in $(seq 1 90); do dapi /workspaces | jq -e --argjson w "$WS" '.workspaces[] | select(.id == $w) | .ready' | grep -q true && break; sleep 2; done
CT=$(docker ps -q --filter label=huko.workspace=$WS)
[ -n "$CT" ] && ok "developer's workspace $WS ready" || { bad "workspace not running"; exit 1; }
inws() { docker exec $CT sh -c "cd /workspace/project && $1"; }
[ "$(docker inspect $CT --format '{{range .Mounts}}{{if eq .Destination "/srv/origin.git"}}{{.RW}}{{end}}{{end}}')" = false ] && ok "origin mounted read-only" || bad "origin mount"
docker exec $CT sh -c "git -C /srv/origin.git log --oneline -1" | grep -q "as you see it" && ok "origin is the view: $(docker exec $CT git -C /srv/origin.git log -1 --format=%s)" || bad "origin isn't the view"
docker exec $CT sh -c "git -C /srv/origin.git cat-file --batch-all-objects --batch-check='%(objectname)'" | grep -q "$BLOB" && bad "hidden blob in the view repo" || ok "no hidden blob anywhere in the view repo"
docker exec $CT sh -c "git -C /srv/origin.git log --all -p" | grep -q "$SECRET" && bad "secret in the view history" || ok "secret nowhere in the view history"
inapi "git -C /data/repos/1.git cat-file -t $BLOB" | grep -q blob && ok "(the hidden blob is in the real repo: the check works)" || bad "control"
inws "test ! -e server && test -f web/app.txt && test -f docs/guide.md" && ok "clone: web/ and docs/, no server/" || bad "clone files: $(inws 'ls')"
inws "git log --all -p" | grep -q "$SECRET" && bad "secret in the workspace" || ok "secret nowhere in the workspace"
S=$(docker exec $CT cat /home/node/.local/share/code-server/User/settings.json)
echo "$S" | jq -e '."files.readonlyInclude"."docs/**"' >/dev/null && ! echo "$S" | jq -e '."files.readonlyInclude"."web/**"' >/dev/null \
  && ok "editor: docs/ read-only, web/ not ($(echo "$S" | jq -c '."files.readonlyInclude" | keys'))" || bad "readonly: $(echo "$S" | jq -c '."files.readonlyInclude"')"

# Sends outside web/ are refused, naming the files.
inws "echo 'app v2' > web/app.txt && echo 'my notes' >> docs/guide.md && mkdir -p server && echo x > server/new.txt"
R=$(dpost /workspaces/$WS/send '{"title":"M4: change the app"}')
E=$(echo "$R" | jq -r '.error // empty')
echo "$E" | grep -q "docs/guide.md" && echo "$E" | grep -q "server/new.txt" && ! echo "$E" | grep -q "web/app.txt" && ok "refused: $E" || bad "refusal: $R"
inws "git checkout -q HEAD~1 -- docs/guide.md && git rm -rq server && git commit -qm 'Undo outside web'"
R=$(dpost /workspaces/$WS/send '{"title":"M4: change the app","body":"From a view."}'); RV=$(echo "$R" | jq -r '.id // empty')
[ -n "$RV" ] && ok "sent as review #$RV" || { bad "send: $R"; exit 1; }
HEAD=$(api /reviews/$RV | jq -r .head)
[ "$(inapi "git -C /data/repos/1.git show $HEAD:server/keys.txt")" = "$SECRET" ] && ok "the real commit keeps server/keys.txt" || bad "real commit lost the hidden file"
[ "$(inapi "git -C /data/repos/1.git rev-parse $HEAD^1")" = "$(gh rev-parse $BRANCH)" ] && ok "built on the real $BRANCH" || bad "parent"
[ "$(inapi "git -C /data/repos/1.git log -1 --format=%an $HEAD")" = "Dev M4" ] && ok "authored by Dev M4" || bad "author"
G=$(api /reviews/$RV)
[ "$(echo "$G" | jq -r '.files | map(.path) | join(",")')" = "web/app.txt" ] && ok "owner sees one file: web/app.txt" || bad "files: $(echo "$G" | jq -c .files)"
[ "$(echo "$G" | jq -r .merge.state)" = clean ] && ok "merges cleanly" || bad "merge: $(echo "$G" | jq -c .merge)"
R=$(dpost /workspaces/$WS/send '{"title":"M4: change the app"}')
echo "$R" | grep -q "Nothing new" && ok "same work again: nothing new" || bad "resend: $R"

# What the developer sees of reviews.
[ "$(dapi /reviews/$RV | jq -r .can.read_log)" = false ] && ok "developer can't read check logs" || bad "read_log"
post /projects/1/checks '{"command":"echo checked"}' PUT >/dev/null
dpost /reviews/$RV/checks >/dev/null; sleep 8
[ "$($C -b $D -o /dev/null -w '%{http_code}' https://code.localhost/api/reviews/$RV/checks/log)" = 403 ] && ok "check log refused to the developer" || bad "check log open"
api /reviews/$RV/checks/log | jq -e .log >/dev/null && ok "owner reads it: $(api /reviews/$RV | jq -r '.checks[0].state // .checks.state // "?"')" || bad "owner log"
post /projects/1/checks '{"command":""}' PUT >/dev/null
OTHER=$(api '/reviews?state=merged' | jq -r '[.reviews[] | select(.author != "Dev M4")][0].id // empty')
if [ -n "$OTHER" ]; then
  [ "$($C -b $D -o /dev/null -w '%{http_code}' https://code.localhost/api/reviews/$OTHER)" = 404 ] && ok "someone else's review: not found" || bad "sees review #$OTHER"
fi
[ "$(dapi '/reviews?state=open' | jq '[.reviews[] | select(.author != "Dev M4")] | length')" = 0 ] && ok "list shows only their own" || bad "list"

# GitHub moves the hidden file, then the owner merges.
ghedit "echo $SECRET-2 >> server/keys.txt" "Secret moves"
R=$(post /reviews/$RV/merge); SHA=$(echo "$R" | jq -r '.sha // empty')
[ -n "$SHA" ] && [ "$(gh rev-parse $BRANCH)" = "$SHA" ] && ok "merged and pushed: ${SHA:0:7}" || bad "merge: $R"
D2=$(dapi /reviews/$RV/diff | jq -r .diff)
echo "$D2" | grep -q "app v2" && ! echo "$D2" | grep -q "server/" && ok "merged review's diff: only web/app.txt" || bad "merged diff: $(echo "$D2" | grep '^diff')"
sleep 3
inws "git fetch -q origin && git merge -q --no-edit origin/$BRANCH" && ok "developer got the latest from their view"
inws "test ! -e server && grep -q 'app v2' web/app.txt" && ok "latest has their merged change, still no server/" || bad "after merge: $(inws 'ls; cat web/app.txt')"
docker exec $CT sh -c "git -C /srv/origin.git log --all -p" | grep -q "$SECRET" && bad "secret reached the view" || ok "the moved secret didn't reach the view"

# A GitHub change in web/ reaches the view on sync.
ghedit "echo 'from GitHub' >> web/app.txt" "GitHub edits web"
post /projects/1/sync >/dev/null
inws "git fetch -q origin && git merge -q --no-edit origin/$BRANCH && grep -q 'from GitHub' web/app.txt" && ok "a GitHub change in web/ reached the view on sync" || bad "sync to view"

# The owner hides docs/: the next view drops it.
post /projects/1/access "{\"subject\":\"user:$DEV\",\"rules\":{\"server/\":\"Hidden\",\"docs/\":\"Hidden\",\"web/\":\"Edit\",\"/\":\"Read\"}}" PUT >/dev/null
sleep 3
inws "git fetch -q origin && git merge -q --no-edit origin/$BRANCH && test ! -e docs" && ok "docs/ hidden now: gone from the view" || bad "rules change: $(inws 'ls')"

# Role change: the workspace has to start fresh.
post /people/$DEV/project "{\"project_id\":1,\"role_id\":$MAINT}" PUT >/dev/null
for i in $(seq 1 20); do [ -z "$(docker ps -q --filter label=huko.workspace=$WS)" ] && break; sleep 2; done
[ -z "$(docker ps -q --filter label=huko.workspace=$WS)" ] && ok "workspace stopped after the role change" || bad "still running"
R=$(dpost /projects/1/workspace)
echo "$R" | grep -q "start fresh" && ok "open refused: $(echo "$R" | jq -r .error | cut -c1-80)…" || bad "open after role change: $R"
dpost /workspaces/$WS/reset >/dev/null
inapi "test ! -e /data/views/1-$DEV.git && ! git -C /data/repos/1.git rev-parse -q --verify refs/views/$DEV" && ok "view repo and chain removed with the workspace" || bad "view left behind"

# Clean up: the developer, the stand-in GitHub.
post /people/$DEV '' DELETE >/dev/null
inapi 'git -C /data/repos/1.git remote set-url origin "$(cat /data/m4-orig-url)" && rm -rf /data/fakegh /data/m4-orig-url /tmp/gh' && ok "origin put back"
post /projects/1/sync >/dev/null
echo "      sync: $(api /projects | jq -c '.projects[] | select(.id == 1) | {synced, sync_error}')"
[ $FAILED = 0 ] && echo "ALL PASS" || echo "SOME FAILED"
