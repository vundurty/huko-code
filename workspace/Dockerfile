# A workspace: VS Code in the browser (code-server) with the coding agents,
# for one member on one project. The runner (crates/runner) starts one per
# member with a read-only root, no capabilities, its own network with no way
# out except the model and package proxies, and memory/CPU limits.
#
# Versions are pinned. Extensions come from files we checked, not from members
# browsing a store: an Open VSX copy of the Claude Code extension was found
# tampered in 2026-10, so ours is Anthropic's own (verified publisher on Open
# VSX), pinned by version and SHA-256.

# The {c}ode extension, packed into a .vsix.
FROM node:22-bookworm-slim AS ext
WORKDIR /ext
COPY extension/ ./
RUN npx -y @vscode/vsce@3 package --allow-missing-repository --skip-license -o /huko-code.vsix \
 && node -p "require('./package.json').version" > /huko-code.version

# Node 24: code-server needs it, so the one Node serves both it and projects.
FROM node:24-bookworm-slim
ARG CODE_SERVER_VERSION=4.151.0
ARG CLAUDE_EXT_VERSION=2.1.355
ARG CLAUDE_EXT_SHA256=9056d2ade6bbf96634217c71291433bcd9901e16bbeb66cbda0fddae75cf3e8c
# Codex (about 410 MB) only works with Responses-API models (OpenAI, local
# servers), so it's in the image only when the owner asks (CODEX=1 in .env.try).
ARG WITH_CODEX=0

# Kept small on purpose (each part checked 2026-12-23): code-server uses the
# image's Node instead of its own copy (122 MB), and its built-in Copilot
# goes (266 MB: no GitHub sign-in or internet here, so it can't work). The
# small Copilot library stays: VS Code's server loads it at start; only the
# program it would run is removed.
RUN apt-get update \
 && apt-get install -y --no-install-recommends git ca-certificates ripgrep procps curl less nano python3 jq \
 && curl -fsSL -o /tmp/cs.deb "https://github.com/coder/code-server/releases/download/v${CODE_SERVER_VERSION}/code-server_${CODE_SERVER_VERSION}_amd64.deb" \
 && dpkg -i /tmp/cs.deb && rm /tmp/cs.deb \
 && rm -rf /var/lib/apt/lists/* \
 && ln -sf /usr/local/bin/node /usr/lib/code-server/lib/node \
 && rm -rf /usr/lib/code-server/lib/vscode/extensions/copilot \
    /usr/lib/code-server/lib/vscode/node_modules/@microsoft/copilot-sdk-linux-x64

# The agents members run in the terminal; each talks only to the model proxy.
# Claude Code's version matches the extension's, so the extension can use the
# same program. opencode's installer copies the right build for this CPU into
# its bin folder, so the per-CPU packages it came from go (206 MB).
RUN npm install -g "@anthropic-ai/claude-code@${CLAUDE_EXT_VERSION}" opencode-ai $([ "$WITH_CODEX" = 1 ] && echo @openai/codex) \
 && rm -rf /usr/local/lib/node_modules/opencode-ai/node_modules \
 && opencode --version >/dev/null \
 && npm cache clean --force && rm -rf /root/.npm

# Our extensions are installed once here, not into every member's workspace
# (which cost 338 MB each). {c}ode's is built in. Claude Code's lives in
# /opt/huko/ext, and each workspace's extension list points at it only when
# the person has a model it can use (entrypoint.sh): code-server can't turn
# off a built-in one. It carries its own copy of the Claude Code program;
# when that's the same as the one above, it points there instead (320 MB).
COPY --from=ext /huko-code.vsix /huko-code.version /opt/huko/
RUN mkdir -p /opt/huko /tmp/ext \
 && curl -fsSL -o /tmp/claude-code.vsix \
    "https://open-vsx.org/api/Anthropic/claude-code/linux-x64/${CLAUDE_EXT_VERSION}/file/Anthropic.claude-code-${CLAUDE_EXT_VERSION}@linux-x64.vsix" \
 && echo "${CLAUDE_EXT_SHA256}  /tmp/claude-code.vsix" | sha256sum -c - \
 && code-server --extensions-dir /tmp/ext --install-extension /tmp/claude-code.vsix >/dev/null \
 && code-server --extensions-dir /tmp/ext --install-extension /opt/huko/huko-code.vsix >/dev/null \
 && B=/usr/lib/code-server/lib/vscode/extensions \
 && mv /tmp/ext/huko.code-* "$B/huko.code" \
 && mkdir -p /opt/huko/ext && mv /tmp/ext/anthropic.claude-code-* /opt/huko/ext/anthropic.claude-code \
 && jq '.[] | select(.identifier.id == "anthropic.claude-code") | .location.path = "/opt/huko/ext/anthropic.claude-code" | del(.relativeLocation)' \
      /tmp/ext/extensions.json > /opt/huko/claude-ext.json \
 && N=/opt/huko/ext/anthropic.claude-code/resources/native-binary/claude C=$(readlink -f "$(command -v claude)") \
 && if cmp -s "$N" "$C"; then ln -sf "$C" "$N"; fi \
 && rm -rf /tmp/ext /tmp/claude-code.vsix /opt/huko/huko-code.vsix /root/.local/share/code-server \
 && mkdir -p /workspace && chown node:node /workspace
COPY settings.json entrypoint.sh send.sh check.sh preview.sh chat.sh /opt/huko/
# Scratch space for review checks (check.sh) and previews (preview.sh), owned like /workspace.
RUN mkdir -p /work && chown node:node /work
ENV CLAUDE_EXT_VERSION=${CLAUDE_EXT_VERSION} \
    HOME=/home/node \
    SHELL=/bin/bash \
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \
    DISABLE_AUTOUPDATER=1 \
    DISABLE_TELEMETRY=1 \
    DISABLE_ERROR_REPORTING=1 \
    NPM_CONFIG_REGISTRY=http://pkg-proxy:8081/npm/ \
    COREPACK_NPM_REGISTRY=http://pkg-proxy:8081/npm \
    NPM_CONFIG_AUDIT=false \
    NPM_CONFIG_FUND=false \
    NPM_CONFIG_UPDATE_NOTIFIER=false

USER node
WORKDIR /workspace
EXPOSE 8080
HEALTHCHECK --interval=5s --timeout=3s --start-period=5s --retries=3 \
  CMD curl -fsS -o /dev/null http://127.0.0.1:8080/healthz || exit 1
ENTRYPOINT ["/bin/sh", "/opt/huko/entrypoint.sh"]
