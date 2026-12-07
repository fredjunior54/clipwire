#!/usr/bin/env bash
set -euo pipefail

if (( $# == 0 )); then
  sync=false
elif [[ $# == 1 && $1 == --sync ]]; then
  sync=true
else
  printf 'Usage: %s [--sync]\n' "${0##*/}" >&2
  exit 2
fi

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

manifest_version() {
  awk -v replacement="$1" '
    /^[[:space:]]*\[/ { package = ($0 ~ /^[[:space:]]*\[package\][[:space:]]*$/) }
    package && /^[[:space:]]*version[[:space:]]*=/ {
      if ($0 !~ /^[[:space:]]*version[[:space:]]*=[[:space:]]*"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"[[:space:]]*$/) exit 1
      count++
      if (replacement == "") { split($0, fields, "\""); print fields[2] }
      else { sub(/"[0-9.]+"/, "\"" replacement "\"") }
    }
    replacement != "" { print }
    END { if (count != 1) exit 1 }
  ' Cargo.toml
}

if ! version=$(manifest_version ''); then
  printf 'Expected one numeric [package].version in Cargo.toml.\n' >&2
  exit 1
fi

if [[ $sync == false ]]; then
  patch=${version##*.}
  version="${version%.*}.$((patch + 1))"
fi

tmp_dir=$(mktemp -d .version-bump.XXXXXXXX)
trap 'rm -r -- "$tmp_dir"' EXIT

if [[ $sync == false ]]; then
  manifest_version "$version" > "$tmp_dir/Cargo.toml"
fi

if ! awk -v version="$version" '
  /^<p align="center"><strong>V[0-9]+\.[0-9]+\.[0-9]+<\/strong><\/p>$/ {
    sub(/V[0-9.]+/, "V" version)
    header++
  }
  /^clipwire version [0-9]+\.[0-9]+\.[0-9]+$/ {
    $0 = "clipwire version " version
    example++
  }
  { print }
  END { if (header != 1 || example != 1) exit 1 }
' README.md > "$tmp_dir/README.md"; then
  printf 'Expected one version header and one CLI version example in README.md.\n' >&2
  exit 1
fi

if [[ $sync == false ]]; then
  mv -- "$tmp_dir/Cargo.toml" Cargo.toml
fi
mv -- "$tmp_dir/README.md" README.md
printf '%s\n' "$version"
