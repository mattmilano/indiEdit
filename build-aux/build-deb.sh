#!/usr/bin/env bash
# Build only the .deb, into OUTPUT_DIR (dist/ unless given):
#
#   build-aux/build-deb.sh [OUTPUT_DIR]
#
# The same as `build-aux/package.sh deb`, which also builds an .rpm and an
# AppImage: see there.
here=$(cd "$(dirname "$0")" && pwd)
exec "$here/package.sh" ${1:+--out "$1"} deb
