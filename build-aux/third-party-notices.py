#!/usr/bin/env python3
"""Write data/THIRD-PARTY-NOTICES.txt: the Rust libraries built into indiEdit,
with their licenses as their authors give them.

Run it from the repository after changing dependencies (Cargo.lock):

    build-aux/third-party-notices.py

It reads `cargo metadata`, follows the libraries indiEdit links (not those used
only to build it: build scripts' and procedural macros'), and gathers each
one's license files (LICENSE, COPYING, NOTICE...) from its source in Cargo's
registry. Identical texts are given once, with the libraries under them.
"""

import json
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "data", "THIRD-PARTY-NOTICES.txt")
LICENSE_PREFIXES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")


def metadata():
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked",
         "--filter-platform", "x86_64-unknown-linux-gnu"],
        cwd=ROOT, check=True, capture_output=True, text=True,
    ).stdout
    return json.loads(out)


def linked_packages(meta):
    """The packages whose code goes into indiEdit's program."""
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = meta["resolve"]["root"]

    def is_proc_macro(pkg):
        return any("proc-macro" in t["kind"] for t in pkg["targets"])

    seen, todo = set(), [root]
    while todo:
        pid = todo.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes[pid]["deps"]:
            normal = any(k["kind"] is None for k in dep["dep_kinds"])
            if normal and not is_proc_macro(packages[dep["pkg"]]):
                todo.append(dep["pkg"])
    seen.discard(root)
    return sorted((packages[p] for p in seen), key=lambda p: (p["name"], p["version"]))


def license_files(pkg):
    folder = os.path.dirname(pkg["manifest_path"])
    found = []
    for name in sorted(os.listdir(folder)):
        path = os.path.join(folder, name)
        if os.path.isfile(path) and name.upper().startswith(LICENSE_PREFIXES):
            with open(path, encoding="utf-8", errors="replace") as f:
                found.append((name, f.read().strip("\n")))
    if pkg.get("license_file"):
        path = os.path.join(folder, pkg["license_file"])
        if os.path.isfile(path) and all(n != os.path.basename(path) for n, _ in found):
            with open(path, encoding="utf-8", errors="replace") as f:
                found.append((os.path.basename(path), f.read().strip("\n")))
    return found


def main():
    pkgs = linked_packages(metadata())
    files_of = {pkg["id"]: license_files(pkg) for pkg in pkgs}
    texts = {}  # normalised text -> (text, [labels])
    order = []
    missing = []
    for pkg in pkgs:
        label = f"{pkg['name']} {pkg['version']}"
        files = files_of[pkg["id"]]
        if not files:
            # Without a license file of its own: a sibling's from the same
            # repository (the -sys half of a binding, say), or the license's
            # standard text as another library gives it.
            def repo(p):
                return (p.get("repository") or "").rstrip("/").removesuffix(".git")
            sibling = next((p for p in pkgs if files_of[p["id"]] and repo(p) and repo(p) == repo(pkg)
                            and p.get("license") in (pkg.get("license"), None)), None)
            if sibling:
                files = [(f"as {sibling['name']}'s {n}", t) for n, t in files_of[sibling["id"]]]
            elif pkg.get("license") == "Apache-2.0":
                files = [("standard text", t) for p in pkgs for n, t in files_of[p["id"]]
                         if t.lstrip().startswith("Apache License") and "Version 2.0" in t[:200]][:1]
            if not files:
                missing.append(pkg)
        for name, text in files:
            key = " ".join(text.split())
            if key not in texts:
                texts[key] = (text, [])
                order.append(key)
            texts[key][1].append(f"{label} ({name})")

    lines = [
        "Third-party software in indiEdit",
        "================================",
        "",
        "indiEdit is built with the following open-source Rust libraries. Each",
        "is listed with its license, and the license texts follow as each",
        "library's authors give them. (Written by build-aux/third-party-notices.py.)",
        "",
    ]
    mpl = []
    for pkg in pkgs:
        where = pkg.get("repository") or pkg.get("homepage") or f"https://crates.io/crates/{pkg['name']}"
        lic = pkg.get("license") or "see its license file"
        lines.append(f"  {pkg['name']} {pkg['version']}: {lic}  <{where}>")
        if "MPL" in lic:
            mpl.append((pkg, where))
    if mpl:
        lines += [
            "",
            "The source code of the libraries above licensed under the Mozilla Public",
            "License 2.0 is available from their repositories:",
        ]
        lines += [f"  {pkg['name']} {pkg['version']}: {where}" for pkg, where in mpl]
    for pkg in missing:
        lines += ["", f"{pkg['name']} {pkg['version']} gives no license file; its license is {pkg.get('license')}."]
    for key in order:
        text, users = texts[key]
        lines += ["", "", "-" * 72, "Used by: " + ", ".join(users), "-" * 72, "", text]
    with open(OUT, "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")
    print(f"{OUT}: {len(pkgs)} libraries, {len(order)} distinct license texts, "
          f"{len(missing)} without a license file", file=sys.stderr)


if __name__ == "__main__":
    main()
