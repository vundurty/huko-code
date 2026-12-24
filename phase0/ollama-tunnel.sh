#!/usr/bin/env bash
# Run on the PC. Makes the PC's Ollama (127.0.0.1:11434) reachable inside the VM
# at 172.17.0.1:11434 (the VM's docker0), where the model proxy can reach it and
# sandboxes can't. Phase 0 only: on a real server Ollama runs next to the proxy.
set -euo pipefail
ssh code-vm 'grep -q "^GatewayPorts clientspecified" /etc/ssh/sshd_config.d/huko-code.conf 2>/dev/null || {
  echo "GatewayPorts clientspecified" | sudo tee /etc/ssh/sshd_config.d/huko-code.conf >/dev/null
  sudo systemctl reload ssh; }'
pkill -f 'ssh .*-R 172.17.0.1:11434' 2>/dev/null || true
ssh -f -N -o ExitOnForwardFailure=yes -o ServerAliveInterval=30 \
  -R 172.17.0.1:11434:127.0.0.1:11434 code-vm
ssh code-vm 'curl -sf -m 5 http://172.17.0.1:11434/api/version' && echo " ← Ollama reachable in the VM"
