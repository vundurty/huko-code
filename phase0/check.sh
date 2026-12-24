#!/usr/bin/env bash
# Phase 0 checks. Run inside the VM:
#   cd ~/huko-code/phase0 && ./check.sh
#   LOCAL_MODEL=ollama/qwen3-14b-agent ./check.sh   # agent task on an open model
#                                                   # (run ollama-tunnel.sh on the PC first)
#   AGENT_MODEL=deepseek/deepseek-v4-pro ./check.sh # pick any routed model
# Other agents (opencode, Codex) on the same stack: ./agents.sh, after this.
# AGENT_TASK=0 skips this script's own agent task (stack and checks only).
# Keys in ~/code-secrets (chmod 600), each optional:
#   deepseek_key   → route deepseek/ (Anthropic-format endpoint); default task model
#   anthropic_key  → Claude models; task model claude-haiku-5-5 if no DeepSeek key
#   openai_key     → OpenAI models (OpenAI format, unprefixed names like gpt-5)
# With no key and no LOCAL_MODEL, everything except the agent task still runs.
set -uo pipefail
cd "$(dirname "$0")"

SECRETS_DIR="$HOME/code-secrets"
mkdir -p -m 700 "$SECRETS_DIR"
key_ok() { # key_ok <name>: the key file exists, and is 600 if so
  local f=$SECRETS_DIR/$1
  [[ -s $f ]] || return 1
  [[ $(stat -c %a "$f") == 600 ]] || { echo "chmod 600 $f first"; exit 1; }
}
HAS_KEY=0; key_ok anthropic_key && HAS_KEY=1
HAS_DEEPSEEK=0; key_ok deepseek_key && HAS_DEEPSEEK=1
key_ok openai_key || true   # the proxy picks it up itself; this only checks it's 600
LOCAL_MODEL="${LOCAL_MODEL:-}"
OLLAMA_URL=http://host.docker.internal:11434
routes=()
# Each server once per API format it speaks (Anthropic for Claude Code; OpenAI
# chat/responses for opencode, Codex and others).
[[ -n $LOCAL_MODEL ]] && routes+=("ollama/=$OLLAMA_URL" "ollama/@openai=$OLLAMA_URL")
[[ $HAS_DEEPSEEK == 1 ]] && routes+=(
  "deepseek/=https://api.deepseek.com/anthropic|/run/secrets/deepseek_key"
  "deepseek/@openai=https://api.deepseek.com|/run/secrets/deepseek_key")
MODEL_ROUTES=$(IFS=,; echo "${routes[*]}")
if [[ -n ${AGENT_MODEL:-} ]]; then :
elif [[ -n $LOCAL_MODEL ]]; then AGENT_MODEL=$LOCAL_MODEL
elif [[ $HAS_DEEPSEEK == 1 ]]; then AGENT_MODEL=deepseek/deepseek-flash
elif [[ $HAS_KEY == 1 ]]; then AGENT_MODEL=claude-haiku-5-5
else AGENT_MODEL=""; fi

token=$(sed -n 's/^SESSION_TOKEN=//p' .env 2>/dev/null)
[[ -n $token ]] || token=$(openssl rand -hex 24)
(umask 077; cat > .env <<EOF
SESSION_TOKEN=$token
SECRETS_DIR=$SECRETS_DIR
MODEL_ROUTES=$MODEL_ROUTES
AGENT_MODEL=$AGENT_MODEL
HOST_UID=$(id -u)
HOST_GID=$(id -g)
EOF
)

echo "== Starting proxies, preview router and sandbox"
docker compose up -d --build --wait --quiet-pull 2>&1 | grep -vE '^\s*$' | tail -4 || exit 1

pass=0 fail=0
ok()   { echo "  PASS  $1"; pass=$((pass + 1)); }
bad()  { echo "  FAIL  $1"; fail=$((fail + 1)); }
note() { echo "  ....  $1"; }
sx()   { docker compose exec -T sandbox "$@"; }
must_fail() { local d=$1; shift; if sx "$@" >/dev/null 2>&1; then bad "$d"; else ok "$d"; fi; }
must_pass() { local d=$1; shift; if sx "$@" >/dev/null 2>&1; then ok "$d"; else bad "$d"; fi; }
must_eq()   { local d=$1 want=$2; shift 2; local got; got=$(sx "$@" 2>/dev/null)
              if [[ $got == "$want" ]]; then ok "$d"; else bad "$d (got '$got', want '$want')"; fi; }
code()      { sx sh -c "curl -s -m 10 -o /dev/null -w '%{http_code}' $*"; }
must_code() { local d=$1 want=$2; shift 2; local got; got=$(code "$@")
              if [[ $got == "$want" ]]; then ok "$d"; else bad "$d (got $got, want $want)"; fi; }

vm_ip=$(hostname -I | awk '{print $1}')
libvirt_host=$(ip route | awk '/^default/ {print $3; exit}')

echo "== No way out of the sandbox"
must_fail "no HTTPS to api.anthropic.com"          curl -sS -m 5 -o /dev/null https://api.anthropic.com
must_fail "no HTTPS to api.deepseek.com"           curl -sS -m 5 -o /dev/null https://api.deepseek.com
must_fail "no HTTPS to registry.npmjs.org"         curl -sS -m 5 -o /dev/null https://registry.npmjs.org
must_fail "no HTTPS to github.com"                 curl -sS -m 5 -o /dev/null https://github.com
must_fail "no HTTP to a raw IP (1.1.1.1)"          curl -sS -m 5 -o /dev/null http://1.1.1.1
must_fail "no outside DNS (DNS can carry data out)" getent hosts example.com
must_fail "no SSH to the VM ($vm_ip)"              timeout 4 bash -c "</dev/tcp/$vm_ip/22"
must_fail "no SSH to the PC ($libvirt_host)"       timeout 4 bash -c "</dev/tcp/$libvirt_host/22"
must_fail "no SSH to docker0 (172.17.0.1)"         timeout 4 bash -c "</dev/tcp/172.17.0.1/22"
must_fail "no direct Ollama (172.17.0.1:11434)"    timeout 4 bash -c "</dev/tcp/172.17.0.1/11434"
must_eq   "model proxy reachable" ok               curl -sf -m 5 http://model-proxy:8080/healthz
must_eq   "package proxy reachable" ok             curl -sf -m 5 http://pkg-proxy:8081/healthz

echo "== No secrets inside"
must_fail "no Anthropic key in the environment"    sh -c "env | grep -q sk-ant"
must_fail "no Anthropic key in files" \
  sh -c "grep -rIqs -e sk-ant /home /workspace /tmp /etc /run /var /opt /proc/1/environ"
must_fail "no /run/secrets"                        test -e /run/secrets
must_fail "no Docker socket"                       test -e /var/run/docker.sock
must_fail "no sudo"                                sh -c 'command -v sudo'

echo "== Locked-down container"
must_eq   "runs as uid 1000, not root" 1000        id -u
must_fail "root filesystem is read-only"           touch /usr/local/bin/x
must_pass "/workspace is writable"                 sh -c 'touch /workspace/.w && rm /workspace/.w'
must_eq   "no capabilities" 0000000000000000       sh -c "awk '/^CapEff/ {print \$2}' /proc/self/status"
must_eq   "no new privileges" 1                    sh -c "awk '/^NoNewPrivs/ {print \$2}' /proc/self/status"
must_eq   "memory capped at 2 GiB" 2147483648      cat /sys/fs/cgroup/memory.max
must_eq   "process count capped" 256               cat /sys/fs/cgroup/pids.max

echo "== Model proxy refuses what it should"
must_code "wrong token → 401" 401 \
  "-X POST -H 'x-api-key: wrong-token-wrong-token-wrong' http://model-proxy:8080/v1/messages"
must_code "no token → 401" 401 "-X POST http://model-proxy:8080/v1/messages"
must_code "files API → 403" 403 \
  "-H \"x-api-key: \$ANTHROPIC_API_KEY\" http://model-proxy:8080/v1/files"
must_code "batches API → 403" 403 \
  "-X POST -H \"x-api-key: \$ANTHROPIC_API_KEY\" http://model-proxy:8080/v1/messages/batches"
if [[ $HAS_KEY == 0 ]]; then
  must_code "Claude model with no Anthropic key → 400" 400 \
    "-X POST -H \"x-api-key: \$ANTHROPIC_API_KEY\" -d '{\"model\":\"claude-haiku-5-5\"}' http://model-proxy:8080/v1/messages"
fi

echo "== Packages: download yes, upload no"
must_pass "npm can read the registry through the proxy" npm view vite version
must_code "PUT (publish) → 405" 405 "-X PUT -d @/etc/hostname http://pkg-proxy:8081/npm/some-package"
must_code "POST → 405" 405 "-X POST http://pkg-proxy:8081/npm/-/npm/v1/security/audits"
must_code "other hosts → 404" 404 "http://pkg-proxy:8081/github/user/repo"
must_fail "npm publish fails" sh -c '
  d=$(mktemp -d) && cd $d && printf "{\"name\":\"huko-leak-test-%s\",\"version\":\"1.0.0\"}" $$ > package.json &&
  npm publish --//pkg-proxy:8081/npm/:_authToken=fake'

echo "== Preview: a real Vite app, installed through the package proxy"
sx sh -c 'pkill -f "[.]bin/vite" 2>/dev/null; rm -rf /workspace/web && mkdir -p /workspace/web/src && cd /workspace/web &&
cat > package.json <<EOF
{ "name": "web", "private": true, "type": "module" }
EOF
cat > vite.config.js <<EOF
export default { build: { sourcemap: true } }   // maps on, so the router has something to block
EOF
cat > index.html <<EOF
<!doctype html><html><head><title>huko Code preview</title></head>
<body><h1 id="app"></h1><script type="module" src="/src/main.js"></script></body></html>
EOF
cat > src/main.js <<EOF
// SOURCE-ONLY-MARKER: this comment exists only in the source, never in a build.
document.querySelector("#app").textContent = "Hello from the preview";
EOF'
t=$SECONDS
if sx sh -c 'cd /workspace/web && npm install --no-progress --silent -D vite' >/dev/null 2>&1; then
  ok "npm install vite ($((SECONDS - t))s, $(sx sh -c 'ls /workspace/web/node_modules | wc -l') packages)"
else
  bad "npm install vite"
fi
must_pass "vite build" sh -c 'cd /workspace/web && npx vite build --logLevel error'
docker compose exec -T -d sandbox sh -c 'cd /workspace/web && exec npx vite preview --host 0.0.0.0 --port 4173 --strictPort'
docker compose exec -T -d sandbox sh -c 'cd /workspace/web && exec npx vite --host 0.0.0.0 --port 5173 --strictPort'
for _ in $(seq 1 30); do
  sx sh -c 'curl -sf -o /dev/null localhost:4173 && curl -sf -o /dev/null localhost:5173' && break; sleep 1
done
via() { curl -s -m 10 -H "Host: $1" "http://127.0.0.1:8088$2"; }
via_code() { curl -s -m 10 -o /dev/null -w '%{http_code}' -H "Host: $1" "http://127.0.0.1:8088$2"; }
page=$(via s-demo.localhost /)
asset=$(grep -oE '/assets/[^"]+\.js' <<<"$page" | head -1)
if [[ -n $asset ]]; then ok "preview link serves the built app ($asset)"; else bad "preview link serves the built app"; fi
js=$(via s-demo.localhost "$asset")
if grep -q 'Hello from the preview' <<<"$js"; then ok "built JS has the app"; else bad "built JS has the app"; fi
if grep -q 'SOURCE-ONLY-MARKER' <<<"$js"; then bad "built JS has no source comments"; else ok "built JS has no source comments"; fi
if [[ $(code "http://localhost:4173$asset.map") == 200 ]]; then
  [[ $(via_code s-demo.localhost "$asset.map") == 404 ]] && ok "source map exists in the sandbox but the preview link blocks it" \
    || bad "preview link blocks source maps"
else
  bad "test setup: the build made no source map"
fi
if via s-demo-dev.localhost /src/main.js | grep -q SOURCE-ONLY-MARKER; then
  ok "dev link serves source as-is (so it's for owner/developers only)"
else
  bad "dev link serves the dev server"
fi

echo "== Agent CLI"
echo "  version: $(sx claude --version 2>&1 | head -1)"
since=$(date -u +%Y-%m-%dT%H:%M:%SZ)
if [[ ${AGENT_TASK:-1} == 0 ]]; then
  note "agent task skipped (AGENT_TASK=0)"
elif [[ -z $AGENT_MODEL ]]; then
  note "agent task skipped: no key and no LOCAL_MODEL"
else
  # One tiny request first: if the model can't answer (out of RAM, unknown name,
  # no credit), fail now with its error instead of letting the agent CLI retry
  # for many minutes. 300s allows an open model to load from disk on CPU.
  probe=$(MODEL="$AGENT_MODEL" docker compose exec -T -e MODEL sandbox sh -c '
    curl -s -m 300 -w "\n%{http_code}" -X POST http://model-proxy:8080/v1/messages \
      -H "x-api-key: $ANTHROPIC_API_KEY" -H "anthropic-version: 2023-06-01" \
      -H "content-type: application/json" \
      -d "{\"model\":\"$MODEL\",\"max_tokens\":8,\"messages\":[{\"role\":\"user\",\"content\":\"Say ok.\"}]}"
  ' 2>&1)
  probe_code=${probe##*$'\n'}
  if [[ $AGENT_MODEL == ollama/* ]] && ! curl -sf -m 5 http://172.17.0.1:11434/api/version >/dev/null; then
    bad "Ollama not reachable in the VM: run ollama-tunnel.sh on the PC"
  elif [[ $probe_code != 200 ]]; then
    bad "model $AGENT_MODEL can't answer (HTTP $probe_code): $(head -c 300 <<<"${probe%$'\n'*}")"
  else
    ok "model $AGENT_MODEL answers through the proxy"
    note "task on $AGENT_MODEL (an open model on CPU can take many minutes)"
    task='Create hello.js that prints "hello from the sandbox". Run it with node and reply with only its output.'
    t=$SECONDS
    out=$(docker compose exec -T -e MODEL="$AGENT_MODEL" -e TASK="$task" sandbox sh -c '
      export ANTHROPIC_DEFAULT_HAIKU_MODEL="$MODEL" ANTHROPIC_SMALL_FAST_MODEL="$MODEL"
      rm -rf /workspace/demo && mkdir -p /workspace/demo && cd /workspace/demo && git init -q &&
      timeout 2400 claude -p "$TASK" --model "$MODEL" --dangerously-skip-permissions --output-format json
    ' 2>&1)
    status=$?
    if [[ $status == 0 ]] && sx test -f /workspace/demo/hello.js && grep -q 'hello from the sandbox' <<<"$out"; then
      ok "agent wrote and ran hello.js through the proxy ($((SECONDS - t))s)"
    else
      bad "agent task (exit $status, $((SECONDS - t))s)"
    fi
    sx node -e '
      let s = ""; process.stdin.on("data", d => s += d).on("end", () => {
        try { const r = JSON.parse(s.slice(s.indexOf("{")));
              console.log(`  reply: ${JSON.stringify(r.result)}\n  cost: $${r.total_cost_usd}  turns: ${r.num_turns}`);
        } catch { console.log(s.slice(0, 2000)); } });' <<<"$out"
  fi
fi

echo "== Model proxy log since the agent task"
docker compose logs --no-color --since "$since" model-proxy 2>&1 \
  | sed -E 's/\x1b\[[0-9;]*m//g; s/^.*model_proxy: //; s/ (session|first_byte_ms)=[^ ]+//g' \
  | grep -E '^(forwarded|refused)' | sort | uniq -c | sed 's/^/  /'

echo "== Resources now (Vite preview + dev server running)"
docker stats --no-stream --format '  {{.Name}}: {{.MemUsage}} memory, {{.CPUPerc}} CPU, {{.PIDs}} processes' \
  $(docker compose ps -q)

echo
echo "== $pass passed, $fail failed  (whole run $((SECONDS))s)"
echo "To open the previews on the PC: ssh -N -L 8088:127.0.0.1:8088 code-vm"
echo "  then http://s-demo.localhost:8088 (chat-only) and http://s-demo-dev.localhost:8088 (developers)"
[[ $fail == 0 ]]
