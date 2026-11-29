# Fork inventory

The herdr-max fork of `herdrdev/herdr-core`: every commit in `base/<tag>..main` is one row here, in
stack order. Rules: `AGENTS.local.md`. Plan: herdr-max `openspec/changes/fork-herdr-core/`, issue
https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/334.

Base: upstream `v0.1.22` (tag `base/v0.1.22`).

Status values: `carried` (in the stack, no upstream PR), `upstream-pr` (PR open), `superseded`
(upstream took it; dropped at the next sync, with the upstream commit), `divergent` (upstream
refused; reason given), `fork-only` (never proposed upstream).

| Id | Concern | Files | Status | Upstream issue | Upstream PR | Gitea issue | herdr-max feature |
|---|---|---|---|---|---|---|---|
| P0-fork-rules | Fork rules and this inventory | `AGENTS.local.md`, `FORK-INVENTORY.md` | fork-only | - | - | [#341](https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/341) | - |
