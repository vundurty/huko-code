#!/bin/sh
# Starts a workspace: the first time, clones the project from the server's
# copy and sets up the agents; every time, makes sure our extensions are in
# and starts code-server. Login is done before anyone reaches it (Caddy asks
# Code's API), so code-server itself runs with --auth none on a network only
# Caddy can reach.
set -eu
H=/home/node
P=/workspace/project
DATA=$H/.local/share/code-server
mkdir -p "$DATA/User" "$H/.config"

git config --global user.name "$HUKO_NAME"
git config --global user.email "$HUKO_USERNAME@users.code.local"
git config --global init.defaultBranch main
git config --global --replace-all safe.directory '*'

if [ ! -d "$P/.git" ]; then
  echo "Cloning the project…"
  git clone -q --no-hardlinks --branch "$HUKO_BRANCH" /srv/origin.git "$P" 2>/dev/null \
    || git clone -q --no-hardlinks /srv/origin.git "$P"
fi
# The server's copy is read-only to workspaces; work is sent for review instead.
git -C "$P" remote set-url origin /srv/origin.git
# Opened again: take what's new on the server (merged work, folders the
# owner opened) when nothing here is unsaved or unsent, so nobody starts on
# an old copy. Only a fast-forward: work of their own is never touched.
if [ -z "$(git -C "$P" status --porcelain 2>/dev/null)" ]; then
  git -C "$P" fetch -q origin 2>/dev/null \
    && git -C "$P" merge -q --ff-only '@{upstream}' 2>/dev/null \
    || true
fi

[ -f "$DATA/User/settings.json" ] || cp /opt/huko/settings.json "$DATA/User/settings.json"

# Folder rules: files in Read folders are read-only in the editor. Only a
# help (the server refuses changes outside Edit folders anyway), so a
# settings file jq can't read (comments) is left alone.
RO=${HUKO_READONLY:-'{"include":[],"exclude":[]}'}
jq --argjson ro "$RO" '
  def globs(l): l | map({key: ., value: true}) | from_entries;
  ."files.readonlyInclude" = globs($ro.include)
  | ."files.readonlyExclude" = globs($ro.exclude)
  | if ."files.readonlyInclude" == {} then del(."files.readonlyInclude") else . end
  | if ."files.readonlyExclude" == {} then del(."files.readonlyExclude") else . end' \
  "$DATA/User/settings.json" > "$DATA/User/settings.json.new" 2>/dev/null \
  && mv "$DATA/User/settings.json.new" "$DATA/User/settings.json" \
  || rm -f "$DATA/User/settings.json.new"

# Agent settings, rewritten at every start from the models this person can
# use now (HUKO_MODELS, from the console) and the one they start with
# (HUKO_MODEL). Only the proxy's address and this start's AI token go in,
# never a provider key. Formats: anthropic (Claude Code), chat (opencode and
# most others), responses (Codex).
MODELS=${HUKO_MODELS:-[]}
pick() { # pick <format>: HUKO_MODEL if it speaks <format>, else the first that does
  printf %s "$MODELS" | jq -r --arg f "$1" --arg m "${HUKO_MODEL:-}" '
    [.[] | select(.formats | index($f)) | .name] as $n
    | if ($n | index($m)) then $m else ($n[0] // "") end'
}
context_of() { printf %s "$MODELS" | jq -r --arg m "$1" '(.[] | select(.name == $m) | .context) // 128000'; }

# Claude Code: its own model names work as they are; anything else (DeepSeek,
# Kimi, local) also stands in for its haiku/sonnet/opus defaults, so its
# background calls don't ask for a model nobody set up.
CLAUDE_MODEL=$(pick anthropic)
if [ -n "$CLAUDE_MODEL" ]; then
  export ANTHROPIC_MODEL="$CLAUDE_MODEL"
  case "$CLAUDE_MODEL" in
    claude-*)
      HAIKU=$(printf %s "$MODELS" | jq -r '[.[] | select((.formats | index("anthropic")) and (.name | test("haiku"))) | .name][0] // ""')
      export ANTHROPIC_DEFAULT_HAIKU_MODEL="${HAIKU:-$CLAUDE_MODEL}" ;;
    *)
      export ANTHROPIC_DEFAULT_HAIKU_MODEL="$CLAUDE_MODEL" ANTHROPIC_DEFAULT_SONNET_MODEL="$CLAUDE_MODEL" \
        ANTHROPIC_DEFAULT_OPUS_MODEL="$CLAUDE_MODEL" CLAUDE_CODE_MAX_CONTEXT_TOKENS="$(context_of "$CLAUDE_MODEL")" ;;
  esac
fi

# The same goes into Claude Code's own settings, so it holds however claude is
# started (VS Code's panel, a terminal, a script). Other settings are kept.
mkdir -p "$H/.claude"
[ -s "$H/.claude/settings.json" ] || echo '{}' > "$H/.claude/settings.json"
jq --arg m "$CLAUDE_MODEL" '
  (.env // {}) as $e
  | .env = ($e | del(.ANTHROPIC_MODEL, .ANTHROPIC_DEFAULT_HAIKU_MODEL, .ANTHROPIC_DEFAULT_SONNET_MODEL, .ANTHROPIC_DEFAULT_OPUS_MODEL, .CLAUDE_CODE_MAX_CONTEXT_TOKENS))
  | .env += ($ENV | with_entries(select(.key | test("^(ANTHROPIC_MODEL|ANTHROPIC_DEFAULT_(HAIKU|SONNET|OPUS)_MODEL|CLAUDE_CODE_MAX_CONTEXT_TOKENS)$"))))
  | if $m == "" then del(.model) else .model = $m end
  | if .env == {} then del(.env) else . end' "$H/.claude/settings.json" > "$H/.claude/settings.json.new" \
  && mv "$H/.claude/settings.json.new" "$H/.claude/settings.json"

# opencode: chat-format models through the OpenAI-compatible provider; models
# that only speak Anthropic's format through its Anthropic provider.
mkdir -p "$H/.config/opencode" "$H/.codex"
CHAT_MODEL=$(pick chat)
OC_MODEL=$([ -n "$CHAT_MODEL" ] && echo "proxy/$CHAT_MODEL" || { [ -n "$CLAUDE_MODEL" ] && echo "proxy-anthropic/$CLAUDE_MODEL"; } || true)
printf %s "$MODELS" | jq --arg model "$OC_MODEL" '
  def entries(f): map(select(f)) | map({ key: .name, value: { name: .name, limit: { context: .context, output: 32000 } } }) | from_entries;
  {
    "$schema": "https://opencode.ai/config.json",
    autoupdate: false,
    share: "disabled",
    provider: ({
      proxy: { npm: "@ai-sdk/openai-compatible", name: "Code", options: { baseURL: "http://model-proxy:8080/v1", apiKey: "{env:OPENAI_API_KEY}" },
               models: entries(.formats | index("chat")) },
      "proxy-anthropic": { npm: "@ai-sdk/anthropic", name: "Code (Anthropic format)", options: { baseURL: "http://model-proxy:8080/v1", apiKey: "{env:ANTHROPIC_API_KEY}" },
               models: entries((.formats | index("anthropic")) and ((.formats | index("chat")) | not)) }
    } | with_entries(select(.value.models != {})))
  } + (if $model == "" then {} else { model: $model } end)' > "$H/.config/opencode/opencode.json"

# Codex speaks only the Responses API (OpenAI and local servers).
CODEX_MODEL=$(pick responses)
if [ -n "$CODEX_MODEL" ] && command -v codex >/dev/null; then
  cat > "$H/.codex/config.toml" <<T
# Written by {c}ode at every start: change models in the console instead.
model = "$CODEX_MODEL"
model_provider = "proxy"
check_for_update_on_startup = false

[model_providers.proxy]
name = "Code"
base_url = "http://model-proxy:8080/v1"
env_key = "OPENAI_API_KEY"
wire_api = "responses"
T
else
  rm -f "$H/.codex/config.toml"
fi
# Claude Code: skip its first-run login, accept the proxy token as the key,
# and trust the project folder. Its trust question guards against a repo's
# hooks running programs; here they'd run in this sandbox (no keys, no
# internet, the team's own repo), so members aren't asked. Merged each start,
# so a new token or an old workspace gets it too.
if [ -n "${ANTHROPIC_API_KEY:-}" ]; then
  tail20=$(printf %s "$ANTHROPIC_API_KEY" | tail -c 20)
  [ -s "$H/.claude.json" ] || echo '{}' > "$H/.claude.json"
  jq --arg k "$tail20" --arg p "$P" '
    .hasCompletedOnboarding = true
    | .customApiKeyResponses.approved = (((.customApiKeyResponses.approved // []) + [$k]) | unique)
    | .customApiKeyResponses.rejected = (.customApiKeyResponses.rejected // [])
    | .projects[$p].hasTrustDialogAccepted = true' "$H/.claude.json" > "$H/.claude.json.new" \
    && mv "$H/.claude.json.new" "$H/.claude.json"
fi

# Chat-only members have no editor: nothing listens here, and only the
# image's own scripts (chat turns, sends) run inside, started by the runner.
if [ "${HUKO_CHAT_ONLY:-0}" = 1 ]; then
  mkdir -p "$DATA"
  touch "$DATA/heartbeat" /tmp/huko-ready
  exec sleep infinity
fi

# Our extensions come with the image ({c}ode's built in, Claude Code's in
# /opt/huko/ext). Workspaces from before had their own copies (338 MB each):
# those go. The Claude Code panel only when this person has a model it can
# use (a key on Keys & models that speaks Anthropic's format): a panel with
# nothing behind it only misleads. Checked at every start.
EXT=$DATA/extensions
mkdir -p "$EXT"
rm -rf "$EXT"/anthropic.claude-code-* "$EXT"/huko.code-*
[ -s "$EXT/extensions.json" ] || echo '[]' > "$EXT/extensions.json"
if [ -n "$CLAUDE_MODEL" ]; then claude_ext=/opt/huko/claude-ext.json; else claude_ext=/dev/null; fi
jq --slurpfile add "$claude_ext" '
  map(select(.identifier.id != "anthropic.claude-code" and .identifier.id != "huko.code")) + $add' \
  "$EXT/extensions.json" > "$EXT/extensions.json.new" && mv "$EXT/extensions.json.new" "$EXT/extensions.json"

set -- --bind-addr 0.0.0.0:8080 --auth none --disable-telemetry --disable-update-check \
  --disable-getting-started-override --disable-workspace-trust
if [ "${HUKO_FILES:-0}" != 1 ]; then
  set -- "$@" --disable-file-downloads --disable-file-uploads
fi
cd "$P"
exec code-server "$@" "$P"
