#!/usr/bin/env python3
"""Print a version's release notes, from the AppStream metadata, as Markdown
for its GitHub release (the release workflow runs this):

    build-aux/release-notes.py 0.6.1

Paragraphs stay paragraphs and list items become "- " lines. For a version
the metadata has no notes for, it says so on standard error and prints a
plain line instead, so a release is never held up by its notes.

With --latest-json, it prints the version's latest.json instead: what
indiEdit reads from downloads.indomitusgroup.com/indiedit/ to learn of a newer
version, in the form all of Indomitus Group's applications use:

    build-aux/release-notes.py --latest-json 0.6.1 > latest.json

    {
      "version": "0.6.1",
      "url": "https://www.indomitusgroup.com/indiedit#download",
      "notes": "..."
    }

There the notes are plain text, list items on lines of their own."""

import json
import pathlib
import re
import sys
import xml.etree.ElementTree as ET

METAINFO = pathlib.Path(__file__).resolve().parent.parent / "data" / "com.indomitusgroup.indiedit.metainfo.xml.in"
DOWNLOAD_PAGE = "https://www.indomitusgroup.com/indiedit#download"


def text(element):
    return re.sub(r"\s+", " ", "".join(element.itertext())).strip()


def notes(version, bullet="- ", gap="\n\n"):
    release = ET.parse(METAINFO).getroot().find(f"releases/release[@version='{version}']")
    description = None if release is None else release.find("description")
    if description is None:
        return None
    blocks = []
    for child in description:
        if child.tag == "p":
            blocks.append(text(child))
        elif child.tag in ("ul", "ol"):
            blocks.append("\n".join(f"{bullet}{text(item)}" for item in child.findall("li")))
    return gap.join(block for block in blocks if block)


def main():
    args = sys.argv[1:]
    latest_json = args[:1] == ["--latest-json"]
    if latest_json:
        args = args[1:]
    if len(args) != 1:
        sys.exit("usage: release-notes.py [--latest-json] VERSION")
    version = args[0]
    found = notes(version, bullet="• ", gap="\n") if latest_json else notes(version)
    if not found:
        print(f"release-notes: no notes for {version} in {METAINFO.name}", file=sys.stderr)
        found = f"indiEdit {version}."
    if latest_json:
        print(json.dumps({"version": version, "url": DOWNLOAD_PAGE, "notes": found}, indent=2, ensure_ascii=False))
    else:
        print(found)


if __name__ == "__main__":
    main()
