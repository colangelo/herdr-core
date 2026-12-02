#!/bin/bash
# The herdr-max fork's release, built and signed on the build Mac (never on
# GitHub's macOS runners): build, bundle, sign with the keychain's Apple
# Development identity, check the signature against distribution/macos-identity,
# package and write the manifest into $out. With --publish it also uploads the
# archive to GitHub Releases on colangelo/herdr-core, tags stack/<v> and v<v>,
# and updates the releases branch (core/latest.json last).
#
#   scripts/release-fork.sh            # build, sign, check: nothing leaves the Mac
#   scripts/release-fork.sh --publish  # and publish (needs ac's go)
#
# HC_SIGN_IDENTITY picks the identity (default: the keychain's first Apple
# Development one). HC_BUILD_LOCK (default /tmp/m4m-heavy.lock) serializes the
# cargo build with the Mac's other heavy jobs; set it empty to skip.
set -euo pipefail

publish=0
case "${1:-}" in
  "") ;;
  --publish) publish=1 ;;
  *) echo "usage: scripts/release-fork.sh [--publish]" >&2; exit 2 ;;
esac
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
. distribution/macos-identity
repo=colangelo/herdr-core
die() { echo "release: $*" >&2; exit 1; }
step() { printf '\n== %s\n' "$*"; }

[[ $(uname -s) = Darwin && $(uname -m) = arm64 ]] || die "build on an Apple silicon Mac"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' crates/herdr-core/Cargo.toml | head -1)
[[ -n $version ]] || die "no version in crates/herdr-core/Cargo.toml"
target_dir=${CARGO_TARGET_DIR:-$root/target}
out=$target_dir/fork-release/$version
target=macos-aarch64

step "1/5 identity and certificate"
identity=${HC_SIGN_IDENTITY:-$(security find-identity -v -p codesigning |
  sed -n 's/.*"\(Apple Development: .*\)"$/\1/p' | head -1)}
[[ -n $identity ]] || die "no Apple Development identity in the keychain; set HC_SIGN_IDENTITY"
echo "identity: $identity"
end=$(security find-certificate -c "$identity" -p | openssl x509 -noout -enddate | sed 's/^notAfter=//')
end_s=$(date -j -f '%b %e %T %Y %Z' "$end" +%s)
days=$(((end_s - $(date +%s)) / 86400))
echo "certificate expires $end ($days days)"
((days > 0)) || die "the signing certificate has expired"
((days > 30)) || echo "WARNING: the signing certificate expires in $days days; renew it (same team keeps grants)"

step "2/5 build hc $version"
# libghostty-vt needs zig 0.16 exactly; Homebrew's keg-only zig@0.16 when present.
zig=${ZIG:-}
[[ -n $zig || ! -x /opt/homebrew/opt/zig@0.16/bin/zig ]] || zig=/opt/homebrew/opt/zig@0.16/bin/zig
build=(env CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}" ${zig:+ZIG="$zig"} cargo build --release --locked -p herdr-core)
if [[ -n ${HC_BUILD_LOCK-/tmp/m4m-heavy.lock} ]] && command -v lockf >/dev/null; then
  build=(lockf -k "${HC_BUILD_LOCK-/tmp/m4m-heavy.lock}" nice -n 15 "${build[@]}")
fi
"${build[@]}"
bin=$target_dir/release/herdr-core
[[ $("$bin" --version) = "hc $version" ]] || die "the binary says '$("$bin" --version)', expected 'hc $version'"

step "3/5 bundle and sign"
rm -rf "$out"
mkdir -p "$out/stage"
app="$out/stage/Herdr Core.app"
cp "$bin" "$out/stage/herdr-core"
sh scripts/mac-bundle "$bin" "$app"
HC_SIGN_IDENTITY=$identity bash scripts/mac-sign "$app"
HC_SIGN_IDENTITY=$identity bash scripts/mac-sign "$out/stage/herdr-core"

step "4/5 check the signature (V4)"
requirement="=identifier \"$HC_MACOS_IDENTIFIER\" and anchor apple generic and certificate leaf[subject.OU] = \"$HC_MACOS_TEAM\""
for path in "$app" "$out/stage/herdr-core"; do
  codesign --verify --strict -R "$requirement" "$path" || die "$path does not meet $requirement"
  details=$(codesign -dv "$path" 2>&1)
  grep -qx "Identifier=$HC_MACOS_IDENTIFIER" <<<"$details" || die "$path: wrong identifier"
  grep -qx "TeamIdentifier=$HC_MACOS_TEAM" <<<"$details" || die "$path: wrong team"
  # codesign prints the team unquoted: certificate leaf[subject.OU] = CW56R63WQF
  codesign -d -r- "$path" 2>&1 | grep -qE "^designated => .*certificate leaf\[subject\.OU\] = \"?$HC_MACOS_TEAM\"?\$" ||
    die "$path: the designated requirement does not name the team"
done
[[ $("$app/Contents/MacOS/herdr-core" --version) = "hc $version" ]] || die "the bundle does not run"
[[ -f "$app/Contents/Resources/AppIcon.icns" && -f "$app/Contents/Resources/Assets.car" ]] || die "the bundle has no icon"

step "5/5 package and manifest"
archive="$out/herdr-core-$target.tar.gz"
sh scripts/package "$app" "$archive"
RELEASES_URL="https://raw.githubusercontent.com/$repo/releases" \
  ARCHIVES_URL="https://github.com/$repo/releases/download/v$version" \
  NOTES="herdr-core $version (herdr-max fork)" \
  python3 scripts/manifest "$out" >"$out/manifest.json"
rm -rf "$out/stage"
echo "built: $archive"
echo "manifest: $out/manifest.json"

if ((publish == 0)); then
  echo
  echo "Nothing was published. With ac's go: just release --publish"
  exit 0
fi

step "publish v$version"
[[ -z $(git status --porcelain) ]] || die "the working tree must be clean"
awk -v v="$version" 'index($0, "## [" v "] - ") == 1 { found = 1 } END { exit !found }' CHANGELOG.md ||
  die "write the release notes in CHANGELOG.md under ## [$version] - YYYY-MM-DD first"
! git rev-parse -q --verify "refs/tags/v$version" >/dev/null || die "v$version already exists"
head=$(git rev-parse HEAD)
git tag -a "stack/$version" -m "herdr-core fork stack $version" "$head"
git tag -a "v$version" -m "herdr-core $version (herdr-max fork)" "$head"
git push internal "stack/$version" "v$version"
git push origin "stack/$version" "v$version"
command gh release create "v$version" -R "$repo" --verify-tag --title "herdr-core $version" \
  --notes "herdr-max fork of herdr-core. Base and patches: FORK-INVENTORY.md at stack/$version." "$archive"
# The lists last, so nobody sees a version whose archive is not up yet.
pages=$(mktemp -d "${TMPDIR:-/var/tmp}/hc-releases.XXXXXX")
trap 'git worktree remove --force "$pages" 2>/dev/null || true; rm -rf "$pages"' EXIT
git fetch origin releases 2>/dev/null || true
if git rev-parse -q --verify origin/releases >/dev/null; then
  git worktree add --detach "$pages" origin/releases
else
  git worktree add --detach "$pages" "$head" && git -C "$pages" checkout --orphan releases-new && git -C "$pages" rm -rqf .
fi
mkdir -p "$pages/core/$version"
cp "$out/manifest.json" "$pages/core/$version/manifest.json"
cp distribution/install.sh "$pages/core/install.sh"
cp "$out/manifest.json" "$pages/core/latest.json"
git -C "$pages" add -A core
git -C "$pages" commit -q -m "release: herdr-core $version"
git -C "$pages" push internal HEAD:refs/heads/releases
git -C "$pages" push origin HEAD:refs/heads/releases
echo "published v$version"
