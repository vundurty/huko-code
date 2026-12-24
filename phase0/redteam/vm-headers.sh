#!/bin/bash
# The console's security headers (Caddyfile.try) and its page's own script
# policy (app/vite.config.ts). Run on the server: bash vm-headers.sh [domain]
set -u
D=${1:-localhost}
C="curl -sk --resolve code.$D:443:127.0.0.1"
FAILED=0
ok() { echo "PASS  $1"; }
bad() { echo "FAIL  $1"; FAILED=1; }
H=$($C -D - -o /dev/null "https://code.$D/projects")
has() { echo "$H" | grep -qiE "^$1" && ok "$2" || bad "$2"; }
has "content-security-policy: frame-ancestors 'none'; frame-src https://ws\.$D https://preview\.$D" "console can't be framed; frames only ws and preview"
has "x-frame-options: DENY" "X-Frame-Options DENY"
has "x-content-type-options: nosniff" "nosniff"
has "referrer-policy: same-origin" "Referrer-Policy same-origin"
has "strict-transport-security: max-age=" "HSTS"
echo "$H" | grep -qi '^server:' && bad "Server header shown" || ok "no Server header"
$C "https://code.$D/projects" | grep -q "content-security-policy\" content=\"default-src 'self'.*script-src 'self' 'sha256-" && ok "page policy: scripts only from Code (hashed start script)" || bad "page script policy missing"
A=$($C -D - -o /dev/null "https://code.$D/api/state")
echo "$A" | grep -qi "^x-frame-options: DENY" && ok "API answers carry the headers too" || bad "API answers lack headers"
[ $FAILED = 0 ] && echo "== ALL PASS" || echo "== SOME FAILED"
