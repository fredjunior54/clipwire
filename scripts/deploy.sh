#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

repo=fredjunior54/clipwire
remote="git@github.com:$repo.git"
target=x86_64-unknown-linux-gnu

manifest_version() {
  awk '
    /^\[/ { package = ($0 ~ /^\[package\][[:space:]]*$/) }
    package && /^version[[:space:]]*=/ { split($0, fields, "\""); print fields[2] }
  ' "$@"
}

fail() {
  printf 'Error: %s\n' "$*" >&2
  exit 1
}

[[ $# == 0 ]] || fail "Usage: ./scripts/deploy.sh"
version=$(manifest_version Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail 'Expected a numeric [package].version in Cargo.toml.'
tag="v$version"
asset="clipwire-${version}-linux-x86_64.tar.gz"
[[ $(uname -sm) == 'Linux x86_64' ]] || fail 'Run this script on Linux x86_64.'
[[ $(git remote get-url --push --all origin) == "$remote" ]] || fail 'Unexpected origin push destination.'

tag_ref="refs/tags/$tag"
remote_tag_commit() {
  git ls-remote "$remote" "$tag_ref" "$tag_ref^{}" |
    awk -v ref="$tag_ref" '$2 == ref { tag = $1 } $2 == ref "^{}" { peeled = $1 } END { print (peeled ? peeled : tag) }'
}

remote_commit=$(remote_tag_commit)
if [[ -n $remote_commit ]]; then
  if ! git show-ref --verify --quiet "$tag_ref"; then
    git fetch --no-tags "$remote" "$tag_ref:$tag_ref"
  fi
else
  main=$(git ls-remote --refs "$remote" refs/heads/main | awk '{ print $1 }')
  [[ -n $main && $(git rev-parse HEAD) == "$main" ]] || fail "Check out the published main commit before creating $tag."
  [[ $(git show HEAD:Cargo.toml | manifest_version) == "$version" ]] || fail "Version $version is not in the published main commit."
  if ! git show-ref --verify --quiet "$tag_ref"; then
    git tag -a "$tag" "$main" -m "$tag"
  fi
  [[ $(git rev-parse --verify "$tag_ref^{commit}") == "$main" ]] || fail "Local tag $tag does not point to the published main commit."
  git push origin "$tag_ref"
  remote_commit=$(remote_tag_commit)
fi
commit=$(git rev-parse --verify "$tag_ref^{commit}")
[[ $remote_commit == "$commit" ]] || fail "Tag $tag is missing on GitHub or does not match the local tag."
[[ $(git show "$commit:Cargo.toml" | manifest_version) == "$version" ]] || fail "Tag $tag does not contain version $version."

release=$(gh release view "$tag" --repo "$repo" --json tagName,isDraft,assets \
  --jq '.tagName + " " + (if .isDraft then "draft" else "published" end), (.assets[].name)') ||
  fail "Could not read the GitHub release for $tag. Publish the release before uploading a binary."
[[ ${release%%$'\n'*} == "$tag published" ]] || fail "Publish the GitHub release for $tag before deploying."
if grep -Fxq -- "$asset" <<<"$release"; then
  printf '%s already contains %s. Nothing to do.\n' "$tag" "$asset"
  exit 0
fi

work=$(mktemp -d)
trap 'rm -r -- "$work"' EXIT
mkdir "$work/source"
git archive "$commit" | tar -x -C "$work/source"
command -v docker >/dev/null || fail 'Install Docker to build and verify the Debian 12 binary.'
docker run --rm --platform linux/amd64 --user "$(id -u):$(id -g)" \
  --env CARGO_HOME=/work/cargo --volume "$work:/work" --workdir /work/source \
  rust:1-bookworm bash -euc '
    test "$(getconf GNU_LIBC_VERSION)" = "glibc 2.36"
    cargo build --release --locked --target "$1" --target-dir /work/target
    test "$("/work/target/$1/release/clipwire" --version)" = "clipwire version $2"
  ' bash "$target" "$version"
bin="$work/target/$target/release/clipwire"
mkdir -p "$work/package/licenses"
cp -- "$bin" "$work/source/LICENSE" "$work/source/clipwire.desktop" "$work/package/"
cp -- "$work/source/assets/icon.png" "$work/package/clipwire.png"
cp -- "$work/source/assets/fonts/"*.txt "$work/package/licenses/"
tar -czf "$work/$asset" -C "$work/package" clipwire clipwire.desktop clipwire.png LICENSE licenses

gh release upload "$tag" "$work/$asset" --repo "$repo"
printf 'Uploaded %s to https://github.com/%s/releases/tag/%s\n' "$asset" "$repo" "$tag"
