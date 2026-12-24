#!/bin/bash
# M7 backups on the VM: a backup is encrypted (nothing readable in it), only
# the owner can list, make, download or get the recovery key (password asked
# again), names can't reach other files, and a restore with restore.sh puts
# back what was there, keeps what it replaced, carries numbers on and signs
# everyone out. A wrong key changes nothing.
set -u
C="curl -sk --resolve code.localhost:443:127.0.0.1"
H='content-type: application/json'
J=/tmp/jar-bko; M=/tmp/jar-bkm; rm -f $J $M
ok() { echo "PASS  $1"; }
bad() { echo "FAIL  $1"; FAILED=1; }
FAILED=0
cd ~/huko-code/phase0
dc() { docker compose -f compose.yaml -f try.yaml "$@"; }
api() { $C -b $J "https://code.localhost/api$1"; }
post() { local b=${2:-}; [ -n "$b" ] || b='{}'; $C -b $J -H "$H" -X "${3:-POST}" -d "$b" "https://code.localhost/api$1"; }
code() { $C -o /dev/null -w '%{http_code}' "$@"; }
inapi() { dc exec -T api sh -c "$1"; }
login() { $C -c $J -H "$H" -d '{"username":"owner","password":"test-password-123"}' https://code.localhost/api/login >/dev/null; }

login
api /state | grep -q '"owner":true' && ok "logged in as owner" || { bad "login"; exit 1; }
api /state | jq -e '.me.two_step == false' >/dev/null || { bad "this test expects the owner without two-step"; exit 1; }

# A member (made fresh) to try the owner-only doors with.
for id in $(api /people | jq -r '.people[]? | select(.username == "bkm") | .id'); do post /people/$id '' DELETE >/dev/null; done
for id in $(api /people | jq -r '.invites[]? | select(.name == "bkm" or .name == "after-backup") | .id'); do post /invites/$id '' DELETE >/dev/null; done
ROLE=$(api /roles | jq -r '.roles[] | select(.builtin == "developer") | .id')
inv() { post /invites "{\"name\":\"$1\",\"role_id\":$ROLE,\"projects\":[]}"; }
TOKEN=$(inv bkm | jq -r .token)
$C -c $M -H "$H" -d "$(jq -n --arg t "$TOKEN" '{token:$t,name:"bkm",username:"bkm",password:"bk-password-123"}')" https://code.localhost/api/join >/dev/null
$C -c $M -H "$H" -d '{"username":"bkm","password":"bk-password-123"}' https://code.localhost/api/login >/dev/null
$C -b $M https://code.localhost/api/state | grep -q '"username":"bkm"' && ok "member bkm signed in" || bad "member join"

# Owner only.
for p in /backups /backups/code-20261223-000000-asked.hkcb; do
  [ "$(code -b $M "https://code.localhost/api$p")" = 403 ] && ok "member refused: GET $p" || bad "member got GET $p"
done
[ "$(code -b $M -H "$H" -X POST -d '{}' https://code.localhost/api/backups)" = 403 ] && ok "member refused: make" || bad "member could make a backup"
[ "$(code -b $M -H "$H" -X POST -d '{"password":"bk-password-123"}' https://code.localhost/api/backups/recovery-key)" = 403 ] && ok "member refused: recovery key" || bad "member got the recovery key"
[ "$(code https://code.localhost/api/backups)" = 401 ] && ok "signed out refused" || bad "signed out got backups"

# The daily backup's time: 00:00 UTC unless set, owner only, odd values refused.
WAS=$(api /backups | jq -r .time)
[[ "$WAS" =~ ^[0-9]{2}:[0-9]{2}$ ]] && ok "daily backup at $WAS UTC" || bad "daily time: $WAS"
[ "$(code -b $M -H "$H" -X PUT -d '{"time":"01:00"}' https://code.localhost/api/backups/time)" = 403 ] && ok "member refused: backup time" || bad "member set the backup time"
for t in 24:00 12:60 noon ''; do
  post /backups/time "{\"time\":\"$t\"}" PUT | jq -e .error >/dev/null && ok "refused time '$t'" || bad "accepted time '$t'"
done
# The next minute as its time: one is made then (not before: a backup made
# this very minute, like the one after a start, would already count).
DAILY() { api /backups | jq -r '[.backups[] | select(.kind == "daily")][0].name // "none"'; }
BEFORE=$(DAILY); post /backups/time "{\"time\":\"$(date -u -d "+1 minute" +%H:%M)\"}" PUT >/dev/null
for _ in $(seq 65); do [ "$(DAILY)" != "$BEFORE" ] && break; sleep 2; done
[ "$(DAILY)" != "$BEFORE" ] && ok "daily backup made at its time" || bad "no daily backup at its time"
AFTER=$(DAILY); T0=$SECONDS   # looked at again below, a minute on

# Make one.
B=$(post /backups)
NAME=$(echo "$B" | jq -r '.name // empty')
[[ "$NAME" =~ ^code-[0-9]{8}-[0-9]{6}-asked\.hkcb$ ]] && ok "made $NAME ($(echo "$B" | jq .size) bytes)" || { bad "make: $B"; exit 1; }
api /backups | jq -e --arg n "$NAME" '.backups | map(.name) | index($n) != null' >/dev/null && ok "listed" || bad "not listed"

# Encrypted: header only, no names, no repo text, no gzip/tar/sqlite magic.
inapi "head -c 6 /backups/$NAME" | grep -q '^HKCB1$' && ok "starts HKCB1" || bad "header"
LEAK=$(inapi "for w in bkm owner 'SQLite format' ustar test-password; do grep -c -a \"\$w\" /backups/$NAME; done" | paste -sd' ')
[ "$LEAK" = "0 0 0 0 0" ] && ok "nothing readable in the file" || bad "readable text in the backup: $LEAK"
inapi "ls -l /backups/$NAME; stat -c '%U %a' /backups" | tr '\n' ' '; echo

# Download is byte for byte; odd names reach nothing.
api "/backups/$NAME" > /tmp/bk-dl.hkcb
[ "$(sha256sum < /tmp/bk-dl.hkcb)" = "$(inapi "sha256sum < /backups/$NAME")" ] && ok "download matches" || bad "download differs"
for n in '..%2Fdata%2Fcode.db' '%2E%2E%2Fkeys%2Fmaster.key' 'code-20261223-000000-asked.hkcb%2F..%2F..%2Fkeys%2Fmaster.key' 'master.key'; do
  c=$(code -b $J "https://code.localhost/api/backups/$n")
  [ "$c" = 404 ] && ok "name $n -> 404" || bad "name $n -> $c"
done

# Recovery key: password again, the master key, audited.
[ "$(code -b $J -H "$H" -X POST -d '{"password":"wrong-password-1"}' https://code.localhost/api/backups/recovery-key)" = 401 ] && ok "wrong password refused" || bad "wrong password accepted"
post /backups/recovery-key '{"password":"test-password-123"}' > /tmp/bk-key.txt
KEYHEX=$(grep -oE '\b[0-9a-f]{64}\b' /tmp/bk-key.txt)
[ "$KEYHEX" = "$(inapi 'cat /keys/master.key' | tr -d '\n')" ] && ok "recovery key is the master key" || bad "recovery key wrong"
api /backups | jq -e '.recovery_key_at != null' >/dev/null && ok "download time recorded" || bad "time not recorded"
api /audit | jq -e '[.entries[].action] | index("Downloaded the recovery key") != null' >/dev/null && ok "audited" || bad "not audited"
cp /tmp/bk-key.txt ~/bk-key.txt && chmod 600 ~/bk-key.txt

# unpack.sh: a backup (file or name) + the recovery key -> the plain tar.gz,
# only readable by its owner; a wrong key or cut-short file leaves nothing.
rm -rf ~/bk-un && mkdir -p ~/bk-un
./unpack.sh /tmp/bk-dl.hkcb ~/bk-key.txt ~/bk-un/a.tar.gz > /dev/null 2>&1 && ok "unpack.sh from a file" || bad "unpack.sh from a file"
./unpack.sh "$NAME" ~/bk-key.txt ~/bk-un/b.tar.gz > /dev/null 2>&1 && ok "unpack.sh from a backup name" || bad "unpack.sh from a name"
cmp -s ~/bk-un/a.tar.gz ~/bk-un/b.tar.gz && ok "both give the same tar.gz" || bad "unpacked files differ"
tar -tzf ~/bk-un/a.tar.gz | grep -qx 'code.db' && ok "tar.gz holds code.db" || bad "no code.db in it: $(tar -tzf ~/bk-un/a.tar.gz | head -5 | paste -sd' ')"
[ "$(stat -c %a ~/bk-un/a.tar.gz)" = 600 ] && ok "unpacked file is 0600" || bad "unpacked mode $(stat -c %a ~/bk-un/a.tar.gz)"
./unpack.sh "$NAME" ~/bk-key.txt ~/bk-un/a.tar.gz > /dev/null 2>&1 && bad "unpack.sh wrote over a file" || ok "unpack.sh won't write over a file"
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' > ~/bk-un/wrong.txt
./unpack.sh "$NAME" ~/bk-un/wrong.txt ~/bk-un/w.tar.gz > /dev/null 2>&1 && bad "unpack.sh opened with a wrong key" || ok "unpack.sh refuses a wrong key"
head -c 4000 /tmp/bk-dl.hkcb > ~/bk-un/cut.hkcb
./unpack.sh ~/bk-un/cut.hkcb ~/bk-key.txt ~/bk-un/c.tar.gz > /dev/null 2>&1 && bad "unpack.sh opened a cut-short file" || ok "unpack.sh refuses a cut-short file"
ls ~/bk-un | grep -qE '^(w|c)\.tar\.gz' && bad "refused unpacks left files: $(ls ~/bk-un | paste -sd' ')" || ok "refused unpacks leave nothing"
inapi 'ls -a /keys' | grep -q unpack-key && bad "the key copy stayed in /keys" || ok "no key copy left in /keys"
rm -rf ~/bk-un

# The daily check has run again since: still one.
left=$((65 - (SECONDS - T0))); [ $left -gt 0 ] && sleep $left
[ "$(DAILY)" = "$AFTER" ] && ok "and only one" || bad "a second daily backup followed"
post /backups/time "{\"time\":\"$WAS\"}" PUT | jq -e --arg t "$WAS" '.time == $t' >/dev/null && ok "time put back" || bad "time not put back"

# Change things after the backup.
inv after-backup >/dev/null
api /people | jq -e '.invites | map(.name) | index("after-backup") != null' >/dev/null && ok "made an invite after the backup" || bad "invite"

# A wrong key changes nothing.
head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' > ~/bk-wrong.txt
if echo restore | ./restore.sh "$NAME" ~/bk-wrong.txt > /tmp/bk-wrong.log 2>&1; then bad "wrong key restored"; else
  grep -q "doesn't open" /tmp/bk-wrong.log && ok "wrong key refused" || bad "wrong key: $(tail -3 /tmp/bk-wrong.log)"; fi
login
api /people | jq -e '.invites | map(.name) | index("after-backup") != null' >/dev/null && ok "nothing changed after the wrong key" || bad "data changed after a refused restore"

# A cut-short backup changes nothing either.
head -c 2000 /tmp/bk-dl.hkcb > ~/bk-cut.hkcb
if echo restore | ./restore.sh ~/bk-cut.hkcb ~/bk-key.txt > /tmp/bk-cut.log 2>&1; then bad "cut-short backup restored"; else ok "cut-short backup refused"; fi
login
api /people | jq -e '.invites | map(.name) | index("after-backup") != null' >/dev/null && ok "nothing changed after the cut-short one" || bad "data changed"

# Not typing restore changes nothing.
echo no | ./restore.sh "$NAME" ~/bk-key.txt > /dev/null 2>&1 && bad "went on without 'restore'" || ok "asks before restoring"

# The real restore, from the downloaded copy.
ASIDE_BEFORE=$(inapi 'ls /data | grep -c before-restore; ls /keys | grep -c before-restore' | paste -sd' ')
echo restore | ./restore.sh /tmp/bk-dl.hkcb ~/bk-key.txt > /tmp/bk-restore.log 2>&1 && ok "restore.sh ran" || { bad "restore: $(tail -5 /tmp/bk-restore.log)"; }
tail -3 /tmp/bk-restore.log
[ "$(code -b $J https://code.localhost/api/projects)" = 401 ] && ok "old sign-in ended" || bad "old cookie still works"
login
api /state | grep -q '"owner":true' && ok "owner signs in after restore" || bad "owner login after restore"
api /people | jq -e '.invites | map(.name) | index("after-backup") == null' >/dev/null && ok "after-backup invite gone (back to the backup)" || bad "restore didn't roll back"
api /people | jq -e '(.people | map(.username) | index("bkm")) != null' >/dev/null && ok "bkm still there (was in the backup)" || bad "bkm missing"
api /projects | jq -e '.projects | length > 0' >/dev/null && ok "projects there" || bad "projects missing"
ASIDE_AFTER=$(inapi 'ls /data | grep -c before-restore; ls /keys | grep -c before-restore' | paste -sd' ')
[ "$ASIDE_AFTER" = "$((${ASIDE_BEFORE% *} + 1)) $((${ASIDE_BEFORE#* } + 1))" ] && ok "what it replaced is kept aside" || bad "aside folders: $ASIDE_BEFORE -> $ASIDE_AFTER"
post /backups/time "{\"time\":\"$WAS\"}" PUT >/dev/null   # the restored copy had the test's time
inapi 'ls -A /backups /keys' | grep -q '^\.restore' && bad "leftover restore files: $(inapi 'ls -A /backups /keys')" || ok "no leftover key or backup copies"
# (Workspace numbers carrying on is checked by the unit test
# restored_numbers_carry_on_and_sign_ins_end.)
inapi 'stat -c "%a %U" /backups/*.hkcb' | sort -u | grep -qv '^600 code$' && bad "backup files not 600" || ok "backup files 600, Code's user only"
api /audit | jq -e '[.entries[].action] | index("Restored from a backup") != null' >/dev/null && ok "restore audited" || bad "restore not audited"

rm -f ~/bk-wrong.txt ~/bk-cut.hkcb /tmp/bk-dl.hkcb /tmp/bk-key.txt
[ $FAILED = 0 ] && echo "== ALL PASS" || echo "== SOME FAILED"
