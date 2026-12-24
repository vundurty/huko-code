#!/bin/sh
# One chat turn, run by the runner inside the workspace. Each chat works in
# its own git worktree (/workspace/chats/<id>, branch chat-<id>), made from the
# server's main the first time. Everything comes in as environment values:
# HUKO_CHAT, HUKO_AGENT (claude | opencode), HUKO_BRANCH, MSG, MODEL, SID (the
# agent's session to continue), RULE (added to the system prompt for chat-only
# members). Only the agent's JSON lines go to stdout.
set -eu
P=/workspace/project
W=/workspace/chats/$HUKO_CHAT
exec 3>&1 1>&2
# Counts as someone using the workspace, so it isn't stopped as idle.
touch /home/node/.local/share/code-server/heartbeat 2>/dev/null || true

# A worktree left by an older chat with this number (numbers can come back
# after a restore) isn't this chat's: start this one fresh.
BORN=/workspace/chats/.born-$HUKO_CHAT
if [ -e "$W" ] && [ -f "$BORN" ] && [ "$(cat "$BORN")" != "${HUKO_CHAT_BORN:-0}" ]; then
  git -C "$P" worktree remove --force "$W" 2>/dev/null || rm -rf "$W"
fi
if [ ! -d "$W/.git" ] && [ ! -f "$W/.git" ]; then
  git -C "$P" fetch -q origin
  mkdir -p /workspace/chats
  git -C "$P" worktree prune
  git -C "$P" worktree add -q -B "chat-$HUKO_CHAT" "$W" "origin/$HUKO_BRANCH"
fi
echo "${HUKO_CHAT_BORN:-0}" > "$BORN"
cd "$W"
echo $$ > "/tmp/huko-chat-$HUKO_CHAT.pid"

case "$MODEL" in
  claude-*) ;;
  # Claude Code also asks its haiku/sonnet/opus defaults for background work.
  *) export ANTHROPIC_MODEL="$MODEL" ANTHROPIC_DEFAULT_HAIKU_MODEL="$MODEL" \
       ANTHROPIC_DEFAULT_SONNET_MODEL="$MODEL" ANTHROPIC_DEFAULT_OPUS_MODEL="$MODEL" ;;
esac

case "$HUKO_AGENT" in
  claude)
    set -- -p "$MSG" --model "$MODEL" --dangerously-skip-permissions --output-format stream-json --verbose
    [ -n "${RULE:-}" ] && set -- "$@" --append-system-prompt "$RULE"
    [ -n "${SID:-}" ] && set -- "$@" --resume "$SID"
    exec timeout "${HUKO_CHAT_SECS:-900}" claude "$@" >&3
    ;;
  opencode)
    # The rule as an instructions file in a config of its own; the providers
    # stay as the workspace's start wrote them.
    if [ -n "${RULE:-}" ]; then
      printf %s "$RULE" > "/tmp/huko-chat-rule.md"
      printf '{"instructions":["/tmp/huko-chat-rule.md"]}' > /tmp/huko-chat-opencode.json
      export OPENCODE_CONFIG=/tmp/huko-chat-opencode.json
    fi
    set -- run --format json --auto -m "proxy/$MODEL"
    [ -n "${SID:-}" ] && set -- "$@" --session "$SID"
    exec timeout "${HUKO_CHAT_SECS:-900}" opencode "$@" "$MSG" >&3
    ;;
esac
echo "Unknown agent: $HUKO_AGENT"
exit 2
