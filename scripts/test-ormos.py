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
