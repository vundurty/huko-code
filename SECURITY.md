# Security

huko {c}ode holds a team's source code and AI keys, so security reports
come first.

## Reporting a hole

Please **don't open a public issue**. Report it privately on GitHub:
the repository's **Security** tab → **Report a vulnerability**. Say what
you found, how to reproduce it and what it lets someone do. You'll get an
answer within a few days, and credit in the fix if you'd like it.

Please test only on your own install, never on someone else's server.

## What's in scope

Anything that lets someone get past what Code promises, for example:

- reading files their folder rules hide, or getting code out as a chat-only member
- getting an AI key, the recovery key or another person's sign-in
- leaving a workspace or preview container, or reaching the internet or the
  server from one beyond what's allowed
- acting as another person, or doing owner things without being the owner
- opening or changing a backup without the recovery key

A chat-only member's limits are strong but not airtight: a
determined person who can ask an AI about the code may learn something
about it. Ways to get the code itself out are in scope.

## Versions

Only the newest version gets fixes. `./update.sh` takes you to it.
