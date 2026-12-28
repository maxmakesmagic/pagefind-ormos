# Index Ormos pages with Pagefind

## Install the binary in CI

The executable runs on Linux x86-64 without Node.js, Rust or shared libraries. It uses Pagefind 1.6.0 for the search index and browser assets. The executable has its own version.

Pin the [release](https://github.com/maxmakesmagic/pagefind-ormos/releases) and its archive checksum in the site build job. Copy `PAGEFIND_ORMOS_VERSION` and `PAGEFIND_ORMOS_SHA256` from the same release. Version 0.3.0 adds the page cache to `build`.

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

## Build all full-text shards

A shard is an independent search index. Ormos can pass all searchable HTML pages to one command. Omit excluded pages. Give each page its permanent Ormos document ID, the language from `<html lang>`, the path under the rendered site and the filters. Save the array as `documents.json`.

```json
[
  {"id":"story-en","lang":"en","source_path":"en/story/index.html","filters":{"year":["2003"]}},
  {"id":"story-fr","lang":"fr","source_path":"fr/story/index.html","filters":{}}
]
```

```sh
./pagefind-ormos shard site site/pagefind --cache "$RUNNER_TEMP/pagefind-cache" < documents.json
```

Use a new or empty output directory. Serve it at `/pagefind/`. The command writes the index directories, the browser scripts and `shards.json`, which tells the Ormos browser code which indexes to load for each language. Keep the existing title and media drivers.

Pagefind groups pages by language and sorts each group by the SHA-256 hash of the permanent ID. Above 5,000 pages, it splits the group by the first bit of the hash. It repeats this with the next bit until each shard fits. Use `--max-pages` to change the limit.

Reordering the input has no effect. An edit or a URL change keeps the same ID in the same shard. Adding or removing a page can split or combine shards under the affected prefix. The other prefixes stay intact. A build with an empty cache makes the same decisions.

### Reuse work between runs

Use the [GitHub Actions restore and save steps](#cache-full-text-shards-in-github-actions) around the command above. Give `--cache` a dedicated directory outside the published site. The command checks the binary, index settings, IDs, languages, paths, filters and rendered HTML before it restores a ZIP. It rebuilds only the shards that need work. You can omit `--cache` for a fresh build.

Add `--cache-pages` to save parsed pages too. In a changed shard, the command reads matching records and parses the remaining pages in parallel. It rebuilds the index once. This costs more storage and transfer time. Use the same flags on the first build to populate the cache.

The command prints JSON to standard output. `built` and `restored` list the shard names. `parsed_pages` and `reused_pages` count pages in rebuilt shards only. If the command restores every shard, both counts are zero.

## Build one full-text shard

If Ormos supplies the shard boundaries, use `build` once per shard. Ormos uses `data/search-plan.json` to decide which pages belong to each shard. Its [search builder](https://github.com/maxmakesmagic/ormos/blob/98268f23dfcb3fd96cca07788c81e581fa6800cb/src/ormos/search.py#L61-L100) skips excluded documents and supplies the remaining paths and filters in plan order.

For example, if the rendered file is `site/en/story/index.html`, save this array as `pages.json`.

```json
[{"source_path":"en/story/index.html","filters":{"author":["editor"],"year":["2003"]}}]
```

```sh
./pagefind-ormos build site output < pages.json
```

The command inserts filter metadata before the first `</head>`, as Ormos does. It parses the files in parallel and builds the index once in input order. Set `RAYON_NUM_THREADS` to limit parallel work when several shards run at once.

Use a new or empty output directory. The command fails if the input is empty, two pages have the same URL, or Pagefind indexes fewer pages than the input contains.

### Save individual pages in a planned shard

To reuse the parsed pages when one page changes, give each shard a cache directory outside the published site. Use the same directory on subsequent builds.

```sh
./pagefind-ormos build site output --page-cache cache/part-001 < pages.json
```

The command writes one Zstandard record for each page and prints `parsed_pages` and `reused_pages` as JSON. Each record contains the words, their positions and weights, metadata, filters, anchors and sort keys. A missing or damaged record causes Pagefind to parse the page again. Records larger than 64 MiB before compression are skipped.

Each page can include two more fields.

- `id` is a permanent document ID. If you omit it, Pagefind identifies the page by its path.
- `html_sha256` is the lowercase hexadecimal SHA-256 digest of the final HTML bytes on disk, before Pagefind inserts filters. Only supply a digest from the current render. A cache hit trusts that digest and skips the file. A miss reads the file and rejects a mismatched digest. If you omit it, Pagefind reads the HTML to calculate the key.

A change to the path, HTML, filters, binary or indexing settings invalidates the record. Pagefind writes the entire shard in the order of the current manifest. Omit deleted and excluded pages. Keep the finished index in a separate cache so an unchanged shard can skip the command entirely.

## Cache full-text shards in GitHub Actions

The [Ormos site workflow](https://github.com/maxmakesmagic/ormos/blob/98268f23dfcb3fd96cca07788c81e581fa6800cb/.github/actions/build-site/action.yml#L47-L69) already caches one ZIP file per finished shard. Keep the restore and save steps in Ormos. Use these inputs for `actions/cache/restore`.

```yaml
with:
  path: ${{ runner.temp }}/pagefind-cache
  key: pagefind-ormos-${{ env.PAGEFIND_ORMOS_VERSION }}-${{ env.PAGEFIND_ORMOS_SHA256 }}-${{ github.sha }}
  restore-keys: pagefind-ormos-${{ env.PAGEFIND_ORMOS_VERSION }}-${{ env.PAGEFIND_ORMOS_SHA256 }}-
```

1. Before the build, restore the cache for this commit. On a new commit, the [key prefix](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#cache-key-matching) lets Actions restore the most recent compatible cache from `main`. A pull request can reuse it too.
2. After rendering, run `shard` with `--cache "$RUNNER_TEMP/pagefind-cache"`. If Ormos still manages the shards, pass `--pagefind-cache "$RUNNER_TEMP/pagefind-cache"` to `ormos-build` instead. In that case, include the pinned version and checksum when Ormos compares each shard's ordered paths, filters, HTML bytes and index settings with the saved inputs.
3. After a successful site build on a push to `main`, use `actions/cache/save` with the same path and `steps.pagefind-cache.outputs.cache-primary-key`. Skip the save on an exact cache hit. Pull requests only restore the cache.

A new commit can reuse every shard. A template edit can change the rendered HTML of many pages even if the Markdown stays the same. Use the `restored` list from `shard` or look for messages like `Reused Pagefind shard part-017` in the existing Ormos build log.

### Reuse parsed pages inside a changed shard

For planned shards, keep page records separate from the finished ZIPs. Restore only the records for a shard that needs a rebuild. Use `build --page-cache` for planned shards or `shard --cache-pages` for automatic groups. To manage the records yourself, use `parse` and `write`.

```sh
./pagefind-ormos parse site < pages.json > records.json
./pagefind-ormos write restored < records.json
```

Without a site directory, `parse` reads an array of `[relative_path, html]` pairs. Include any filter metadata in that HTML.

Each output record contains a schema identifier and the complete Pagefind `FossickedData` for one page. This includes word positions, ranking weights, metadata, filters, sort keys and anchors. A browser fragment alone lacks the weights.

Key each record by the release checksum, source path, rendered HTML and filters. Use only trusted records. If the schema changes, discard the old records.

For example, if one page changes in a 10,000-page shard, send just that page to `parse`. Combine the result with the 9,999 saved records in the current plan order. Omit deleted or excluded pages. Pass the complete array to `write` once. Pagefind assigns page numbers and rebuilds the index for the whole shard.

Use `build` without `--page-cache` if you only cache finished shards. It skips the intermediate JSON and produces no reusable page records.

### How much time does the cache save?

Ormos already skips Pagefind when all the inputs match. In three Ormos runs that reused all 35 shards, the full-text step took [39 seconds](https://github.com/maxmakesmagic/ormos/actions/runs/52309574039/job/161776772442), [80 seconds](https://github.com/maxmakesmagic/ormos/actions/runs/52304327228/job/161759118267) and [84 seconds](https://github.com/maxmakesmagic/ormos/actions/runs/52293470333/job/161722791882). Actions took another 11 to 20 seconds to restore the cache. Switching drivers alone saves little time in this case.

In a local test, `shard` split the 10,000 pages from Ormos's `part-017` into five shards across four languages. Restoring them took about 1.8 seconds, roughly 25 times as fast as the first build. The test used 535 MB of rendered HTML, two Rayon threads and two Tokio workers. These times exclude rendering and network transfers.

| Work on the same 10,000 pages | Automatic shards (0.2.0) | One planned shard (0.1.0) |
| --- | ---: | ---: |
| First build with both caches enabled | 46.5 s | No separate measurement |
| No changes | 1.8 s | 1.7 to 2.2 s |
| One edit, finished shards only | 19.1 s | 39.5 s |
| One edit, saved page records too | 15.4 s | 32.1 s |

After the edit, `shard` restored four indexes and rebuilt one. With `--cache-pages`, it parsed one page and reused 4,908 records in that index. The five ZIPs took 89 MB. The saved page records added 743 MB before compression. Start with finished shards and measure whether the extra transfer costs less than the 3.7 seconds saved on this edit.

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

For a new release, change `VERSION` in `pagefind/src/bin/pagefind-ormos/main.rs`. If the parser or record format changes, update `SCHEMA` in `pagefind/src/ormos.rs`. Open a pull request against `ormos`.

## Publish a release

After the pull request merges, set `version` to the new version. Sign the tag on the merged commit and push it to the fork.

```sh
set -eu
git fetch origin ormos
tag="ormos-v${version:?}"
git tag -s "$tag" origin/ormos -m "Pagefind for Ormos $version"
git push origin "refs/tags/$tag"
```

The tag starts [Build pagefind-ormos](https://github.com/maxmakesmagic/pagefind-ormos/actions/workflows/release.yml). The `linux` job builds the static binary and runs the tests. The required `Success` job runs after `linux` and passes only if `linux` succeeds.

Only `publish` has write access. It checks the archive checksum and makes sure that GitHub verified the signed tag. The tag must point to the tested commit on the `ormos` branch. The archive version must match the tag. GitHub Actions then publishes the archive and checksum to GitHub Releases. Registry publication stays disabled.

To publish an existing signed tag that has no release, select **Run workflow** on `ormos` and enter the tag in `release_tag`. The workflow builds the tagged commit. Leave the field blank for a build without publication. Pull requests and pushes to `ormos` also run without publication.
