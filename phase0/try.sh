#!/usr/bin/env bash
# Starts Code on a server: runs the safety checks, then brings up Code at
# https://code.<domain>, with workspaces and previews at
# ws.<domain> and preview.<domain>. With no domain given it uses the server's IP on
# sslip.io (code.1-2-3-4.sslip.io), which needs no DNS setup.
#
#   ./try.sh [domain]
#
# Needs ~/code-secrets/deepseek_key (or another key check.sh knows). The
# first time, it prints a setup code: open Code and enter it to become the
# owner.
set -euo pipefail
cd "$(dirname "$0")"

# Hetzner's metadata service knows the public IP; elsewhere take the first address.
ip=$(curl -fsS -m 3 http://169.254.169.254/hetzner/v1/metadata/public-ipv4 2>/dev/null || hostname -I | awk '{print $1}')
DOMAIN=${1:-${ip//./-}.sslip.io}

AGENT_TASK=0 ./check.sh

# Tokens that must survive redeploys (check.sh rewrites .env each run): the
# API's token for the runner, and the model proxy's token for the API.
if [[ ! -f .env.try ]]; then
  (umask 077; echo "RUNNER_TOKEN=$(openssl rand -hex 24)" > .env.try)
fi
# The proxy's token for the API's internal door (M3); older .env.try files lack it.
grep -q '^PROXY_TOKEN=' .env.try || (umask 077; echo "PROXY_TOKEN=$(openssl rand -hex 24)" >> .env.try)
sed -i '/^WORKSPACE_TOKEN=/d' .env.try
{ grep -vE '^(DOMAIN|DOCKER_GID|HOST_GID|RUNNER_TOKEN|WORKSPACE_TOKEN|PROXY_TOKEN)=' .env
  cat .env.try
  echo "DOMAIN=$DOMAIN"
  echo "DOCKER_GID=$(stat -c %g /var/run/docker.sock)"; } > .env.new && mv .env.new .env && chmod 600 .env

# Other names for Code (ALIASES="code.example.com other.example.com" in .env.try,
# each pointed at this server in DNS) forward to Code's own address. They
# only forward: Code's pages, workspaces and previews stay on one site of
# their own, so a member's preview never sits next to the other sites on
# those names, and the console's frames keep working.
ALIASES=$(sed -n 's/^ALIASES=//p' .env | tail -1 | tr -d '"')
: > aliases.caddy
for h in $ALIASES; do
  [[ $h =~ ^[a-z0-9.-]+$ ]] || { echo "ALIASES: '$h' isn't a host name"; exit 1; }
  printf '%s {\n\tredir https://code.%s{uri} 302\n}\n' "$h" "$DOMAIN" >> aliases.caddy
done
# Caddy runs with its admin API off, so it can't reload: a changed config
# (headers, names) gives it a new value here, and compose starts it afresh.
echo "CADDY_CONFIG=$(cat Caddyfile.try aliases.caddy | sha256sum | cut -c1-16)" >> .env

# The workspace image (VS Code + agents); the runner starts containers from it.
echo "Building the workspace image…"
# Codex only when asked: CODEX=1 in .env.try (about 410 MB, and it needs a
# Responses-API model such as OpenAI's).
CODEX=$(sed -n 's/^CODEX=//p' .env | tail -1)
docker build -q --build-arg WITH_CODEX="${CODEX:-0}" -t huko-code/workspace ../workspace >/dev/null

docker compose -f compose.yaml -f try.yaml up -d --build --wait --quiet-pull --remove-orphans 2>&1 | grep -vE '^\s*$' | tail -4

# A starter project, the first time.
if ! docker compose exec -T sandbox test -d /workspace/project; then
  echo "Setting up the starter project…"
  docker compose exec -T sandbox sh -c 'cp -r /opt/template /workspace/project && cd /workspace/project &&
    git init -q && git add -A && git -c user.name=owner -c user.email=owner@example.com commit -qm start &&
    npm install --no-audit --no-fund --loglevel=error && npm run build' | tail -3
fi

echo
echo "Code:      https://code.$DOMAIN"
for h in $ALIASES; do echo "           https://$h (forwards there)"; done
echo "Workspaces: https://ws.$DOMAIN (opened from the console)"
echo "Previews:  https://preview.$DOMAIN (started from the console)"
if code=$(docker compose -f compose.yaml -f try.yaml exec -T api cat /data/setup_code 2>/dev/null); then
  echo "Setup code: $code   (enter it on the page to become the owner)"
fi
