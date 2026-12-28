"""Exercise the packaged binary without a site checkout or tools on PATH."""

import json
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

binary = Path(sys.argv[1]).resolve()


def run(*args, records, error=None):
    result = subprocess.run(
        [binary, *args],
        cwd=site,
        input=json.dumps(records).encode(),
        env={"PATH": "", "RAYON_NUM_THREADS": "2", "TOKIO_WORKER_THREADS": "2"},
        capture_output=True,
        check=False,
    )
    if error is None:
        assert result.returncode == 0, result.stderr
    else:
        assert result.returncode != 0 and error.encode() in result.stderr, result
    return result.stdout


def files(folder):
    return {
        p.relative_to(folder): p.read_bytes() for p in folder.rglob("*") if p.is_file()
    }


with TemporaryDirectory() as tmp:
    site = Path(tmp)
    manifest = []
    for name, lang, body in [
        ("b", "en", "Café and tea"),
        ("a", "en", "Tea and biscuits"),
        ("c", "ja", "トーナメントの結果を発表しました。"),
    ]:
        path = name + ".html"
        html = (
            f'<html lang="{lang}"><head></head><body data-pagefind-body>'
            f'<h1>{name}</h1><p data-pagefind-weight="4">{body}</p></body></html>'
        )
        (site / path).write_text(html)
        manifest.append(
            {"source_path": path, "filters": {"author": ['A & "B" <C>', "D"]}}
        )

    raw = run("parse", ".", records=manifest)
    assert raw == run("parse", ".", records=manifest)
    pages = json.loads(raw)
    assert [p["data"]["url"] for p in pages] == ["/b.html", "/a.html", "/c.html"]
    assert pages[0]["data"]["fragment"]["data"]["filters"] == manifest[0]["filters"]
    inline = json.loads(
        run("parse", records=[["c.html", (site / "c.html").read_text()]])
    )
    assert inline[0]["data"]["word_data"] == pages[2]["data"]["word_data"]

    # Change a weight without changing the browser fragment. Reuse the other
    # pages, delete one and change the order of the two remaining English pages.
    source = site / "a.html"
    source.write_text(source.read_text().replace('weight="4"', 'weight="1"'))
    (changed,) = json.loads(run("parse", ".", records=[manifest[1]]))
    assert changed["data"]["fragment"] == pages[1]["data"]["fragment"]
    assert changed["data"]["word_data"] != pages[1]["data"]["word_data"]
    (site / "direct").mkdir()
    run("build", ".", "direct", records=[manifest[1], manifest[0]])
    run("write", "restored", records=[changed, pages[0]])
    assert files(site / "direct") == files(site / "restored")
    run("write", "multi", records=pages)
    entry = json.loads((site / "multi/pagefind-entry.json").read_bytes())
    assert entry["version"] == "1.6.0"
    assert {k: v["page_count"] for k, v in entry["languages"].items()} == {
        "en": 2,
        "ja": 1,
    }
    for asset in (
        "pagefind.js",
        "pagefind-worker.js",
        "wasm.en.pagefind",
        "wasm.unknown.pagefind",
    ):
        assert (site / "multi" / asset).stat().st_size

    run("write", "multi", records=pages, error="must be empty")
    run("write", "bad", records=pages * 2, error="duplicate URL")
    run("write", "bad", records=[], error="empty shard")
    run("parse", records=[["/absolute", ""]], error="site-relative")
    run(
        "write",
        "bad",
        records=[dict(changed, schema="stale")],
        error="incompatible parsed page",
    )
    run(
        "build",
        ".",
        "bad",
        records=[dict(manifest[0], source_path="../a")],
        error="site-relative",
    )
    pages[0]["data"]["fragment"]["data"]["meta"].clear()
    run("write", "bad", records=pages, error="invalid metadata field")
    assert not (site / "bad").exists()

    # With a two-page limit, IDs "a" and "g" share one English shard.
    # "b" goes in the other. The Japanese page has its own language index.
    documents = [
        dict(row, id=row["source_path"][0], lang=lang)
        for row, lang in zip(manifest, ("en", "EN", "ja"), strict=True)
    ]
    (site / "g.html").write_text(source.read_text().replace("Tea", "Coffee"))
    documents.append(dict(documents[1], id="g", source_path="g.html"))

    def shard(output, rows, *, cache=True):
        args = ["shard", ".", output, "--max-pages", "2"]
        if cache:
            args += ["--cache", "cache", "--cache-pages"]
        return json.loads(run(*args, records=rows))

    cold = shard("cold", documents)
    expected = ["part-en-0", "part-en-1", "part-ja-root"]
    assert cold == {
        "built": expected,
        "restored": [],
        "parsed_pages": 4,
        "reused_pages": 0,
    }
    assert json.loads((site / "cold/shards.json").read_bytes()) == {
        "en": ["/pagefind/part-en-0/", "/pagefind/part-en-1/"],
        "ja": ["/pagefind/part-ja-root/"],
    }
    for name in ("pagefind.js", "pagefind-worker.js"):
        assert (site / "cold" / name).is_file()

    warm = shard("warm", documents[::-1])
    assert warm == {
        "built": [],
        "restored": expected,
        "parsed_pages": 0,
        "reused_pages": 0,
    }
    assert files(site / "warm") == files(site / "cold")

    # The default cache keeps only ZIPs. Dropping a language also drops its
    # manifest entry and files even though the previous cache still exists.
    english = [doc for doc in documents if doc["lang"] != "ja"]
    run("shard", ".", "all", "--cache", "zips", records=documents)
    result = json.loads(run("shard", ".", "en", "--cache", "zips", records=english))
    assert result["built"] == [] and result["restored"] == ["part-en-root"]
    assert not (site / "zips/records").exists()
    assert not (site / "en/part-ja-root").exists()
    assert list(json.loads((site / "en/shards.json").read_bytes())) == ["en"]

    # A URL move, a filter change and an edit each affect the same shard.
    source.rename(site / "moved.html")
    documents[1]["source_path"] = "moved.html"
    moved = shard("moved", documents)
    assert moved["built"] == ["part-en-1"]
    assert moved["parsed_pages"] == 1 and moved["reused_pages"] == 1
    documents[1]["filters"] = {"year": ["1996"]}
    assert shard("filter", documents) == moved
    source = site / "moved.html"
    source.write_text(source.read_text().replace("Tea", "Chai"))
    assert shard("edit", documents) == moved
    shard("fresh", documents[::-1], cache=False)
    assert files(site / "edit") == files(site / "fresh")

    # An addition splits only the full prefix. Removing it restores the
    # earlier grouping, irrespective of which cache entries are available.
    (site / "h.html").write_text(source.read_text())
    added = [*documents, dict(documents[1], id="h", source_path="h.html")]
    split = shard("split", added)
    assert split["built"] == ["part-en-10", "part-en-11"]
    assert split["restored"] == ["part-en-0", "part-ja-root"]
    assert split["parsed_pages"] == 1 and split["reused_pages"] == 2
    shard("removed", documents)
    assert files(site / "removed") == files(site / "fresh")

    # Corrupt caches must not change the output.
    (site / "cache/part-en-1.zip").write_bytes(b"truncated")
    for record in (site / "cache/records").glob("*.page"):
        record.write_bytes(b"truncated")
    recovered = shard("recovered", documents)
    assert recovered["built"] == ["part-en-1"] and recovered["parsed_pages"] == 2
    assert files(site / "recovered") == files(site / "fresh")

    run("shard", ".", "cold", records=documents, error="must be empty")
    run("shard", ".", "empty", records=[], error="empty manifest")
    run(
        "shard",
        ".",
        "same",
        "--cache",
        "same",
        records=documents,
        error="separate directories",
    )
    run(
        "shard",
        ".",
        "bad",
        records=[dict(documents[0], lang="ja")],
        error="expected ja",
    )
    run(
        "shard",
        ".",
        "bad",
        records=[dict(documents[0], lang="../x")],
        error="invalid language",
    )
    run(
        "shard",
        ".",
        "bad",
        records=[*documents, documents[0]],
        error="duplicate source path",
    )
    run(
        "shard",
        ".",
        "bad",
        records=[documents[0], dict(documents[1], id="b")],
        error="duplicate document ID",
    )
