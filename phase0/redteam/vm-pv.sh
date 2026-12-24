#!/bin/bash
# M4 slice 6 on the VM: previews. A developer with folder rules (server/
# Hidden, web/ Edit, top files Read) previews unsaved work; the owner previews
# their review. Checks: snapshot commits nothing in the workspace, the
# Edit-folder rule, the cookie and one-time link, forged upstream headers,
# who may see what, the preview container's isolation, the console's Origin
# guard, stop, and clean-up after merge and workspace delete.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1 --resolve preview.code.localhost:443:127.0.0.1"
H='content-type: application/json'
J=/tmp/jar-pvo; D=/tmp/jar-pvd; P=/tmp/jar-pvp; Q=/tmp/jar-pvq; rm -f $J $D $P $Q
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
SECRET=TOPSECRET-PV-41c9
wait_ready() { # $1 = api function, $2 = key
  for i in $(seq 1 150); do $1 /previews/$2 | jq -e .ready 2>/dev/null | grep -q true && return 0; sleep 2; done; return 1; }

$C -c $J -H "$H" -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login >/dev/null
api /state | grep -q '"owner":true' && ok "logged in as owner" || { bad "login"; exit 1; }
BRANCH=$(api /projects | jq -r '.projects[] | select(.id == 1) | .branch')

# Stand-in GitHub: the starter app plus server/ (hidden) and web/ (editable).
inapi "set -e
  R=/data/repos/1.git
  git -C \$R remote get-url origin > /data/pv-orig-url
  rm -rf /data/fakegh /tmp/gh && mkdir -p /data/fakegh
  git clone -q --bare \$R /data/fakegh/1.git
  git -C \$R remote set-url origin /data/fakegh/1.git
  git clone -q /data/fakegh/1.git /tmp/gh && cd /tmp/gh && git checkout -q $BRANCH
  mkdir -p server web && echo $SECRET > server/keys.txt && echo 'app v1' > web/app.txt
  git add . && git -c user.name=GH -c user.email=gh@x commit -qm 'PV folders' && git push -q origin $BRANCH" \
  && ok "stand-in GitHub: starter app, server/ and web/" || { bad "fake GitHub"; exit 1; }
post /projects/1/sync >/dev/null

# The origin guard: writes only from the console's own page.
R=$($C -b $J -H "$H" -H 'origin: https://preview.code.localhost' -H 'sec-fetch-site: same-site' -X PUT -d '{"command":"echo hi"}' -w ' %{http_code}' https://code.localhost/api/projects/1/checks)
echo "$R" | grep -q "403" && echo "$R" | grep -q "own pages" && ok "write from preview.code.localhost refused: $R" || bad "origin guard: $R"
R=$($C -b $J -H "$H" -H 'origin: https://code.localhost' -H 'sec-fetch-site: same-origin' -X PUT -d '{"command":""}' -w ' %{http_code}' https://code.localhost/api/projects/1/checks)
echo "$R" | grep -q "200" && ok "same write from code.localhost allowed" || bad "console write: $R"

# Preview settings.
R=$(post /projects/1/preview '{"command":"npm install --no-audit --no-fund && npm run dev -- --port 3000","port":3000}' PUT)
echo "$R" | jq -e .ok >/dev/null && ok "preview command set" || bad "settings: $R"
[ "$(api /projects/1 | jq -r .preview_port)" = 3000 ] && api /projects | jq -e '.projects[] | select(.id == 1) | .has_preview' | grep -q true && ok "project shows has_preview, port 3000" || bad "project detail"
R=$(post /projects/1/preview '{"command":"x","port":80}' PUT); echo "$R" | grep -q "1024" && ok "port 80 refused" || bad "port check: $R"

# A developer with folder rules.
DEVROLE=$(api /roles | jq -r '.roles[] | select(.builtin == "developer") | .id')
OLD=$(api /people | jq -r '.people[] | select(.username == "devpv") | .id')
[ -n "$OLD" ] && post /people/$OLD '' DELETE >/dev/null
TOKEN=$(post /invites "{\"name\":\"Dev PV\",\"role_id\":$DEVROLE,\"projects\":[1]}" | jq -r .token)
$C -c $D -H "$H" -d "{\"token\":\"$TOKEN\",\"name\":\"Dev PV\",\"username\":\"devpv\",\"password\":\"dev-password-123\"}" https://code.localhost/api/join >/dev/null
$C -c $D -H "$H" -d '{"username":"devpv","password":"dev-password-123"}' https://code.localhost/api/login >/dev/null
DEV=$(api /people | jq -r '.people[] | select(.username == "devpv") | .id')
post /projects/1/access "{\"subject\":\"user:$DEV\",\"rules\":{\"server/\":\"Hidden\",\"web/\":\"Edit\",\"/\":\"Read\",\"src/\":\"Read\"}}" PUT | jq -e .ok >/dev/null \
  && ok "developer devpv (#$DEV): server/ Hidden, web/ Edit, the rest Read" || bad "rules"
R=$(dpost /projects/1/workspace); WS=$(echo "$R" | jq -r '.id // empty')
[ -n "$WS" ] || { bad "open: $R"; exit 1; }
for i in $(seq 1 90); do dapi /workspaces | jq -e --argjson w "$WS" '.workspaces[] | select(.id == $w) | .ready' | grep -q true && break; sleep 2; done
CT=$(docker ps -q --filter label=huko.workspace=$WS)
[ -n "$CT" ] && ok "developer's workspace $WS ready" || { bad "workspace not running"; exit 1; }
inws() { docker exec $CT sh -c "cd /workspace/project && $1"; }
inws "test ! -e server" && ok "(their workspace has no server/)" || bad "server/ in the workspace"

# A Read file changed: the preview is refused, naming it.
inws "echo '<!-- mine -->' >> index.html && echo 'preview v2' > web/app.txt"
R=$(dpost /workspaces/$WS/preview); echo "$R" | jq -r '.error // empty' | grep -q "index.html" && ok "refused: $(echo "$R" | jq -r .error | cut -c1-110)" || bad "Read-file preview: $R"
inws "git checkout -q -- index.html"

# Unsaved work in web/: the preview runs it, and nothing is committed there.
BEFORE=$(inws "git rev-parse HEAD; git status --porcelain")
R=$(dpost /workspaces/$WS/preview); KEY=$(echo "$R" | jq -r '.key // empty')
[ "$KEY" = "w$WS" ] && ok "preview of their work started ($KEY)" || { bad "preview: $R"; exit 1; }
[ "$(inws "git rev-parse HEAD; git status --porcelain")" = "$BEFORE" ] && ok "workspace untouched: same HEAD, change still unsaved" || bad "workspace changed: $(inws 'git log --oneline -2; git status --short')"
wait_ready dapi $KEY && ok "preview ready" || { bad "not ready: $(dapi /previews/$KEY | jq -c '{running,ready,exit_code}')"; dapi /previews/$KEY | jq -r .log | tail -20; exit 1; }
dapi /previews/$KEY | jq -r .log | grep -q "npm install" && ok "log shows the command's output" || bad "log"
PC=$(docker ps -q --filter label=huko.preview=$KEY)

# The preview container.
[ "$(docker inspect $PC --format '{{.HostConfig.ReadonlyRootfs}} {{len .HostConfig.CapDrop}}')" = "true 1" ] && ok "read-only root, capabilities dropped" || bad "container settings"
docker exec $PC sh -c 'env' | grep -qiE 'API_KEY|TOKEN|BASE_URL' && bad "key-like settings in the preview: $(docker exec $PC env | grep -iE 'API_KEY|TOKEN|BASE_URL')" || ok "no keys, tokens or AI addresses in its environment"
docker exec $PC sh -c 'getent hosts model-proxy' >/dev/null && bad "model proxy reachable" || ok "model proxy not reachable"
docker exec $PC sh -c 'curl -s -m 5 -o /dev/null https://example.com' && bad "internet reachable" || ok "no internet"
docker exec $PC sh -c "getent hosts ws-$WS" >/dev/null && bad "workspace reachable from the preview" || ok "workspace not reachable from the preview"
docker exec $PC sh -c 'curl -s -m 5 -o /dev/null http://api:8090/' && bad "API reachable" || ok "API not reachable"

# Who may see it.
[ "$($C -b $J -o /dev/null -w '%{http_code}' https://code.localhost/api/previews/$KEY)" = 404 ] && ok "owner can't open the developer's work preview" || bad "owner sees work preview"
[ "$($C -b $J -o /dev/null -w '%{http_code}' -X POST -H "$H" -d '{}' https://code.localhost/api/previews/$KEY/open)" = 404 ] && ok "owner gets no link to it" || bad "owner link"

# The preview site.
R=$($C -o /dev/null -w '%{http_code}' https://preview.code.localhost/); [ "$R" = 403 ] && ok "no cookie: 403 page" || bad "no cookie: $R"
R=$($C -H "X-Huko-Upstream: pv-$KEY:3000" https://preview.code.localhost/web/app.txt)
echo "$R" | grep -q "preview v2" && bad "forged upstream header reached the preview" || ok "forged X-Huko-Upstream ignored ($(echo "$R" | grep -o '<h1[^<]*' | head -1))"
URL=$(dpost /previews/$KEY/open | jq -r .url)
R=$($C -c $P -o /dev/null -w '%{http_code} %{redirect_url}' "$URL"); echo "$R" | grep -q "^302 https://preview.code.localhost/$" && ok "one-time link → cookie, back to /" || bad "link: $R"
grep -q $'\t__Host-hp\t' $P && ok "__Host-hp cookie set" || bad "no __Host-hp cookie"
R=$($C -c $Q -o /dev/null -w '%{http_code}' "$URL"); [ "$R" = 403 ] && ok "the link works once" || bad "reused link: $R"
R=$($C -b $P -w ' %{http_code}' https://preview.code.localhost/); echo "$R" | grep -q "200$" && echo "$R" | grep -qi "<title>" && ok "page served through Caddy (Host check passed): $(echo "$R" | grep -o '<title>[^<]*' | head -1)" || bad "page: $(echo "$R" | tail -c 300)"
$C -b $P https://preview.code.localhost/web/app.txt | grep -q "preview v2" && ok "the unsaved change is live in the preview" || bad "change not in preview"
$C -b $P https://preview.code.localhost/server/keys.txt | grep -q "$SECRET" && ok "full project: server/keys.txt reachable through their own preview (the user's accepted risk)" || echo "NOTE  hidden file not served by the dev server"
R=$($C --http1.1 -b $P -H "Upgrade: websocket" -H 'Connection: Upgrade' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==' -H 'Sec-WebSocket-Protocol: vite-hmr' -o /dev/null -w '%{http_code}' -m 5 "https://preview.code.localhost/?token=x")
echo "      websocket through Caddy: HTTP $R (vite wants its token; 101/400 both mean it reached vite)"

# Same snapshot again: no restart.
R=$(dpost /workspaces/$WS/preview); [ "$(echo "$R" | jq -r .restarted)" = false ] && ok "same work again: kept running" || bad "rerun: $R"

# Send for review, owner previews the review.
inws "true"
R=$(dpost /workspaces/$WS/send '{"title":"PV: new app text"}'); RV=$(echo "$R" | jq -r '.id // empty')
[ -n "$RV" ] && ok "sent as review #$RV" || { bad "send: $R"; exit 1; }
[ "$(api /reviews/$RV | jq -r .can.preview)" = true ] && ok "review says it can be previewed" || bad "can.preview"
R=$(post /reviews/$RV/preview); RK=$(echo "$R" | jq -r '.key // empty')
[ "$RK" = "r$RV" ] && ok "owner started the review's preview" || { bad "review preview: $R"; exit 1; }
wait_ready api $RK && ok "review preview ready" || bad "review preview not ready: $(api /previews/$RK | jq -r .log | tail -5)"
[ "$($C -b $D -o /dev/null -w '%{http_code}' https://code.localhost/api/previews/$RK)" = 200 ] && ok "the author sees their review's preview" || bad "author"
OURL=$(post /previews/$RK/open | jq -r .url); rm -f $Q
$C -c $Q -o /dev/null "$OURL"
$C -b $Q https://preview.code.localhost/web/app.txt | grep -q "preview v2" && ok "owner's browser: the review's work" || bad "owner preview content"
# The developer's cookie still shows their own preview, not the owner's.
$C -b $P -o /dev/null -w '%{http_code}' https://preview.code.localhost/ | grep -q 200 && ok "developer's cookie still on their own preview" || bad "dev cookie"

# Stop: the site says so.
dpost /previews/$KEY/stop | jq -e .ok >/dev/null && ok "developer stopped their preview"
[ -z "$(docker ps -q --filter label=huko.preview=$KEY)" ] && ok "container gone" || bad "still running"
R=$($C -b $P -w ' %{http_code}' https://preview.code.localhost/); echo "$R" | grep -q "isn't running" && ok "site: 'This preview isn't running' ($(echo "$R" | tail -c 4))" || bad "stopped page: $(echo "$R" | tail -c 200)"
docker volume ls -q | grep -q "huko-pv-$KEY-work" && ok "its files kept for next time" || bad "volume gone on stop"

# Merge: the review's preview goes, with its files, within a minute.
R=$(post /reviews/$RV/merge); echo "$R" | jq -e .sha >/dev/null && ok "merged" || bad "merge: $R"
for i in $(seq 1 45); do [ -z "$(docker ps -aq --filter label=huko.preview=$RK)" ] && ! docker volume ls -q | grep -q "huko-pv-$RK-work" && break; sleep 2; done
[ -z "$(docker ps -aq --filter label=huko.preview=$RK)" ] && ! docker volume ls -q | grep -q "huko-pv-$RK-work" && ok "merged review's preview and files deleted" || bad "review preview left behind"
R=$($C -b $Q -w ' %{http_code}' https://preview.code.localhost/); echo "$R" | grep -q "merged" && ok "owner's cookie now says: $(echo "$R" | grep -o '<p>[^<]*' | head -1 | cut -c4-)" || bad "after merge: $(echo "$R" | tail -c 200)"

# Workspace deleted: its preview's files go too.
dpost /workspaces/$WS/reset >/dev/null
for i in $(seq 1 45); do ! docker volume ls -q | grep -q "huko-pv-$KEY-work" && break; sleep 2; done
! docker volume ls -q | grep -q "huko-pv-$KEY-work" && ok "workspace deleted: its preview files deleted" || bad "work preview volume left"

# Audit.
api '/audit' | jq -r '.entries[]?.action // .audit[]?.action // empty' 2>/dev/null | grep -q "preview" && ok "previews in the audit log" || echo "NOTE  audit: $(api /audit | head -c 200)"

# Clean up.
post /projects/1/preview '{"command":""}' PUT >/dev/null
post /people/$DEV '' DELETE >/dev/null
inapi 'git -C /data/repos/1.git remote set-url origin "$(cat /data/pv-orig-url)" && rm -rf /data/fakegh /data/pv-orig-url /tmp/gh' && ok "origin put back"
post /projects/1/sync >/dev/null
[ $FAILED = 0 ] && echo "ALL PASS" || echo "SOME FAILED"
