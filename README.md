# Pagefind for Ormos

This [Pagefind 1.6.0](https://github.com/Pagefind/pagefind/tree/v1.6.0) fork builds full-text search indexes for [Ormos](https://github.com/maxmakesmagic/ormos). The static Linux x86-64 executable includes multilingual segmentation and the browser assets.

Download `pagefind-ormos` from [GitHub Releases](https://github.com/maxmakesmagic/pagefind-ormos/releases). To index one shard, pass the rendered site, an empty output directory and Ormos's ordered list of pages.

```sh
./pagefind-ormos build site output < pages.json
```

To let Pagefind choose the shards, pass all searchable pages to [`pagefind-ormos shard`](docs/ormos.md#build-all-full-text-shards). This command requires version 0.2.0 or later.

See the [Ormos guide](docs/ormos.md) for CI installation and the input format. It also explains [how GitHub Actions caches the index](docs/ormos.md#cache-full-text-shards-in-github-actions). For the browser API, see the [Pagefind documentation](https://pagefind.app/).
