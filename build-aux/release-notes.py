#!/usr/bin/env python3
"""Print a version's release notes, from the AppStream metadata, as Markdown
for its GitHub release (the release workflow runs this):

    build-aux/release-notes.py 0.5.5

Paragraphs stay paragraphs and list items become "- " lines. For a version
the metadata has no notes for, it says so on standard error and prints a
plain line instead, so a release is never held up by its notes."""

import pathlib
import re
import sys
import xml.etree.ElementTree as ET

METAINFO = pathlib.Path(__file__).resolve().parent.parent / "data" / "com.indomitusgroup.indiedit.metainfo.xml.in"


def text(element):
    return re.sub(r"\s+", " ", "".join(element.itertext())).strip()


def notes(version):
    release = ET.parse(METAINFO).getroot().find(f"releases/release[@version='{version}']")
    description = None if release is None else release.find("description")
    if description is None:
        return None
    blocks = []
    for child in description:
        if child.tag == "p":
            blocks.append(text(child))
        elif child.tag in ("ul", "ol"):
            blocks.append("\n".join(f"- {text(item)}" for item in child.findall("li")))
    return "\n\n".join(block for block in blocks if block)


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: release-notes.py VERSION")
    version = sys.argv[1]
    found = notes(version)
    if not found:
        print(f"release-notes: no notes for {version} in {METAINFO.name}", file=sys.stderr)
        found = f"indiEdit {version}."
    print(found)


if __name__ == "__main__":
    main()
