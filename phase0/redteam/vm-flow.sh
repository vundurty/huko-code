#!/bin/bash
# The open-a-workspace flow with curl, against Caddy on the VM.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1 --resolve ws.code.localhost:443:127.0.0.1"
J=/tmp/jar; rm -f $J
code=$(cd ~/huko-code/phase0 && docker compose -f compose.yaml -f try.yaml exec -T api cat /data/setup_code 2>/dev/null)
if [ -n "$code" ]; then
  $C -c $J -H 'content-type: application/json' -d "{\"code\":\"$code\",\"name\":\"You\",\"username\":\"owner\",\"password\":\"test-password-123\"}" https://code.localhost/api/setup; echo
fi
$C -c $J -H 'content-type: application/json' -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login; echo
echo "== projects:"; $C -b $J https://code.localhost/api/projects | head -c 400; echo
echo "== open:"; R=$($C -b $J -X POST https://code.localhost/api/projects/1/workspace); echo "$R"
URL=$(echo "$R" | sed -n 's/.*"url":"\([^"]*\)".*/\1/p'); ID=$(echo "$R" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
for i in $(seq 1 80); do
  S=$($C -b $J https://code.localhost/api/workspaces); echo "$S" | grep -q '"ready":true' && break; sleep 2
done
echo "== status after ${i}x2s:"; echo "$S" | head -c 400; echo
echo "== no cookie on ws site:"; $C -o /dev/null -w "%{http_code} -> %{redirect_url}\n" https://ws.code.localhost/w/$ID/
echo "== ticket:"; WJ=/tmp/wsjar; rm -f $WJ
$C -c $WJ -o /dev/null -w "%{http_code} -> %{redirect_url}\n" "$URL"
echo "== reused ticket:"; $C -o /dev/null -w "%{http_code} -> %{redirect_url}\n" "$URL"
echo "== editor page:"; $C -b $WJ -o /tmp/page.html -w "%{http_code} %{size_download}B\n" https://ws.code.localhost/w/$ID/; grep -o '<title>[^<]*' /tmp/page.html | head -1
echo "== other workspace id:"; $C -b $WJ -o /dev/null -w "%{http_code}\n" https://ws.code.localhost/w/999/
echo "== healthz via proxy:"; $C -b $WJ https://ws.code.localhost/w/$ID/healthz; echo
