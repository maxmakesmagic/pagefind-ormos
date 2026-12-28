#!/usr/bin/env bash
# Build the Linux archive and exercise the exact binary that it contains.
set -euo pipefail
cd "$(dirname "$0")/.."
target=x86_64-unknown-linux-musl
features=(--locked --no-default-features --features extended)
export CFLAGS_x86_64_unknown_linux_musl='-march=x86-64 -mtune=generic'
scripts/pagefind-assets.sh
cargo build -p pagefind --bin pagefind-ormos --profile ormos --target "$target" "${features[@]}"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cp "target/$target/ormos/pagefind-ormos" LICENSE "$stage/"
binary=$stage/pagefind-ormos
elf=$(readelf --program-headers --dynamic "$binary")
if grep -Eq 'INTERP|NEEDED' <<<"$elf"; then
    echo 'The executable requires a dynamic loader or shared libraries.' >&2
    exit 1
fi
python3 scripts/test-ormos.py "$binary"

cargo metadata --format-version 1 --manifest-path pagefind/Cargo.toml \
    --filter-platform "$target" "${features[@]}" | python3 scripts/notices.py > "$stage/THIRD-PARTY.txt"
cp "${MUSL_COPYRIGHT:-/usr/share/doc/musl/copyright}" "$stage/MUSL.txt"
version=$("$binary" --version | cut -d' ' -f2)
archive="pagefind-ormos-$version-$target.tar.gz"
mkdir -p dist
cd dist
tar --mtime=@0 --owner=0 --group=0 --numeric-owner -C "$stage" \
    -czf "$archive" pagefind-ormos LICENSE THIRD-PARTY.txt MUSL.txt
sha256sum "$archive" | tee "$archive.sha256"
