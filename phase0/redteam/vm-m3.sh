#!/bin/bash
# M3 end to end on the VM: a team DeepSeek key through the console API, a
# workspace that gets its own AI token and model list, real agent calls
# through the proxy, spend counted, refusals in plain words, the token ending
# on stop. The key is read from ~/code-secrets and only sent to the VM's own API.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1"
J=/tmp/jar-m3; rm -f $J
ok() { echo "PASS  $1"; }
bad() { echo "FAIL  $1"; FAILED=1; }
FAILED=0
cd ~/huko-code/phase0
dc() { docker compose -f compose.yaml -f try.yaml "$@"; }

$C -c $J -H 'content-type: application/json' -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login >/dev/null
$C -b $J https://code.localhost/api/state | grep -q '"owner":true' && ok "logged in as owner" || { bad "login"; exit 1; }

# A master key appeared in its own volume, not in the data volume.
dc exec -T api sh -c 'test -s /keys/master.key && ! test -e /data/master.key' && ok "master key in /keys only" || bad "master key placement"

# Clean slate for this test: remove an earlier test key if there is one.
for id in $($C -b $J https://code.localhost/api/ai | jq -r '.team[] | select(.name == "DeepSeek test") | .id'); do
  $C -b $J -X DELETE https://code.localhost/api/ai/providers/$id >/dev/null
done

# A wrong key is refused and not saved.
R=$($C -b $J -H 'content-type: application/json' -d '{"kind":"deepseek","name":"DeepSeek test","key":"sk-wrong-key-000"}' https://code.localhost/api/ai/providers)
echo "$R" | jq -e '.error' >/dev/null && ok "wrong key refused: $(echo "$R" | jq -r .error)" || bad "wrong key accepted: $R"

# The real key.
KEY=$(cat ~/code-secrets/deepseek_key)
R=$(jq -n --arg k "$KEY" '{kind:"deepseek",name:"DeepSeek test",key:$k}' | $C -b $J -H 'content-type: application/json' -d @- https://code.localhost/api/ai/providers)
unset KEY
PID=$(echo "$R" | jq -r '.provider.id // empty')
[ -n "$PID" ] && ok "key saved (provider $PID), offers: $(echo "$R" | jq -c .available)" || { bad "key: $R"; exit 1; }
echo "$R" | grep -q "sk-" && bad "a key came back in the answer" || ok "no key in the answer (last4 $(echo "$R" | jq -r .provider.key_last4))"
dc exec -T api sh -c "apt list 2>/dev/null >/dev/null; true"
# The database holds only the sealed form.
docker run --rm -v huko-code-phase0_code-data:/data:ro alpine:3 sh -c "apk add -q sqlite >/dev/null; sqlite3 /data/code.db \"SELECT substr(key,1,3) FROM providers WHERE id=$PID\"" | grep -q '^v1:' && ok "key sealed in the database (v1:…)" || bad "key not sealed"

MODEL=$(echo "$R" | jq -r '.available | map(select(test("flash"))) | .[0] // .available[0]')
R=$(jq -n --arg m "$MODEL" '{upstream:[$m]}' | $C -b $J -H 'content-type: application/json' -d @- https://code.localhost/api/ai/providers/$PID/models)
MID=$(echo "$R" | jq -r '.models[0].id')
echo "      model $MODEL on as $(echo "$R" | jq -r '.models[0].name'), catalog prices: $(echo "$R" | jq -c '.models[0] | {price_in, price_out, context}')"
# Test prices so spend is visible (the VM's database only).
$C -b $J -X PUT -H 'content-type: application/json' -d '{"price_in":0.3,"price_out":0.5,"price_cache_read":0.03,"context":128000}' https://code.localhost/api/ai/models/$MID >/dev/null
NAME="deepseek/$MODEL"
$C -b $J https://code.localhost/api/ai | jq -e --arg n "$NAME" '.models | map(.name) | index($n)' >/dev/null && ok "owner can use $NAME" || bad "model not usable"

# Spend before.
BEFORE=$($C -b $J https://code.localhost/api/spend | jq .total)

# Open a workspace: it gets its own token and the model list.
R=$($C -b $J -X POST https://code.localhost/api/projects/1/workspace); WS=$(echo "$R" | jq -r .id)
for i in $(seq 1 90); do $C -b $J https://code.localhost/api/workspaces | jq -e --argjson w "$WS" '.workspaces[] | select(.id == $w) | .ready' | grep -q true && break; sleep 2; done
CT=$(docker ps -q --filter label=huko.workspace=$WS)
[ -n "$CT" ] && ok "workspace $WS ready ($((i*2))s)" || { bad "workspace not running"; exit 1; }
docker exec $CT sh -c 'printf %s "$ANTHROPIC_API_KEY" | grep -Eq "^[0-9a-f]{64}$" && [ "$ANTHROPIC_API_KEY" = "$OPENAI_API_KEY" ]' && ok "workspace has a 64-hex AI token for both agent families" || bad "token env"
docker exec $CT sh -c 'env | grep -qi "sk-"' && bad "something key-like in the workspace env" || ok "no provider key in the workspace env"
echo "      HUKO_MODELS=$(docker exec $CT printenv HUKO_MODELS)"
docker exec $CT sh -c 'jq -c "{model, providers: (.provider | map_values(.models | keys))}" ~/.config/opencode/opencode.json'
docker exec $CT sh -c 'test -f ~/.codex/config.toml' && bad "Codex config written without a Responses model" || ok "no Codex config (DeepSeek has no Responses API)"

# Real agent calls.
OUT=$(docker exec $CT sh -c 'cd /workspace/project && timeout 120 claude -p "Reply with only the word pong." --output-format json 2>&1' | tail -c 600)
echo "$OUT" | grep -q '"is_error":false' && echo "$OUT" | grep -qi '"result":"pong' && ok "Claude Code answered through the proxy" || bad "claude: $OUT"
OUT=$(docker exec $CT sh -c "cd /workspace/project && timeout 120 opencode run 'Reply with only the word pong.' 2>&1" | tail -c 400)
echo "$OUT" | grep -qi pong && ok "opencode answered through the proxy" || bad "opencode: $OUT"

sleep 2
S=$($C -b $J https://code.localhost/api/spend)
AFTER=$(echo "$S" | jq .total)
[ "$AFTER" -gt "$BEFORE" ] && ok "spend counted: $BEFORE -> $AFTER micro-dollars; by model $(echo "$S" | jq -c '[.models[] | {model, calls, input, output}]')" || bad "no spend recorded ($BEFORE -> $AFTER)"

# Refusals reach the agent in plain words.
OUT=$(docker exec $CT sh -c 'curl -s http://model-proxy:8080/v1/messages -H "x-api-key: $ANTHROPIC_API_KEY" -H "content-type: application/json" -d "{\"model\":\"claude-opus-9\",\"max_tokens\":5,\"messages\":[{\"role\":\"user\",\"content\":\"hi\"}]}"')
echo "$OUT" | grep -q "You can't use the model claude-opus-9" && ok "unknown model refused: $(echo "$OUT" | jq -r .error.message)" || bad "refusal: $OUT"
OUT=$(docker exec $CT sh -c 'curl -s http://model-proxy:8080/v1/models -H "authorization: Bearer $OPENAI_API_KEY"')
echo "$OUT" | jq -e '.data[0].id' >/dev/null && ok "model list via proxy: $(echo "$OUT" | jq -c '[.data[].id]')" || bad "models: $OUT"
# The internal door isn't reachable from a workspace.
docker exec $CT sh -c 'curl -s -m 3 http://api:8091/resolve >/dev/null' && bad "workspace reached the API's internal door" || ok "workspace can't reach the API's internal door"

# Stopping ends the token.
TOKEN_HASHES() { docker run --rm -v huko-code-phase0_code-data:/data:ro alpine:3 sh -c "apk add -q sqlite >/dev/null; sqlite3 /data/code.db 'SELECT count(*) FROM ai_tokens WHERE workspace_id=$WS'"; }
[ "$(TOKEN_HASHES)" = 1 ] && ok "one token row while running" || bad "token rows: $(TOKEN_HASHES)"
OLD=$(docker exec $CT printenv ANTHROPIC_API_KEY)
$C -b $J -X POST https://code.localhost/api/workspaces/$WS/stop >/dev/null
[ "$(TOKEN_HASHES)" = 0 ] && ok "token gone after stop" || bad "token rows after stop: $(TOKEN_HASHES)"
OUT=$(docker run --rm --network huko-code-phase0_sandbox curlimages/curl:8.11.1 -s http://model-proxy:8080/v1/messages -H "x-api-key: $OLD" -H "content-type: application/json" -d '{"model":"x","messages":[]}' 2>&1)
echo "$OUT" | grep -q "token has ended" && ok "old token refused: $(echo "$OUT" | jq -r .error.message 2>/dev/null)" || bad "old token: $OUT"
unset OLD

echo; [ $FAILED = 0 ] && echo "ALL PASS" || echo "SOME FAILED"
