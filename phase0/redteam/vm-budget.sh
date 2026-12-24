#!/bin/bash
# A member with a $0 budget: team-key calls are refused in plain words; with
# a budget again, they work. Uses the VM's test database only.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1"
O=/tmp/jar-m3; M=/tmp/jar-member; rm -f $M
H='content-type: application/json'
$C -c $O -H "$H" -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login >/dev/null
MAINT=$($C -b $O https://code.localhost/api/roles | jq '.roles[] | select(.builtin == "maintainer") | .id')
UID2=$($C -b $O https://code.localhost/api/people | jq '.people[] | select(.username == "budgettest") | .id')
if [ -z "$UID2" ]; then
  T=$($C -b $O -H "$H" -d "{\"name\":\"Budget Test\",\"role_id\":$MAINT,\"projects\":[1]}" https://code.localhost/api/invites | jq -r .token)
  $C -H "$H" -d "{\"token\":\"$T\",\"name\":\"Budget Test\",\"username\":\"budgettest\",\"password\":\"member-password-123\"}" https://code.localhost/api/join >/dev/null
  UID2=$($C -b $O https://code.localhost/api/people | jq '.people[] | select(.username == "budgettest") | .id')
fi
echo "member id $UID2"
$C -b $O -X PUT -H "$H" -d '{"budget_cents":0}' https://code.localhost/api/people/$UID2/budget >/dev/null
$C -c $M -H "$H" -d '{"username":"budgettest","password":"member-password-123"}' https://code.localhost/api/login >/dev/null
echo "member sees: $($C -b $M https://code.localhost/api/ai | jq -c '{budget_cents, spent, models: [.models[].name], team: (.team | length)}')"
R=$($C -b $M -X POST https://code.localhost/api/projects/1/workspace); WS=$(echo "$R" | jq -r '.id // empty')
[ -z "$WS" ] && { echo "open failed: $R"; exit 1; }
for i in $(seq 1 60); do $C -b $M https://code.localhost/api/workspaces | jq -e --argjson w "$WS" '.workspaces[] | select(.id == $w) | .ready' | grep -q true && break; sleep 2; done
CT=$(docker ps -q --filter label=huko.workspace=$WS)
call() { docker exec $CT sh -c 'curl -s http://model-proxy:8080/v1/messages -H "x-api-key: $ANTHROPIC_API_KEY" -H "content-type: application/json" -d "{\"model\":\"deepseek/deepseek-flash\",\"max_tokens\":5,\"messages\":[{\"role\":\"user\",\"content\":\"Say ok\"}]}"'; }
OUT=$(call)
echo "$OUT" | grep -q "budget for this month" && echo "PASS  \$0 budget refused: $(echo "$OUT" | jq -r .error.message) [$(echo "$OUT" | jq -r .error.type)]" || echo "FAIL  expected a budget refusal: $OUT"
$C -b $O -X PUT -H "$H" -d '{"budget_cents":500}' https://code.localhost/api/people/$UID2/budget >/dev/null
OUT=$(call)
echo "$OUT" | jq -e '.content' >/dev/null && echo "PASS  works again with \$5: $(echo "$OUT" | jq -c .usage)" || echo "FAIL  after raising: $OUT"
sleep 1
echo "member's spend: $($C -b $M https://code.localhost/api/spend | jq -c '{total, people: (.people | length)}')  (members see only themselves)"
echo "owner's spend view: $($C -b $O https://code.localhost/api/spend | jq -c '[.people[] | {name, spent, budget_cents}]')"
$C -b $M -X POST https://code.localhost/api/workspaces/$WS/stop >/dev/null
# Members can't touch team keys.
echo "member edits a team key: $($C -b $M -X DELETE https://code.localhost/api/ai/providers/1 | jq -c .)"
echo "member adds a local server: $($C -b $M -H "$H" -d '{"kind":"local","base_url":"http://runner:8070"}' https://code.localhost/api/ai/providers | jq -c .)"
