#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

repo=fredjunior54/clipwire
target=x86_64-unknown-linux-gnu
version=$(awk '
  /^\[/ { package = ($0 ~ /^\[package\][[:space:]]*$/) }
  package && /^version[[:space:]]*=/ { split($0, fields, "\""); print fields[2] }
' Cargo.toml)

fail() {
  printf 'Error: %s\n' "$*" >&2
  exit 1
}

[[ $# == 0 ]] || fail "Usage: ./deploy.sh"
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail 'Expected a numeric [package].version in Cargo.toml.'
tag="v$version"
asset="clipwire-${version}-linux-x86_64.tar.gz"
[[ $(uname -sm) == 'Linux x86_64' ]] || fail 'Run this script on Linux x86_64.'
[[ $(git remote get-url --push --all origin) == "git@github.com:$repo.git" ]] || fail 'Unexpected origin push destination.'

if ! commit=$(git rev-parse --verify --quiet "refs/tags/$tag^{commit}"); then
  fail "Local tag $tag is missing. Fetch the published tag first."
fi
refs=$(git ls-remote "git@github.com:$repo.git" "refs/tags/$tag" "refs/tags/$tag^{}")
remote_commit=$(awk -v ref="refs/tags/$tag" '$2 == ref { tag = $1 } $2 == ref "^{}" { peeled = $1 } END { print (peeled ? peeled : tag) }' <<<"$refs")
[[ $remote_commit == "$commit" ]] || fail "Tag $tag is missing on GitHub or does not match the local tag."

release=$(gh release view "$tag" --repo "$repo" --json tagName,isDraft,assets \
  --jq '.tagName + " " + (if .isDraft then "draft" else "published" end), (.assets[].name)') ||
  fail "Could not read the GitHub release for $tag."
[[ ${release%%$'\n'*} == "$tag published" ]] || fail "Publish the GitHub release for $tag before deploying."
if grep -Fxq -- "$asset" <<<"$release"; then
  printf '%s already contains %s. Nothing to do.\n' "$tag" "$asset"
  exit 0
fi

work=$(mktemp -d)
trap 'rm -r -- "$work"' EXIT
mkdir "$work/source"
git archive "$commit" | tar -x -C "$work/source"
cargo build --release --locked --target "$target" --target-dir "$work/target" \
  --manifest-path "$work/source/Cargo.toml"
bin="$work/target/$target/release/clipwire"
[[ $("$bin" --version) == "clipwire version $version" ]] || fail "The built executable does not match $tag."
mkdir -p "$work/package/licenses"
cp -- "$bin" "$work/source/LICENSE" "$work/source/clipwire.desktop" "$work/package/"
cp -- "$work/source/assets/icon.png" "$work/package/clipwire.png"
cp -- "$work/source/assets/fonts/"*.txt "$work/package/licenses/"
tar -czf "$work/$asset" -C "$work/package" clipwire clipwire.desktop clipwire.png LICENSE licenses

gh release upload "$tag" "$work/$asset" --repo "$repo"
printf 'Uploaded %s to https://github.com/%s/releases/tag/%s\n' "$asset" "$repo" "$tag"
