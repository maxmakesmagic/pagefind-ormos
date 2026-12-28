"""Collect the licenses of the locked Rust dependencies for the Linux archive."""

import json
import sys
from pathlib import Path

# These crates omit license files from their packages. Use the project licenses
# at async-compression@269174b4 and include_dir@d742c6ff from .cargo_vcs_info.json.
licenses = Path(__file__).parent / "licenses"
packages = json.load(sys.stdin)["packages"]
roots = {
    pkg["name"]: Path(pkg["manifest_path"]).parent for pkg in packages if pkg["source"]
}
fallbacks = {
    "async-compression": licenses / "async-compression.txt",
    "compression-core": licenses / "async-compression.txt",
    "compression-codecs": licenses / "async-compression.txt",
    "include_dir": licenses / "include_dir.txt",
    "include_dir_macros": licenses / "include_dir.txt",
    "selectors": roots["cssparser"] / "LICENSE",  # Both use MPL 2.0.
}

for pkg in packages:
    if not pkg["source"]:
        continue
    name = pkg["name"]
    root = Path(pkg["manifest_path"]).parent
    print(f"\n{name} {pkg['version']} ({pkg['license']})")
    print(f"https://crates.io/crates/{name}/{pkg['version']}\n")
    if name == "pagefind_stem":
        # The Rust stemmer and Snowball licenses are in the module header.
        print((root / "src/lib.rs").read_text().split("/**", 1)[1].split("*/", 1)[0])
        continue
    files = sorted(
        path
        for path in root.iterdir()
        if path.is_file()
        and path.name.upper().startswith(
            ("LICENSE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")
        )
    )
    if name == "tikv-jemalloc-sys":
        files.append(root / "jemalloc/COPYING")
    for path in files or [fallbacks[name]]:
        print(path.read_text())
