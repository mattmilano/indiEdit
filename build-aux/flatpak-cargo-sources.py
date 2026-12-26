#!/usr/bin/env python3
"""Write flatpak/cargo-sources.json: the crates in Cargo.lock, for the
Flatpak, which is built without the network.

Run it from anywhere after changing dependencies (Cargo.lock):

    build-aux/flatpak-cargo-sources.py

flatpak-builder downloads each crate before the build, checks it against the
checksum Cargo.lock has for it, and unpacks it where Cargo then looks for
crates instead of on crates.io. A test (`cargo test flatpak`) says if this
file and Cargo.lock differ.
"""

import json
import os
import sys
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "flatpak", "cargo-sources.json")
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
VENDORED = "cargo/vendor"

CONFIG = f"""\
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "{VENDORED}"

[net]
offline = true
"""


def main():
    with open(os.path.join(ROOT, "Cargo.lock"), "rb") as f:
        packages = tomllib.load(f)["package"]
    sources = []
    for package in packages:
        name, version, source = package["name"], package["version"], package.get("source")
        if source is None:  # indiEdit itself.
            continue
        if source != CRATES_IO:
            sys.exit(f"{name} {version} is from {source}: only crates.io is known here")
        dest = f"{VENDORED}/{name}-{version}"
        sources.append({
            "type": "archive",
            "archive-type": "tar-gzip",
            "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
            "sha256": package["checksum"],
            "dest": dest,
        })
        sources.append({
            "type": "inline",
            "contents": json.dumps({"package": package["checksum"], "files": {}}),
            "dest": dest,
            "dest-filename": ".cargo-checksum.json",
        })
    # Cargo looks for this in the folders above the one it is started in.
    sources.append({"type": "inline", "contents": CONFIG, "dest": ".cargo", "dest-filename": "config.toml"})
    with open(OUT, "w", encoding="utf-8") as f:
        json.dump(sources, f, indent=1)
        f.write("\n")
    print(f"{os.path.relpath(OUT)}: {len(sources) // 2} crates")


if __name__ == "__main__":
    main()
