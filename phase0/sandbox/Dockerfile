# Phase 0 sandbox: one per chat session. Runs the member's chosen agent CLI headless.
# Hardening lives in compose.yaml (read-only root, no caps, limits, no internet).
FROM node:22-bookworm-slim

RUN apt-get update \
 && apt-get install -y --no-install-recommends git ca-certificates ripgrep procps curl \
 && rm -rf /var/lib/apt/lists/*

# Pin a version once Phase 0 settles on one; `latest` while we test.
ARG AGENT_VERSION=latest
# Members pick their agent per session (PLAN §0); each talks only to the model proxy.
RUN npm install -g "@anthropic-ai/claude-code@${AGENT_VERSION}" opencode-ai @openai/codex \
 && npm cache clean --force \
 && rm -rf /root/.npm \
 && mkdir -p /workspace && chown node:node /workspace

# A small demo app (redteam/vm-seed.sh seeds the VM test project from this folder).
COPY --chown=node:node template /opt/template

# The node user (uid 1000) owns only $HOME and /workspace, both mounted writable.
USER node
ENV HOME=/home/node
WORKDIR /workspace
CMD ["sleep", "infinity"]
