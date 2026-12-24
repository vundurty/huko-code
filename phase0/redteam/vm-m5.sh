#!/bin/bash
# M5 end to end on the VM: send work from a workspace for review, look at it,
# update it, merge it and push, a clash, close and reopen. "GitHub" is a bare
# repo inside the API's data volume for this test (the project's origin is
# pointed at it, then put back), so nothing reaches the real GitHub.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1"
H='content-type: application/json'
J=/tmp/jar-m5; rm -f $J
ok() { echo "PASS  $1"; }
bad() { echo "FAIL  $1"; FAILED=1; }
FAILED=0
cd ~/huko-code/phase0
dc() { docker compose -f compose.yaml -f try.yaml "$@"; }
api() { $C -b $J "$@"; }
post() { local b=${2:-}; [ -n "$b" ] || b='{}'; $C -b $J -H "$H" -d "$b" "https://code.localhost/api$1"; }

$C -c $J -H "$H" -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login >/dev/null
api https://code.localhost/api/state | grep -q '"owner":true' && ok "logged in as owner" || { bad "login"; exit 1; }
echo "      api git: $(dc exec -T api git --version)"

BRANCH=$(api https://code.localhost/api/projects | jq -r '.projects[] | select(.id == 1) | .branch')
# The stand-in GitHub.
dc exec -T api sh -c '
  set -e
  R=/data/repos/1.git
  git -C $R remote get-url origin > /data/m5-orig-url
  rm -rf /data/fakegh && mkdir -p /data/fakegh
  git clone -q --bare $R /data/fakegh/1.git
  git -C $R remote set-url origin /data/fakegh/1.git' && ok "stand-in GitHub ready (branch $BRANCH)" || { bad "fake GitHub"; exit 1; }
gh() { dc exec -T api git -C /data/fakegh/1.git "$@"; }
# Leftovers from earlier runs off main, so each run starts the same.
dc exec -T api sh -c "set -e; rm -rf /tmp/gh0 && git clone -q /data/fakegh/1.git /tmp/gh0 && cd /tmp/gh0 && git checkout -q $BRANCH && git rm -rq --ignore-unmatch m5-test.txt m5-other.txt m5-third.txt web server docs && (git diff --cached --quiet || git -c user.name=GH -c user.email=gh@x commit -qm 'Clear test files') && git push -q origin $BRANCH; rm -rf /tmp/gh0"
post /projects/1/sync >/dev/null

R=$(api -X POST https://code.localhost/api/projects/1/workspace); WS=$(echo "$R" | jq -r .id)
for i in $(seq 1 90); do api https://code.localhost/api/workspaces | jq -e --argjson w "$WS" '.workspaces[] | select(.id == $w) | .ready' | grep -q true && break; sleep 2; done
CT=$(docker ps -q --filter label=huko.workspace=$WS)
[ -n "$CT" ] && ok "workspace $WS ready" || { bad "workspace not running"; exit 1; }
inws() { docker exec $CT sh -c "cd /workspace/project && $1"; }
inws "git fetch -q origin && git checkout -q $BRANCH 2>/dev/null; git reset -q --hard origin/$BRANCH && git clean -fdq" && ok "workspace reset to $BRANCH"
# Built in since the image was slimmed, so --list-extensions doesn't show it.
V=$(docker exec $CT jq -r .version /usr/lib/code-server/lib/vscode/extensions/huko.code/package.json 2>/dev/null)
[ "$V" = 0.2.1 ] && ok "{c}ode extension 0.2.1 in the workspace (built in)" || bad "extension version: $V"

# Nothing changed yet.
R=$(post /workspaces/$WS/send '{"title":"Nothing"}')
echo "$R" | grep -q "Nothing to send" && ok "nothing to send: $(echo "$R" | jq -r .error)" || bad "empty send: $R"
R=$(post /workspaces/$WS/send '{"title":"   "}')
echo "$R" | jq -e .error >/dev/null && ok "empty title refused" || bad "empty title: $R"

# Unsaved work is saved and sent.
inws "printf 'line one\nline two\n' > m5-test.txt"
R=$(post /workspaces/$WS/send '{"title":"M5 test: add a file","body":"Try it."}'); RV=$(echo "$R" | jq -r '.id // empty')
[ -n "$RV" ] && [ "$(echo "$R" | jq -r .updated)" = false ] && ok "sent as review #$RV" || { bad "send: $R"; exit 1; }
[ "$(inws 'git log -1 --format=%s')" = "M5 test: add a file" ] && ok "unsaved changes committed with the title" || bad "commit title"
G=$(api https://code.localhost/api/reviews/$RV)
[ "$(echo "$G" | jq -r '.files | map(.path) | join(",")')" = "m5-test.txt" ] && ok "review lists the file" || bad "files: $(echo "$G" | jq -c .files)"
[ "$(echo "$G" | jq -r .merge.state)" = clean ] && ok "merges cleanly" || bad "merge state: $(echo "$G" | jq -c .merge)"
[ "$(echo "$G" | jq '.commits | length')" = 1 ] && ok "one commit" || bad "commits: $(echo "$G" | jq -c .commits)"
dc exec -T api git -C /data/repos/1.git rev-parse -q --verify refs/reviews/$RV >/dev/null && ok "kept at refs/reviews/$RV" || bad "review ref"
dc exec -T api sh -c "git -C /data/repos/1.git for-each-ref refs/incoming | grep -q ." && bad "incoming refs left behind" || ok "no incoming refs left"
api https://code.localhost/api/reviews | jq -e --argjson r "$RV" '.reviews[] | select(.id == $r)' >/dev/null && ok "in the open list" || bad "list"

R=$(post /workspaces/$WS/send '{"title":"M5 test: add a file"}')
echo "$R" | grep -q "Nothing new" && ok "same work again: $(echo "$R" | jq -r .error)" || bad "resend: $R"

inws "echo 'line three' >> m5-test.txt"
R=$(post /workspaces/$WS/send '{"title":"M5 test: add a file, three lines"}')
[ "$(echo "$R" | jq -r .id)" = "$RV" ] && [ "$(echo "$R" | jq -r .updated)" = true ] && ok "second send updates #$RV" || bad "update: $R"
[ "$(api https://code.localhost/api/workspaces/$WS/review | jq -r .review.id)" = "$RV" ] && ok "editor sees its open review" || bad "workspace review"
api https://code.localhost/api/reviews/$RV/diff | jq -r .diff | grep -q '^+line three' && ok "diff has the new line" || bad "diff"

post /reviews/$RV/comment '{"text":"Looks good."}' | jq -e .ok >/dev/null && ok "comment" || bad "comment"
R=$(post /reviews/$RV/approve '{}')
echo "$R" | grep -q "your own" && ok "can't approve own work" || bad "self-approve: $R"

# Merge: GitHub first, then the server's branch.
R=$(post /reviews/$RV/merge); SHA=$(echo "$R" | jq -r '.sha // empty')
[ -n "$SHA" ] && ok "merged: ${SHA:0:7}" || { bad "merge: $R"; }
[ "$(gh rev-parse $BRANCH)" = "$SHA" ] && ok "pushed to (stand-in) GitHub" || bad "GitHub has $(gh rev-parse $BRANCH)"
[ "$(gh rev-list --parents -n 1 $SHA | wc -w)" = 3 ] && ok "a merge commit (two parents)" || bad "not a merge commit"
gh log -1 --format=%B $SHA | grep -q "Merge review #$RV" && ok "message: $(gh log -1 --format=%s $SHA)" || bad "merge message"
G=$(api https://code.localhost/api/reviews/$RV)
[ "$(echo "$G" | jq -r .state)" = merged ] && [ "$(echo "$G" | jq '.files | length')" = 1 ] && ok "review merged, its file still shown" || bad "after merge: $(echo "$G" | jq -c '{state,files}')"
R=$(post /reviews/$RV/merge)
echo "$R" | jq -e .error >/dev/null && ok "can't merge twice" || bad "merged twice: $R"

# Get the latest, then the next send carries only what's new.
inws "git fetch -q origin && git merge -q --no-edit origin/$BRANCH" && ok "workspace got the latest"
inws "echo 'from the workspace' > m5-other.txt"
R=$(post /workspaces/$WS/send '{"title":"M5 test: another file"}'); RV2=$(echo "$R" | jq -r '.id // empty')
[ -n "$RV2" ] && [ "$RV2" != "$RV" ] && ok "new review #$RV2" || bad "second review: $R"
[ "$(api https://code.localhost/api/reviews/$RV2 | jq '.commits | length')" = 1 ] && ok "only the new commit in it" || bad "commits: $(api https://code.localhost/api/reviews/$RV2 | jq -c '.commits')"

# A clash: GitHub changes the same line meanwhile.
dc exec -T api sh -c "set -e; rm -rf /tmp/gh && git clone -q /data/fakegh/1.git /tmp/gh && cd /tmp/gh && git checkout -q $BRANCH && sed -i 's/line one/line ONE (GitHub)/' m5-test.txt && git -c user.name=GH -c user.email=gh@x commit -qam 'GitHub edit' && git push -q origin $BRANCH" && ok "GitHub moved on"
inws "sed -i 's/line one/line 1 (workspace)/' m5-test.txt"
post /workspaces/$WS/send '{"title":"M5 test: another file"}' >/dev/null
post /reviews/$RV2/merge >/tmp/m5-merge.json
grep -q "clashes" /tmp/m5-merge.json && ok "clash refused: $(jq -r .error /tmp/m5-merge.json | cut -c1-90)…" || bad "clash merge: $(cat /tmp/m5-merge.json)"
[ "$(api https://code.localhost/api/reviews/$RV2 | jq -r '.merge.state + ":" + (.merge.files // [] | join(","))')" = "conflicts:m5-test.txt" ] && ok "page shows the clash in m5-test.txt" || bad "conflict state: $(api https://code.localhost/api/reviews/$RV2 | jq -c .merge)"
[ "$(gh log -1 --format=%s $BRANCH)" = "GitHub edit" ] && ok "GitHub untouched by the refused merge" || bad "GitHub changed"

# Fix the clash in the workspace and merge.
inws "git checkout -q -- . && git fetch -q origin && git merge -q --no-edit origin/$BRANCH; sed -i 's/^<<<<<<<.*//; s/^=======$//; s/^>>>>>>>.*//' m5-test.txt; true"
post /workspaces/$WS/send '{"title":"M5 test: another file, clash fixed"}' >/dev/null
R=$(post /reviews/$RV2/merge)
echo "$R" | jq -e .sha >/dev/null && ok "merged after the fix" || bad "merge after fix: $R"

# Close and reopen.
inws "echo x > m5-third.txt"
RV3=$(post /workspaces/$WS/send '{"title":"M5 test: to close"}' | jq -r .id)
post /reviews/$RV3/close | jq -e .ok >/dev/null && [ "$(api https://code.localhost/api/reviews/$RV3 | jq -r .state)" = closed ] && ok "closed #$RV3" || bad "close"
post /reviews/$RV3/reopen | jq -e .ok >/dev/null && [ "$(api https://code.localhost/api/reviews/$RV3 | jq -r .state)" = open ] && ok "reopened #$RV3" || bad "reopen"
post /reviews/$RV3/close >/dev/null

# Doors.
[ "$($C -o /dev/null -w '%{http_code}' https://code.localhost/api/reviews)" = 401 ] && ok "reviews need a login" || bad "reviews without login"
docker exec $CT sh -c 'curl -s -m 3 http://runner:8070/workspaces >/dev/null' && bad "workspace reached the runner" || ok "workspace can't reach the runner"
api https://code.localhost/api/audit | grep -q "Merged a review" && ok "merges are in the audit log" || bad "audit"

# Put the real origin back and the server's copy back to it.
dc exec -T api sh -c 'git -C /data/repos/1.git remote set-url origin "$(cat /data/m5-orig-url)" && rm -rf /data/fakegh /data/m5-orig-url' && ok "origin put back"
post /projects/1/sync >/dev/null
echo "      sync: $(api https://code.localhost/api/projects | jq -c '.projects[] | select(.id == 1) | {synced, sync_error}')"
[ $FAILED = 0 ] && echo "ALL PASS" || echo "SOME FAILED"
