#!/bin/bash
# M7 off-server copies on the VM, against a throwaway test storage standing in
# for the storage company (VersityGW, checked with Amazon's aws-cli). Only the owner can set them up, and only with their
# password; a bad address, bucket or key is caught by the test upload and
# nothing is saved; the storage secret is sealed and never sent back; every
# backup arrives (encrypted, byte for byte), new ones follow, pruned ones are
# deleted there too; stopping leaves what's there. Needs OFFSITE_ALLOW_HTTP=1
# in .env.try (the test storage speaks http); the script sets and clears it.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1"
H='content-type: application/json'
J=/tmp/jar-ofo; M=/tmp/jar-ofm; rm -f $J $M
ok() { echo "PASS  $1"; }
bad() { echo "FAIL  $1"; FAILED=1; }
FAILED=0
cd ~/huko-code/phase0
dc() { docker compose -f compose.yaml -f try.yaml "$@"; }
api() { $C -b $J "https://code.localhost/api$1"; }
post() { local b=${2:-}; [ -n "$b" ] || b='{}'; $C -b $J -H "$H" -X "${3:-POST}" -d "$b" "https://code.localhost/api$1"; }
code() { $C -o /dev/null -w '%{http_code}' "$@"; }
login() { $C -c $J -H "$H" -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login >/dev/null; }
AK=offsite-test-ak; SK=offsite-test-secret-9f3k2
aws() { docker run --rm --network huko-code-phase0_web -e AWS_ACCESS_KEY_ID=$AK -e AWS_SECRET_ACCESS_KEY=$SK -e AWS_DEFAULT_REGION=us-east-1 amazon/aws-cli:latest --endpoint-url http://minio:9000 "$@"; }
keys() { aws s3api list-objects-v2 --bucket bkt --prefix huko-code/ --query 'Contents[].Key' --output text | tr '\t' '\n' | grep -v '^None$' | sed 's#^huko-code/##' | grep . ; }

# The test storage on the API's outside network, and the http switch for this test.
docker rm -f huko-test-minio >/dev/null 2>&1
docker run -d --name huko-test-minio --network huko-code-phase0_web --network-alias minio --tmpfs /data \
  versity/versitygw:latest --access $AK --secret $SK --port :9000 --region us-east-1 posix /data >/dev/null
for _ in $(seq 30); do aws s3 ls >/dev/null 2>&1 && break; sleep 2; done
aws s3 mb s3://bkt >/dev/null && ok "test storage up with bucket bkt" || { bad "test storage"; exit 1; }
sed -i '/^OFFSITE_ALLOW_HTTP=/d' .env.try; echo OFFSITE_ALLOW_HTTP=1 >> .env.try
grep -v '^OFFSITE_ALLOW_HTTP=' .env > .env.new; cat .env.new > .env; rm .env.new; echo OFFSITE_ALLOW_HTTP=1 >> .env
dc up -d --wait api >/dev/null 2>&1

login
api /state | grep -q '"owner":true' && ok "logged in as owner" || { bad "login"; exit 1; }
api /backups | jq -e '.offsite == null' >/dev/null && ok "copies start off" || bad "copies weren't off"

# A member can't.
for id in $(api /people | jq -r '.people[]? | select(.username == "ofm") | .id'); do post /people/$id '' DELETE >/dev/null; done
ROLE=$(api /roles | jq -r '.roles[] | select(.builtin == "developer") | .id')
TOKEN=$(post /invites "{\"name\":\"ofm\",\"role_id\":$ROLE,\"projects\":[]}" | jq -r .token)
$C -c $M -H "$H" -d "$(jq -n --arg t "$TOKEN" '{token:$t,name:"ofm",username:"ofm",password:"of-password-123"}')" https://code.localhost/api/join >/dev/null
$C -c $M -H "$H" -d '{"username":"ofm","password":"of-password-123"}' https://code.localhost/api/login >/dev/null
GOOD=$(jq -n --arg ak $AK --arg sk $SK '{endpoint:"http://minio:9000",bucket:"bkt",region:"us-east-1",prefix:"huko-code/",access_key:$ak,secret:$sk,password:"test-password-123"}')
[ "$(code -b $M -H "$H" -X PUT -d "$GOOD" https://code.localhost/api/backups/offsite)" = 403 ] && ok "member refused: set up copies" || bad "member could set up copies"
[ "$(code -b $M -H "$H" -X DELETE https://code.localhost/api/backups/offsite)" = 403 ] && ok "member refused: stop copies" || bad "member could stop copies"

# Wrong password, then bad settings: nothing saved.
[ "$(code -b $J -H "$H" -X PUT -d "$(jq '.password="wrong-password"' <<<"$GOOD")" https://code.localhost/api/backups/offsite)" = 401 ] && ok "wrong password refused" || bad "wrong password accepted"
R=$(post /backups/offsite "$(jq '.secret="not-the-secret"' <<<"$GOOD")" PUT)
jq -e '.error | test("test upload failed")' <<<"$R" >/dev/null && ok "wrong secret caught by the test upload: $(jq -r .error <<<"$R" | cut -c1-90)" || bad "wrong secret: $R"
R=$(post /backups/offsite "$(jq '.bucket="no-such-bucket"' <<<"$GOOD")" PUT)
jq -e '.error | test("test upload failed")' <<<"$R" >/dev/null && ok "missing bucket caught" || bad "missing bucket: $R"
R=$(post /backups/offsite "$(jq '.endpoint="http://minio:9000/evil?x"' <<<"$GOOD")" PUT)
jq -e '.error | test("no path")' <<<"$R" >/dev/null && ok "address with a path refused" || bad "address with a path: $R"
api /backups | jq -e '.offsite == null' >/dev/null && ok "still off after the failures" || bad "something was saved"

# The real thing.
R=$(post /backups/offsite "$GOOD" PUT)
jq -e '.bucket == "bkt"' <<<"$R" >/dev/null && ok "set up" || bad "set up: $R"
api /backups | grep -q "$SK" && bad "the secret comes back from the API" || ok "secret never sent back"
dc exec -T api sh -c 'cat /data/code.db*' | grep -qa "$SK" && bad "the secret is readable in the database" || ok "secret sealed in the database"
keys | grep -q huko-code-test && bad "test file left behind" || ok "test file removed"

# Everything here arrives within a couple of minutes (the loop runs each minute).
want=$(api /backups | jq '.backups | length')
for _ in $(seq 18); do
  have=$(api /backups | jq '.offsite.copies'); [ "$have" -ge "$want" ] && break; sleep 10
done
[ "$have" -ge "$want" ] && ok "all $want backups copied" || bad "copied $have of $want ($(api /backups | jq -r .offsite.error))"
for n in $(api /backups | jq -r '.backups[].name'); do
  ls=$(api /backups | jq -r --arg n $n '.backups[] | select(.name==$n) | .size')
  rs=$(aws s3api head-object --bucket bkt --key huko-code/$n --query ContentLength --output text 2>/dev/null)
  [ "$ls" = "$rs" ] || { bad "$n: $ls here, $rs there"; continue; }
done
ok "sizes match"
N=$(api /backups | jq -r '.backups[0].name')
aws s3 cp --quiet s3://bkt/huko-code/$N - > /tmp/of-remote.hkcb
dc exec -T api cat /backups/$N > /tmp/of-local.hkcb
cmp -s /tmp/of-remote.hkcb /tmp/of-local.hkcb && ok "the copy is byte for byte the backup" || bad "copy differs"
head -c 6 /tmp/of-remote.hkcb | grep -q HKCB1 && ! grep -qa 'SQLite format' /tmp/of-remote.hkcb && ok "the copy is encrypted" || bad "copy readable"

# A new backup follows; pruned ones go there too (6 asked-for: the oldest goes).
for _ in 1 2 3 4 5 6; do post /backups >/dev/null; sleep 1; done
for _ in $(seq 18); do
  here=$(api /backups | jq -r '.backups[].name' | sort); there=$(keys | sort)
  [ "$here" = "$there" ] && break; sleep 10
done
[ "$here" = "$there" ] && ok "the storage holds exactly what the server holds ($(wc -l <<<"$here") backups)" || { bad "storage differs"; diff <(echo "$here") <(echo "$there"); }

# Stop: what's there stays.
[ "$(code -b $J -H "$H" -X DELETE https://code.localhost/api/backups/offsite)" = 200 ] && ok "stopped" || bad "stop"
api /backups | jq -e '.offsite == null' >/dev/null && ok "off again" || bad "still on"
[ "$(keys | wc -l)" -gt 0 ] && ok "copies stay after stopping" || bad "copies gone"
api /audit | jq -e '[.entries[].action] | index("Set where backup copies go") != null' >/dev/null && ok "audited" || bad "not audited"

# Clean up.
for id in $(api /people | jq -r '.people[]? | select(.username == "ofm") | .id'); do post /people/$id '' DELETE >/dev/null; done
docker rm -f huko-test-minio >/dev/null
sed -i '/^OFFSITE_ALLOW_HTTP=/d' .env.try .env
dc up -d --wait api >/dev/null 2>&1
rm -f /tmp/of-*.hkcb $J $M
[ $FAILED = 0 ] && echo "ALL PASS" || echo "SOME FAILED"
