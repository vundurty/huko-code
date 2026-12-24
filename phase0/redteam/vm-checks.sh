#!/bin/bash
# M5 checks on the VM: the project's check command runs on each review in a
# throwaway container with packages but no other way out.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1"
H='content-type: application/json'
J=/tmp/jar-checks; rm -f $J
ok() { echo "PASS  $1"; }
bad() { echo "FAIL  $1"; FAILED=1; }
FAILED=0
api() { $C -b $J "$@"; }
post() { local b=${2:-}; [ -n "$b" ] || b='{}'; $C -b $J -H "$H" -d "$b" "https://code.localhost/api$1"; }
put() { $C -b $J -X PUT -H "$H" -d "$2" "https://code.localhost/api$1"; }

$C -c $J -H "$H" -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login >/dev/null
api https://code.localhost/api/state | grep -q '"owner":true' && ok "logged in" || { bad login; exit 1; }
for r in $(api 'https://code.localhost/api/reviews?state=open' | jq -r '.reviews[].id'); do post /reviews/$r/close >/dev/null; done

CMD='echo "commit: $(git log -1 --format=%s)"; curl -s -m 5 -o /dev/null https://example.com && echo INTERNET || echo no-internet; curl -s -m 3 -o /dev/null http://model-proxy:8080/ && echo MODELPROXY || echo no-model-proxy; curl -s -m 3 -o /dev/null http://api:8091/ && echo APIDOOR || echo no-api; env | grep -ci "sk-\|token" || true; echo "is-number $(npm view is-number version)"'
put /projects/1/checks "$(jq -n --arg c "$CMD" '{command:$c}')" | jq -e .ok >/dev/null && ok "check command set" || bad "set checks"
api https://code.localhost/api/projects/1 | jq -e '.check_command | test("is-number")' >/dev/null && ok "project shows it" || bad "project field"

R=$(api -X POST https://code.localhost/api/projects/1/workspace); WS=$(echo "$R" | jq -r .id)
for i in $(seq 1 90); do api https://code.localhost/api/workspaces | jq -e --argjson w "$WS" '.workspaces[] | select(.id == $w) | .ready' | grep -q true && break; sleep 2; done
CT=$(docker ps -q --filter label=huko.workspace=$WS)
[ -n "$CT" ] && ok "workspace $WS ready" || { bad "no workspace"; exit 1; }
docker exec $CT sh -c "cd /workspace/project && date > checks-test.txt"
RV=$(post /workspaces/$WS/send '{"title":"Checks test"}' | jq -r '.id // empty')
[ -n "$RV" ] && ok "sent #$RV" || { bad "send"; exit 1; }

wait_check() {
  for i in $(seq 1 100); do
    S=$(api https://code.localhost/api/reviews/$RV | jq -r '.checks.state // "none"')
    [ "$S" != running ] && [ "$S" != none ] && break
    sleep 3
  done
  echo "$S"
}
S=$(wait_check)
[ "$S" = passed ] && ok "checks passed in $(api https://code.localhost/api/reviews/$RV | jq .checks.seconds)s" || bad "state $S"
LOG=$(api https://code.localhost/api/reviews/$RV/checks/log | jq -r .log)
echo "$LOG" | sed 's/^/      | /' | tail -8
echo "$LOG" | grep -q "commit: Checks test" && ok "ran on the review's commit" || bad "commit"
echo "$LOG" | grep -q "no-internet" && ok "no internet" || bad "internet reachable"
echo "$LOG" | grep -q "no-model-proxy" && ok "no model proxy" || bad "model proxy reachable"
echo "$LOG" | grep -q "no-api" && ok "no API" || bad "API reachable"
echo "$LOG" | grep -Eq "is-number [0-9]+\." && ok "packages through the proxy" || bad "npm"
[ -z "$(docker ps -aq --filter label=huko.check)" ] && ok "container removed" || bad "container left"
[ -z "$(docker volume ls -q --filter label=huko.check)" ] && ok "files removed" || bad "volume left"

put /projects/1/checks '{"command":"echo failing on purpose; exit 3"}' >/dev/null
post /reviews/$RV/checks | jq -e .ok >/dev/null && ok "run again" || bad "rerun"
S=$(wait_check)
G=$(api https://code.localhost/api/reviews/$RV)
[ "$S" = failed ] && [ "$(echo "$G" | jq .checks.exit_code)" = 3 ] && ok "failed with exit code 3" || bad "fail state: $(echo "$G" | jq -c .checks)"
api https://code.localhost/api/reviews/$RV/checks/log | jq -r .log | grep -q "failing on purpose" && ok "failure log" || bad "failure log"

put /projects/1/checks '{"command":""}' >/dev/null
[ "$(api https://code.localhost/api/reviews/$RV | jq .has_checks)" = false ] && ok "checks off" || bad "checks off"
post /reviews/$RV/close >/dev/null
[ $FAILED = 0 ] && echo "ALL PASS" || echo "SOME FAILED"
