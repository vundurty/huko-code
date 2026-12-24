#!/bin/sh
# Seeds a stand-in project (the phase 0 starter app) into Code's data volume on the VM.
set -e
docker run --rm -v huko-code-phase0_code-data:/data -v "$HOME/huko-code/phase0/sandbox/template:/tpl:ro" alpine:3 sh -c '
apk add -q git sqlite >/dev/null
rm -rf /tmp/w && cp -r /tpl /tmp/w && cd /tmp/w && git init -q -b main && git add -A && git -c user.name=t -c user.email=t@t commit -qm start
mkdir -p /data/repos && rm -rf /data/repos/1.git && git clone -q --bare /tmp/w /data/repos/1.git
chown -R 10001:10001 /data/repos
sqlite3 /data/code.db "INSERT OR IGNORE INTO projects (id,name,repo,branch,created) VALUES (1, '"'"'demo'"'"', '"'"'local/demo'"'"', '"'"'main'"'"', strftime('"'"'%s'"'"'))"
sqlite3 /data/code.db "SELECT id,name FROM projects"
'
