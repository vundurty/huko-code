# Contributing

Thanks for helping. Issues with what went wrong (and on what server),
ideas, and pull requests are all welcome.

## Building and testing

- **Rust** (`crates/`): `cargo fmt`, `cargo clippy -- -D warnings` and `cargo test`.
- **Console** (`app/`, SvelteKit): `npm ci`, then `npm run check`.
- **The whole thing**: on a Linux VM or spare server with Docker,
  `cd phase0 && ./try.sh localhost` builds everything and runs the safety
  checks; they must all pass. The end-to-end tests in `phase0/redteam/`
  run against such a VM.

Every pull request runs these checks automatically (Rust, console and
script syntax); they must pass. Keep changes small and focused, and say in the pull request what you
tested. Changes to anything security-related (sign-in, folder rules,
containers, keys, backups) need a test that shows the protection holds.

## Releases

Servers take only releases signed with the release key (`release-signers`,
`phase0/take-release.sh`). The maintainer makes them with
`tools/release.sh 1.2.3`: it sets the version, waits for the checks on
GitHub to pass, then signs and pushes the tag. Changes on `main` reach
servers with the next release.

## Licence

huko {c}ode is under AGPL-3.0 with the terms in
[ADDITIONAL-TERMS.md](ADDITIONAL-TERMS.md). By sending a pull request you
agree it's shared under the same terms.
