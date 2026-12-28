# Index Ormos pages with Pagefind

## Install the binary in CI

The executable runs on Linux x86-64 without Node.js, Rust or shared libraries. It uses Pagefind 1.6.0 for the search index and browser assets. The executable has its own version.

Pin the [release](https://github.com/maxmakesmagic/pagefind-ormos/releases/tag/ormos-v0.1.0) and its archive checksum in the job that builds the site.

```yaml
env:
  PAGEFIND_ORMOS_VERSION: '0.1.0'
  PAGEFIND_ORMOS_SHA256: 78642228edf6e67290d3970d3c5f3c117e4b2a9fb77ace70c7cc0702e56a66b3
```

Run these commands on the runner before the site build.

```sh
set -eu
version=${PAGEFIND_ORMOS_VERSION:?}
archive="pagefind-ormos-$version-x86_64-unknown-linux-musl.tar.gz"
url="https://github.com/maxmakesmagic/pagefind-ormos/releases/download/ormos-v$version"
curl -fsSL --retry 3 "$url/$archive" -o "$archive"
echo "${PAGEFIND_ORMOS_SHA256:?}  $archive" | sha256sum --check
tar -xzf "$archive" pagefind-ormos
./pagefind-ormos --version
```

## Build one full-text shard

A shard is an independent search index. Ormos uses `data/search-plan.json` to decide which pages belong to each shard. Its [search builder](https://github.com/maxmakesmagic/ormos/blob/98268f23dfcb3fd96cca07788c81e581fa6800cb/src/ormos/search.py#L61-L100) skips excluded documents and supplies the remaining paths and filters in plan order. Use the existing Ormos drivers for titles and media transcripts.

For example, if the rendered file is `site/en/story/index.html`, save this array as `pages.json`.

```json
[{"source_path":"en/story/index.html","filters":{"author":["editor"],"year":["2003"]}}]
```

```sh
./pagefind-ormos build site output < pages.json
```

The command inserts filter metadata before the first `</head>`, as Ormos does. It parses the files in parallel and builds the index once in input order. Set `RAYON_NUM_THREADS` to limit parallel work when several shards run at once.

Use a new or empty output directory. The command fails if the input is empty, two pages have the same URL, or Pagefind indexes fewer pages than the input contains.

## Cache full-text shards in GitHub Actions

The [Ormos site workflow](https://github.com/maxmakesmagic/ormos/blob/98268f23dfcb3fd96cca07788c81e581fa6800cb/.github/actions/build-site/action.yml#L47-L69) already caches one ZIP file per finished shard. Ormos still uses the Node.js driver. When you switch to this binary, keep the restore and save steps in Ormos. Use these inputs for `actions/cache/restore`.

```yaml
with:
  path: ${{ runner.temp }}/pagefind-cache
  key: pagefind-ormos-${{ env.PAGEFIND_ORMOS_VERSION }}-${{ env.PAGEFIND_ORMOS_SHA256 }}-${{ github.sha }}
  restore-keys: pagefind-ormos-${{ env.PAGEFIND_ORMOS_VERSION }}-${{ env.PAGEFIND_ORMOS_SHA256 }}-
```

1. Before the build, restore the cache for this commit. On a new commit, the [key prefix](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#cache-key-matching) lets Actions restore the most recent compatible cache from `main`. A pull request can reuse it too.
2. Pass `--pagefind-cache "$RUNNER_TEMP/pagefind-cache"` to `ormos-build`. After rendering, Ormos compares each shard's ordered paths, filters, HTML bytes and index settings with the saved inputs. Include the pinned version and checksum in this comparison too. If they match, extract the ZIP and skip Pagefind. If the ZIP is missing, invalid or out of date, rebuild just that shard.
3. After a successful site build on a push to `main`, use `actions/cache/save` with the same path and `steps.pagefind-cache.outputs.cache-primary-key`. Skip the save on an exact cache hit. Pull requests only restore the cache.

A new commit can reuse every shard. A template edit can change the rendered HTML of many pages even if the Markdown stays the same. Look for messages like `Reused Pagefind shard part-017` in the build log to see which shards Ormos skipped.

### Reuse parsed pages inside a changed shard

The optional page cache saves HTML parsing work. The caller manages these records. The current Ormos workflow saves only finished shards.

```sh
./pagefind-ormos parse site < pages.json > records.json
./pagefind-ormos write restored < records.json
```

Without a site directory, `parse` reads an array of `[relative_path, html]` pairs. Include any filter metadata in that HTML.

Each output record contains a schema identifier and the complete Pagefind `FossickedData` for one page. This includes word positions, ranking weights, metadata, filters, sort keys and anchors. A browser fragment alone lacks the weights.

If you want to try this in Actions, store the records in the same cache directory, outside the shard ZIPs. Key each record by the release checksum, source path, rendered HTML and filters. Use only trusted records. If the schema changes, discard the old records.

For example, if one page changes in a 10,000-page shard, send just that page to `parse`. Combine the result with the 9,999 saved records in the current plan order. Omit deleted or excluded pages. Pass the complete array to `write` once. Pagefind assigns page numbers and rebuilds the index for the whole shard.

Use `build` if you only cache finished shards. It skips the intermediate JSON and produces no reusable page records.

### How much time does the cache save?

Ormos already skips Pagefind when all the inputs match. In three Ormos runs that reused all 35 shards, the full-text step took [39 seconds](https://github.com/maxmakesmagic/ormos/actions/runs/52309574039/job/161776772442), [80 seconds](https://github.com/maxmakesmagic/ormos/actions/runs/52304327228/job/161759118267) and [84 seconds](https://github.com/maxmakesmagic/ormos/actions/runs/52293470333/job/161722791882). Actions took another 11 to 20 seconds to restore the cache. Switching drivers alone saves little time in this case.

In a local test of `part-017` (10,000 pages, 535 MB of HTML), restoring the finished shard took about 2 seconds. That was about 19 times as fast as a rebuild. These times use version 0.1.0 with two Rayon threads and two Tokio workers. They exclude rendering and network transfers.

| Work on one shard | Elapsed time |
| --- | ---: |
| Run `build` on all 10,000 pages | 39.5 s |
| Hash the inputs, read 9,999 saved records, parse one edit and run `write` | 32.1 s |
| Hash the inputs and extract the unchanged ZIP (three runs) | 1.7 to 2.2 s |

Start with finished shards. The page records added 708 MiB of uncompressed JSON for this shard. Compare the cost of transferring them with the 7 seconds saved on one edit before you cache them in CI.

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

For a new release, change `VERSION` in `pagefind/src/bin/pagefind-ormos.rs`. If the parser or record format changes, update `SCHEMA` in `pagefind/src/ormos.rs`. Open a pull request against `ormos`.

The `linux` job builds and tests the archive with read-only repository permissions. Registry publication is disabled. The required `Success` job runs after `linux` and passes only if `linux` succeeds.

After the pull request merges, check out the merged commit on `ormos`. Use the successful workflow run for the push to that branch. Create a signed tag and publish the archive with the maintainer's GitHub CLI credentials. Set `version` to the new version and `run` to the workflow run ID.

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
