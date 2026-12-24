#!/usr/bin/env bash
# Installs huko {c}ode on a fresh Ubuntu or Debian server, in one go:
#
#   curl -fsSL https://code.huko.in/install.sh | sudo bash -s -- code.example.com
#
# or, from a copy of this repository: sudo ./install.sh [code.example.com]
#
# It installs Docker (from Docker's own packages) and git, turns on automatic
# security updates, makes a `code` user to run Code, gets the newest signed
# release of Code into /home/code/huko-code and runs phase0/try.sh, which runs the safety checks
# and starts Code with HTTPS. Code lives at the address you give, with
# workspaces at ws.<address> and previews at preview.<address>: point
# <address> and *.<address> at this server first (two DNS records).
#
# Use a server of its own for Code: it runs your team's code in containers.
set -euo pipefail

ADDRESS=${1:-}
REPO=${HUKO_REPO:-https://github.com/vundurty/huko-code}
if [[ -z "$ADDRESS" && ! -f /home/code/huko-code/phase0/.env.try ]]; then
  echo "Give Code's address, e.g. ... | sudo bash -s -- code.example.com" >&2
  echo "Point it and its wildcard (code.example.com and *.code.example.com) at this server first." >&2
  exit 1
fi
[[ -z "$ADDRESS" || "$ADDRESS" =~ ^[a-z0-9.-]+\.[a-z0-9-]+$ ]] || { echo "'$ADDRESS' isn't a host name." >&2; exit 1; }
[[ $(id -u) == 0 ]] || { echo "Run it as root (sudo)." >&2; exit 1; }
. /etc/os-release
[[ "$ID" == ubuntu || "$ID" == debian ]] || { echo "This installs on Ubuntu or Debian; this is $PRETTY_NAME." >&2; exit 1; }

mem=$(awk '/MemTotal/ {print int($2/1024/1024 + 0.5)}' /proc/meminfo)
if (( mem < 4 )); then
  echo "This server has ${mem} GB of memory; Code needs at least 4 GB." >&2
  exit 1
fi

echo "== Packages"
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq ca-certificates curl git openssh-client openssl python3 unattended-upgrades >/dev/null
# Security updates install by themselves.
printf 'APT::Periodic::Update-Package-Lists "1";\nAPT::Periodic::Unattended-Upgrade "1";\n' > /etc/apt/apt.conf.d/20auto-upgrades

if ! docker compose version >/dev/null 2>&1; then
  echo "== Docker"
  install -m 0755 -d /etc/apt/keyrings
  curl -fsSL "https://download.docker.com/linux/$ID/gpg" -o /etc/apt/keyrings/docker.asc
  chmod a+r /etc/apt/keyrings/docker.asc
  echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] https://download.docker.com/linux/$ID ${VERSION_CODENAME} stable" \
    > /etc/apt/sources.list.d/docker.list
  apt-get update -qq
  apt-get install -y -qq docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin >/dev/null
  systemctl enable --now docker >/dev/null
fi

echo "== The code user"
id code >/dev/null 2>&1 || useradd --create-home --shell /bin/bash code
# Running containers is what Code does; the docker group is how it may.
usermod -aG docker code

echo "== Code"
here=$(cd "$(dirname "${BASH_SOURCE[0]:-.}")" && pwd)
if [[ -f "$here/phase0/try.sh" && "$here" != /home/code/huko-code ]]; then
  # Run from a copy: use that copy.
  rm -rf /home/code/huko-code.new
  cp -a "$here" /home/code/huko-code.new
  [[ -d /home/code/huko-code ]] && mv /home/code/huko-code "/home/code/huko-code.old-$(date +%s)"
  mv /home/code/huko-code.new /home/code/huko-code
elif [[ ! -d /home/code/huko-code ]]; then
  su - code -c "git clone --quiet '$REPO' huko-code"
  # The newest signed release, not whatever is on main right now. The
  # release keys are kept outside the checkout from here on.
  su - code -c "cd ~/huko-code && phase0/take-release.sh --fresh"
fi
chown -R code:code /home/code/huko-code

echo "== Starting Code (the safety checks take a few minutes)"
su - code -c "cd ~/huko-code/phase0 && ./try.sh $ADDRESS"

cat <<'EOF'

Next, in the console:
  1. Enter the setup code above: you become the owner.
  2. Account: turn on two-step sign-in.
  3. Backups: download the recovery key and keep it away from this server.
  4. Keys & models: add an AI key. Projects: add one from GitHub.
To update later: su - code -c "cd ~/huko-code/phase0 && ./update.sh"
EOF
