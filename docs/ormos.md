# Index Ormos pages with Pagefind

## Install the binary in CI

The executable runs on Linux x86-64 without Node.js, Rust or shared libraries. It uses Pagefind 1.6.0 for the search index and browser assets. The executable has its own version.

Copy the archive's SHA-256 value from the [release](https://github.com/maxmakesmagic/pagefind-ormos/releases/tag/ormos-v0.1.0) into `PAGEFIND_ORMOS_SHA256` in your CI workflow. Pin this value alongside the version. Include both in the Ormos shard cache key.

```sh
set -eu
version=0.1.0
archive="pagefind-ormos-$version-x86_64-unknown-linux-musl.tar.gz"
url="https://github.com/maxmakesmagic/pagefind-ormos/releases/download/ormos-v$version"
curl -fsSL --retry 3 "$url/$archive" -o "$archive"
echo "${PAGEFIND_ORMOS_SHA256:?}  $archive" | sha256sum --check
tar -xzf "$archive" pagefind-ormos
./pagefind-ormos --version
```

## Build one full-text shard

Use the HTML records from `src/ormos/search.py`. Keep the order in `data/search-plan.json` and omit excluded documents. Use the existing Ormos drivers for titles and media transcripts.

For example, if the rendered file is `site/en/story/index.html`, save this array as `pages.json`.

```json
[{"source_path":"en/story/index.html","filters":{"author":["editor"],"year":["2003"]}}]
```

```sh
./pagefind-ormos build site output < pages.json
```

The command inserts filter metadata before the first `</head>`, as Ormos does. It parses the files in parallel and builds the index once in input order. Set `RAYON_NUM_THREADS` to limit parallel work when several shards run at once.

Use a new or empty output directory. The command fails if the input is empty, two pages have the same URL, or Pagefind indexes fewer pages than the input contains.

## Reuse parsed pages

```sh
./pagefind-ormos parse site < pages.json > records.json
./pagefind-ormos write restored < records.json
```

Without a site directory, `parse` reads an array of `[relative_path, html]` pairs. Include any filter metadata in that HTML.

Each element of the output array contains a schema identifier and the complete Pagefind `FossickedData` for one page. The record includes word positions, ranking weights, metadata, filters, sort keys and anchors. A browser fragment alone lacks the weights.

For a cache key, include the binary checksum, source path, HTML and filters. Use only records from a trusted cache. If a page changes, parse that page again. Give `write` the complete array in the new search plan order, with deleted pages removed. Pagefind assigns page numbers at this point. If the schema changes, discard the old records.

For a full rebuild, use `build` to keep the pages in memory and skip the intermediate JSON file.

## Build a release

The `ormos` branch starts at the upstream `v1.6.0` tag. The Rust package version stays at `1.6.0` because Pagefind embeds it in asset names and the index. The asset script downloads the matching upstream package, compares its SHA-256 digest with the pinned value and extracts only the browser files.

On Ubuntu with Rust, Python 3, curl and the usual C build tools, run these commands from the repository root.

```sh
sudo apt-get install musl-tools musl-dev
rustup target add x86_64-unknown-linux-musl
scripts/package-ormos.sh
cargo test --locked -p pagefind --no-default-features --features extended
```

The package script rejects a binary that needs a dynamic loader or shared libraries. It tests the executable with an empty `PATH` and puts the archive and checksum in `dist/`. For Rust development alone, run `scripts/pagefind-assets.sh` once before using Cargo.

For a new release, change `VERSION` in `pagefind/src/bin/pagefind-ormos.rs`. If the parser or record format changes, update `SCHEMA` in `pagefind/src/ormos.rs`. Push the commit to `ormos`. GitHub Actions builds and tests the archive with read-only repository permissions. Registry publication is disabled.

Use the successful workflow run for that commit. Create a signed tag and publish the archive with the maintainer's GitHub CLI credentials. Set `version` to the new version and `run` to the workflow run ID.

```sh
set -eu
repo=maxmakesmagic/pagefind-ormos
tag="ormos-v${version:?}"
archive="pagefind-ormos-$version-x86_64-unknown-linux-musl.tar.gz"
test "$(gh api user --jq .login)" = maxmakesmagic
test "$(gh run view "${run:?}" -R "$repo" --json headSha,conclusion --jq '.headSha + " " + .conclusion')" = "$(git rev-parse HEAD) success"
artifacts=$(mktemp -d)
gh run download "$run" -R "$repo" -n pagefind-ormos-linux-x86_64 -D "$artifacts"
(cd "$artifacts" && sha256sum -c "$archive.sha256")
git tag -s "$tag" -m "Pagefind for Ormos $version"
git push origin "refs/tags/$tag"
gh release create "$tag" -R "$repo" --verify-tag --title "Pagefind for Ormos $version" \
  --notes "Static Linux x86-64 build for Ormos." "$artifacts/$archive" "$artifacts/$archive.sha256"
```
