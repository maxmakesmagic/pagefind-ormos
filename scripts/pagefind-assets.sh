#!/usr/bin/env bash
# The Git tag omits the browser files. Take only vendor/ from the matching release.
set -euo pipefail
cd "$(dirname "$0")/.."

version=1.6.0
sha256=5d9345b46c57402962ba0f02e8513d69ef24e14e068073d4d06f5bfdd8c437d0
archive="pagefind-$version.crate"
mkdir -p target
if [[ ! -f target/$archive ]]; then
    curl --fail --location --retry 3 --remove-on-error \
        "https://static.crates.io/crates/pagefind/$archive" -o "target/$archive"
fi
echo "$sha256  target/$archive" | sha256sum --check
tar -xzf "target/$archive" --strip-components=1 -C pagefind "pagefind-$version/vendor"
