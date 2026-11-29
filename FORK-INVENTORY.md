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
| P0a-identity | macOS code identity (identifier, team, shown name) in one file, `distribution/macos-identity`; explicit designated requirement on signed builds. Our values `dev.herdr.max.core`, CW56R63WQF, "Herdr Max Core". launchd job labels keep upstream's `dev.herdr.core.` prefix | `distribution/macos-identity`, `distribution/macos-Info.plist`, `distribution/install.sh`, `build.rs`, `platform/macos_bundle.rs`, `scripts/mac-bundle`, `scripts/mac-sign`, `tests/macos.rs`, `tests/macos_distribution.rs`, `docs/security.md`, `distribution/macos-signing.md` | fork-only (the constants file is an upstream candidate with upstream's values) | - | - | [#341](https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/341) | - |
| P0b-releases | Default release list at `https://raw.githubusercontent.com/colangelo/herdr-core/releases` (`releases::DEFAULT_BASE`), named in the error hint and `hc update --from` help; feature `max.fork` advertised | `src/releases.rs`, `src/platform/mod.rs`, `src/api.rs`, `src/cli.rs`, `distribution/install.sh`, `distribution/install.ps1`, `scripts/manifest`, `docs/commands.md`, `docs/security.md` | fork-only | - | - | [#341](https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/341) | warn when the core lacks `max.fork` (later) |
| P0c-icon | App icon from herdr's logo: `AppIcon.icns` in `Contents/Resources`, `CFBundleIconFile`, remade by `scripts/mac-icon` | `distribution/macos/logo.svg`, `distribution/macos/AppIcon.icns`, `distribution/macos-Info.plist`, `scripts/mac-bundle`, `scripts/mac-icon`, `tests/macos_distribution.rs` | candidate | - | - | [#341](https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/341) | - |
| P0d-release | Upstream's release workflow runs only on herdrdev/herdr-core; CI also runs on `main`; `just release` builds, signs (keychain Apple Development identity, `HC_SIGN_IDENTITY` in `mac-sign`), checks (V4) and packages on the build Mac, and with `--publish` uploads to GitHub Releases and moves the `releases` branch; `scripts/manifest` takes `ARCHIVES_URL` | `.github/workflows/release.yml`, `.github/workflows/ci.yml`, `justfile`, `scripts/release-fork.sh`, `scripts/mac-sign`, `scripts/manifest`, `tests/macos_distribution.rs`, `tests/distribution.rs` | fork-only | - | - | [#341](https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/341) | - |
| P0e-frozen-wire | The frozen-wire test: generation 1, holder protocol 1, and every method, param and result of the upstream base's schema (`schema/upstream-base.openrpc.json`, from `base/v0.1.22`) kept | `schema/upstream-base.openrpc.json`, `tests/compat.rs` | fork-only | - | - | [#341](https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/341) | - |
