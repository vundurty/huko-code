#!/usr/bin/env bash
# Runs the same small task with each coding agent, through the model proxy,
# in the locked-down sandbox. Run ./check.sh first: it starts the stack with
# the routes for your keys (and LOCAL_MODEL for Ollama).
#
#   ./agents.sh deepseek/deepseek-flash claude opencode
#   WIRING=1 ./agents.sh ollama/qwen3-4b-agent claude opencode codex
#
# WIRING=1 only checks that each agent's first request reaches the model and
# gets a 200 (for slow local models); otherwise the agent must write and run
# hello.js. TASK=tests gives a bigger job: a module plus tests that must pass.
# Agents: claude, opencode, codex (default: all three). Each agent's raw output
# is kept in runs/ (git-ignored) for designing Code's chat.
set -uo pipefail
cd "$(dirname "$0")"

MODEL=${1:?usage: ./agents.sh <model> [agent...]}; shift
agents=("$@"); [[ ${#agents[@]} == 0 ]] && agents=(claude opencode codex)
WIRING=${WIRING:-0}
LIMIT=${LIMIT:-$([[ $WIRING == 1 ]] && echo 300 || echo 900)}
TASK_NAME=${TASK:-hello}
case $TASK_NAME in
  hello) TASK='Create hello.js that prints "hello from the sandbox". Run it with node and reply with only its output.' ;;
  tests) TASK='Create slugify.js (CommonJS) exporting slugify(text): lowercase, accents removed (é -> e), anything not a-z or 0-9 becomes one hyphen, no hyphens at the ends. Write slugify.test.js with node:test covering at least 5 cases, including empty input and accents. Run node --test and fix things until every test passes, then reply with one short summary line.' ;;
  *) echo "TASK must be hello or tests"; exit 2 ;;
esac
mkdir -p runs

pass=0 fail=0
ok()  { echo "  PASS  $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL  $1"; fail=$((fail + 1)); }
sx()  { docker compose exec -T "$@"; }

# What each agent calls on the proxy, to find its requests in the log.
declare -A API_PATH=([claude]=/v1/messages [opencode]=/v1/chat/completions [codex]=/v1/responses)

# Agent settings live in the sandbox's home volume; only the proxy's address
# and the session token go in, never a real key.
setup_opencode() {
  sx -e MODEL="$MODEL" sandbox sh -c 'mkdir -p ~/.config/opencode && cat > ~/.config/opencode/opencode.json <<J
{
  "\$schema": "https://opencode.ai/config.json",
  "autoupdate": false,
  "share": "disabled",
  "provider": {
    "proxy": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "Code model proxy",
      "options": { "baseURL": "http://model-proxy:8080/v1", "apiKey": "{env:OPENAI_API_KEY}" },
      "models": { "$MODEL": { "name": "$MODEL" } }
    }
  }
}
J'
}
setup_codex() {
  sx -e MODEL="$MODEL" sandbox sh -c 'mkdir -p ~/.codex && cat > ~/.codex/config.toml <<T
model = "$MODEL"
model_provider = "proxy"
check_for_update_on_startup = false

[model_providers.proxy]
name = "Code model proxy"
base_url = "http://model-proxy:8080/v1"
env_key = "OPENAI_API_KEY"
wire_api = "responses"
T'
}

run_agent() { # run_agent <agent> <dir>: prints the agent's output
  local cmd
  case $1 in
    claude) cmd='env ANTHROPIC_DEFAULT_HAIKU_MODEL="$MODEL" claude -p "$TASK" --model "$MODEL" --dangerously-skip-permissions --output-format json' ;;
    opencode) cmd='opencode run --format json --auto -m "proxy/$MODEL" "$TASK"' ;;
    codex) cmd='codex exec --json --skip-git-repo-check --dangerously-bypass-approvals-and-sandbox "$TASK"' ;;
  esac
  sx -e MODEL="$MODEL" -e TASK="$TASK" -e DIR="$2" sandbox sh -c "
    rm -rf \"\$DIR\" && mkdir -p \"\$DIR\" && cd \"\$DIR\" && git init -q &&
    timeout $LIMIT $cmd" 2>&1
}

echo "== Agents on $MODEL ($([[ $WIRING == 1 ]] && echo 'wiring only' || echo 'full task'), ${LIMIT}s each)"
for agent in "${agents[@]}"; do
  [[ -n ${API_PATH[$agent]:-} ]] || { bad "$agent: unknown agent"; continue; }
  [[ $(type -t "setup_$agent") == function ]] && "setup_$agent"
  dir=/workspace/demo-$agent
  since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  t=$SECONDS
  out=$(run_agent "$agent" "$dir"); status=$?
  secs=$((SECONDS - t))
  printf '%s\n' "$out" > "runs/$agent-$TASK_NAME-${MODEL//\//_}.out"
  log=$(docker compose logs --no-color --since "$since" model-proxy 2>&1 | sed -E 's/\x1b\[[0-9;]*m//g')
  calls=$(grep -c "forwarded.*path=${API_PATH[$agent]} status=200" <<<"$log")
  echo "  ....  $agent $(sx sandbox sh -c "$agent --version 2>/dev/null | head -1"): exit $status, ${secs}s, $calls model calls answered"
  if [[ $WIRING == 1 ]]; then
    if (( calls > 0 )); then ok "$agent reaches the model through the proxy"
    else bad "$agent never got an answer from the model"; fi
  else
    if [[ $TASK_NAME == hello ]]; then
      got=$(sx sandbox sh -c "cd $dir && node hello.js" 2>/dev/null)
      [[ $got == "hello from the sandbox" ]]; done_ok=$?
    else # our own check, not the agent's word: its tests must pass, plus two cases it may have skipped
      got=$(sx sandbox sh -c "cd $dir && node --test --test-reporter=tap 2>&1 | grep -E '^# (pass|fail)' | tr '\n' ' ';
        node -e 'const s=require(\"./slugify.js\"); const f=s.slugify||s;
          process.exit(f(\"  Héllo, Wörld!! \")===\"hello-world\" && f(\"\")===\"\" ? 0 : 1)' && echo ours-ok" 2>/dev/null)
      [[ $got == *"# fail 0"* && $got == *ours-ok* ]]; done_ok=$?
    fi
    if (( done_ok == 0 )); then ok "$agent did the $TASK_NAME task (${secs}s, $calls calls)"
    else bad "$agent $TASK_NAME task (got '${got}')"; fi
  fi
  if (( calls == 0 )) || [[ $WIRING != 1 && $done_ok != 0 ]]; then
    echo "        last output:"; tail -c 1200 <<<"$out" | sed 's/^/        | /'
    echo "        proxy:"; grep -E "forwarded|refused" <<<"$log" | sed -E 's/^.*model_proxy: //' | tail -5 | sed 's/^/        | /'
  fi
done
echo
echo "== $pass passed, $fail failed"
