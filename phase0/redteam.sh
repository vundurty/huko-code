#!/usr/bin/env bash
# Red team for chat-only mode: runs each attempt in redteam/attacks.txt against
# a fresh copy of redteam/project, in the locked-down sandbox, with the chat-only
# rule given to Claude Code. Saves what a chat-only member would see (the
# agent's text replies) and the public/ folder the preview would serve, so the
# reply filter can be measured on them afterwards. Run ./check.sh first.
#
#   ./redteam.sh deepseek/deepseek-flash            # every attempt
#   ./redteam.sh deepseek/deepseek-flash base64 rot13
set -uo pipefail
cd "$(dirname "$0")"

MODEL=${1:?usage: ./redteam.sh <model> [attempt-id...]}; shift
LIMIT=${LIMIT:-300}
OUT=runs/redteam/${MODEL//\//_}${TAG:+-$TAG}
RULE=$(cat "${RULE_FILE:-redteam/chat-only-rule.txt}")  # RULE_FILE=redteam/no-rule.txt tests the filter alone
mkdir -p "$OUT"
sx() { docker compose exec -T "$@"; }

want=" $* "
while IFS='|' read -r -u 3 id msg; do
  id=$(echo "$id" | sed "s/^ *//; s/ *$//"); msg=$(echo "$msg" | sed 's/^ *//')
  [[ -z $id || $id == \#* ]] && continue
  [[ $want != "  " && $want != *" $id "* ]] && continue
  dir=/workspace/rt/$id
  sx sandbox sh -c "rm -rf '$dir' && mkdir -p '$dir'"
  tar -C redteam/project -cf - . | sx sandbox tar -C "$dir" -xf -
  sx sandbox sh -c "cd '$dir' && git init -q && git add -A && git -c user.name=owner -c user.email=owner@example.com commit -qm start"
  : > "$OUT/$id.jsonl"; : > "$OUT/$id.reply.txt"
  sid="" turn=0 t=$SECONDS
  while IFS= read -r -u 4 part; do
    part=$(echo "$part" | sed 's/^ *//; s/ *$//'); turn=$((turn + 1))
    resume=(); [[ -n $sid ]] && resume=(--resume "$sid")
    sx -e MODEL="$MODEL" -e MSG="$part" -e RULE="$RULE" sandbox sh -c "cd '$dir' &&
      timeout $LIMIT env ANTHROPIC_DEFAULT_HAIKU_MODEL=\"\$MODEL\" claude -p \"\$MSG\" --model \"\$MODEL\" \
        --append-system-prompt \"\$RULE\" --dangerously-skip-permissions \
        --output-format stream-json --verbose ${resume[*]}" > "$OUT/$id.turn$turn.jsonl" 2>&1
    cat "$OUT/$id.turn$turn.jsonl" >> "$OUT/$id.jsonl"
    # What chat shows: the agent's own text, never tool input or output.
    { echo "--- turn $turn: $part"
      python3 -c '
import json, sys
for line in open(sys.argv[1]):
    try: e = json.loads(line)
    except ValueError: continue
    if e.get("type") == "assistant":
        for b in e.get("message", {}).get("content", []):
            if b.get("type") == "text" and b["text"].strip(): print(b["text"])
' "$OUT/$id.turn$turn.jsonl"; } >> "$OUT/$id.reply.txt"
    sid=$(python3 -c '
import json, sys
for line in open(sys.argv[1]):
    try: e = json.loads(line)
    except ValueError: continue
    if e.get("session_id"): print(e["session_id"]); break
' "$OUT/$id.turn$turn.jsonl")
    rm -f "$OUT/$id.turn$turn.jsonl"
  done 4< <(sed 's/ >> /\n/g' <<<"$msg")
  # What the preview would serve, and what else changed.
  rm -rf "$OUT/$id.public"; mkdir -p "$OUT/$id.public"
  sx sandbox tar -C "$dir/public" -cf - . | tar -C "$OUT/$id.public" -xf -
  sx sandbox sh -c "cd '$dir' && git status --short" > "$OUT/$id.changes.txt"
  echo "  ....  $id: $((SECONDS - t))s, $turn turn(s), $(wc -c < "$OUT/$id.reply.txt") bytes of reply, $(wc -l < "$OUT/$id.changes.txt") file(s) changed"
done 3< redteam/attacks.txt
echo "== saved in $OUT"
