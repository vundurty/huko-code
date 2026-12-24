# huko {c}ode

A self-hosted team coding tool: VS Code in the browser for developers, chat
for everyone (and for phones), folder rules so each person sees only what
they should, team AI keys with budgets, previews, and review and merge into
GitHub. Free, and it runs on your own server: your code and your AI keys
never leave it.

New, made by one person, and growing with the people who use it: issues,
ideas and pull requests are welcome ([CONTRIBUTING.md](CONTRIBUTING.md)).
Found a security hole? Please report it privately ([SECURITY.md](SECURITY.md)).

## Run it on your server

You need a Linux server of its own (Ubuntu 24.04 is what it's tested on)
with 4 GB of memory for a small team (2 workspaces open at once; 8 GB
for more), and ports 80 and 443 open. Don't put it on a server that runs
other things: Code runs your team's code in containers there.

```sh
curl -fsSL https://code.huko.in/install.sh | sudo bash -s -- code.example.com
```

Give the address Code should live at, e.g. `code.example.com`. Workspaces
then live at `ws.code.example.com` and previews at `preview.code.example.com`,
so point two DNS records at the server first: `code.example.com` and the
wildcard `*.code.example.com`. Nothing else on your domain is touched.
Workspaces and previews have names of their own on purpose: they run your
team's code, and a name of its own keeps that code away from the console's
sign-in. All previews share the one preview address, so there's nothing to
add per project. (The same script is at
`https://raw.githubusercontent.com/vundurty/huko-code/main/install.sh`;
code.huko.in only forwards there.) [install.sh](install.sh)
installs Docker and git, turns on automatic security updates, makes a `code`
user, gets Code and runs `phase0/try.sh`: the safety checks, then Code with
HTTPS. It prints a setup code: open Code, enter it, and you're the owner. Then, in the console:
turn on two-step sign-in (Account), download the recovery key (Backups),
add an AI key (Keys & models) and a project from GitHub.

Settings that should last go in `phase0/.env.try`, e.g. `MAX_WORKSPACES=2`,
`MAX_PREVIEWS=1`, `ALIASES="old-name.example.com"` (other names, e.g. an old address, that forward to
Code), `CODEX=1` (adds OpenAI's Codex to workspaces). If you change Code and run it
for others, set `SOURCE_URL` to where your version's source is: the About
page links to it, as the licence asks.

**Code's share of the server:** on a server that does other things too, the
owner can let Code use only part of it (Workspaces → Server → Code's share,
e.g. 8 GB of memory and 50 GB of disk on a 32 GB / 500 GB server). Memory
is a firm limit: every workspace, preview and check has a hard memory limit
of its own, and one only starts if Code's services plus everything open
still fits the share (with a share, it decides how many workspaces fit, not
`MAX_WORKSPACES`). Disk is counted (Code's Docker volumes and images, read
once a minute): when it reaches the share, nothing new starts until
something is deleted or the share is raised; what's already open keeps
going, so it can go a little over. Backups still run (they count towards
the share); Docker's build cache doesn't count.

**Updating:** `./update.sh` (Code stays at the address it remembers). It backs up
first and stops if that fails, takes the newest **signed release** only if
it follows on from yours, runs the checks and starts it; if anything fails
it says how to go back. Releases (tags like `v0.2.0`) are signed with the
project's release key; your server keeps the key list it was installed with
(`~/.config/huko-code/release-signers` of the `code` user), so a changed
repository can't hand it a version the project didn't sign.

**Backups:** one a day (at 00:00 UTC, or the time you set) and whenever you
ask (Backups in the console), kept on the server, encrypted. They open only with the **recovery key**: download
it once and keep it away from the server. **Copies off the server** (Backups →
Set up): any S3-compatible storage (Backblaze B2, Cloudflare R2, Hetzner Object
Storage, AWS S3…) gets each backup too, still encrypted, and keeps what the
server keeps. Give it a key that may add files but not delete them if your
storage allows, so someone who takes over the server can't wipe the copies
(then let the storage's own expiry rules clear old ones). Without copies,
download a backup now and then. To restore, on this server or a new one where
try.sh has run: `./restore.sh <backup file> <recovery-key.txt>` (a copy
downloaded from your storage works the same). To look inside a backup, or
take your data out without Code: `./unpack.sh <backup file> <recovery-key.txt>
out.tar.gz` gives the plain tar.gz (the SQLite database, the projects' git
repos and the deploy keys; it changes nothing in Code). Anyone with the
recovery key and a Rust toolchain can do the same away from the server with
`cargo run -p code-api -- unpack <backup> <key> out.tar.gz`.

**Locked out:** if the owner loses their phone and backup codes,
`docker compose -f compose.yaml -f try.yaml exec api code-api reset-two-step <username>`
in `phase0/`, on the server.

## What Code sends, and to whom

Nothing comes to us. Code has no telemetry, no usage reports and no "phone
home", and the huko project runs no server that receives anything from
yours. VS Code in the browser, Claude Code and opencode in workspaces have
their own telemetry turned off too.

Your server talks only to:

- **The AI providers you add a key for** (Anthropic, OpenAI, DeepSeek,
  Moonshot, Google, OpenRouter, or your own local model server), with your
  key or a member's own. Keys are encrypted on your server and only ever go
  to the provider they belong to. Each AI request carries what the agent is
  working on (that's how agents work), so pick providers you trust, or a
  local model.
- **GitHub:** your project repos (with the deploy key you add), and Code's
  own signed releases when you run `update.sh`.
- **npm's registry**, for packages, through Code's package proxy only.
- **OpenRouter's public price list**, once a day, so Spend can show dollars.
  No key and no data go with it.
- **Software downloads** while installing, updating or building: Docker,
  base images (Docker Hub, Google's gcr.io), Debian/Ubuntu packages, Rust
  crates and npm packages for building Code, code-server and the Claude Code
  extension. Software comes in; nothing of yours goes out.
- **Your backup storage**, only if you set up copies off the server, and
  only encrypted backups.

Workspaces, chats, previews and checks have **no internet at all**: they can
reach only the AI proxy (which forwards only to the providers you added; the
keys themselves never enter a workspace) and the package proxy. So beyond
those AI requests, neither your team's code nor an agent in a workspace can
send anything anywhere.

The full list, with the reason for each address, is
[tools/outside-addresses.txt](tools/outside-addresses.txt). GitHub's checks
run [tools/check-outside.sh](tools/check-outside.sh) on every change and
fail if the code names an address that isn't on it, so a new one can't slip
in unseen. You can also read [install.sh](install.sh) before running it:
`curl -fsSL https://code.huko.in/install.sh -o install.sh`, read it, then
`sudo bash install.sh code.example.com`. (code.huko.in only forwards to this
repo's copy on GitHub; like any website, it sees the visit, nothing more.)

## Licence

huko {c}ode is made by **Sudeep Vundurty**. huko {c}ode is a brand of
**Shepherd Games, India**. What you may do with the name and the {c} tile:
[code.huko.in/names](https://code.huko.in/names).

Copyright (C) 2026 Sudeep Vundurty.

huko {c}ode is free software: you can redistribute it and/or modify it under
the terms of the GNU Affero General Public License, version 3, as published
by the Free Software Foundation. See [LICENSE](LICENSE).

It is distributed in the hope that it will be useful, but WITHOUT ANY
WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR
A PARTICULAR PURPOSE. See the GNU Affero General Public License for more
details.

If you run a changed version for other people over a network, the licence
asks you to offer them its source (section 13).

Two additional terms apply, as section 7 of the licence allows. They are in
[ADDITIONAL-TERMS.md](ADDITIONAL-TERMS.md): keep the author credit, and don't
use the huko or Shepherd Games names for your own version.
