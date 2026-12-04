# herdr-core fork: local rules

This checkout is the herdr-max fork of `herdrdev/herdr-core`. `AGENTS.md` is upstream's and
stays unchanged; these rules add to it. The plan is the OpenSpec change `fork-herdr-core` in
herdr-max (`openspec/changes/fork-herdr-core/`), tracked by
https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/334.

## Repos and branches

- Remotes: `internal` = Gitea `AC-forks/herdr-core` (push first), `origin` = GitHub
  `colangelo/herdr-core` (CI, releases), `upstream` = `herdrdev/herdr-core` (fetch only, push
  URL `no_push`).
- `upstream` mirrors an upstream commit and moves only by fast-forward.
- `main` is an upstream release tag plus the patch stack, one commit per concern, in the order of
  `FORK-INVENTORY.md`. Only the sync job rewrites it, only with `--force-with-lease`, only after
  the old head is kept by a `stack/<version>` tag. Never build on `main` except through a tag.
- Tags: `base/<upstream-tag>`, `stack/<our-version>`, `v<our-version>`.
- Patch branches `patch/<id>-<slug>` are cut from `upstream`, so an upstream PR holds one commit.

## Patch policy

- Thin: the smallest change for the behaviour, in core's style (`AGENTS.md`). No refactor rides
  along.
- One patch per concern, one commit on `main`, with these trailers:

  ```text
  Fork-Patch: P<n>-<slug>
  Upstream: candidate | fork-only | <PR URL>
  ```

  and a body line `refs <full Gitea issue URL>`. A bare `#N` means GitHub here.
- Base patches (P0) are fork-only and stay at the bottom of the stack.
- A candidate patch gets an upstream PR only with ac's go. Upstream's `AGENTS.md`: lowercase
  conventional commits, no AI co-author lines. Same here: no `Co-Authored-By` or other AI trailers.
- Every patch has a row in `FORK-INVENTORY.md`, added in the patch's own commit. The sync job
  updates the rows.
- Wire generation 1 and holder protocol 1 stay frozen. New params, result fields and holder
  payload fields are optional; new features are named `max.<name>`. The frozen-wire test
  (`the_fork_keeps_the_upstream_base_api` in `crates/herdr-core/tests/compat.rs`) compares our
  schema with the upstream base's (`schema/upstream-base.openrpc.json`, refreshed from each new base tag).
- Ceiling: past 8 patches, or a weekly sync over 2 hours three weeks in a row, the fork is reviewed
  with ac.

## Never

- Never run upstream's installer (`releases.herdr.dev/core/install.sh`) or `hc update` against
  releases.herdr.dev on a fork Mac: it swaps our bundle back to upstream's identity.
- Never run a bare `hc`: it starts the default core. Every command, test and smoke sets
  `HC_SESSION` to a scratch name and uses scratch XDG paths under `/var/tmp`.
- Never restart, install over or touch ac's real cores (`default`, `herdr`) outside the planned
  switch (Gitea issues #345, #346).
- Never publish a release without ac's go.

## Building on m4m

- Heavy cargo only through the Mac's heavy-job queue:
  `m4m-heavy --repo herdr-core -- env ZIG=/opt/homebrew/opt/zig@0.16/bin/zig <cmd>` (m4m-heavy sets the thread budget per slot)
  (`--read-only` for lint, docs and dry runs: no slot).
- One target dir: `target` is a symlink to `target.noindex` (Syncthing and Spotlight skip
  `*.noindex`). After a big build run `~/.local/state/herdr-land/trim-target.sh` on it.
- `just release` builds, bundles and signs on m4m with the keychain's Apple Development identity
  (team CW56R63WQF), and takes an m4m-heavy slot itself: never wrap it in `m4m-heavy`. Never on GitHub
  macOS runners. `just release --publish` uploads; only with ac's go.
- Bare `just` lists the recipes (`[default] list`, at the end of the justfile).
