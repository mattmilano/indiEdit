#!/usr/bin/env bash
# Build a Debian package (.deb) of indiEdit from this source tree:
#
#   build-aux/build-deb.sh [OUTPUT_DIR]
#
# The package goes in OUTPUT_DIR (dist/ in the source tree unless given), and
# installs with `sudo apt install ./indiedit_*.deb`, which also fetches the
# libraries it needs. Building needs the build dependencies the README lists,
# plus dpkg-dev.
#
# The version is Meson's project version. Built from any commit other than
# that version's tag (v0.1.0, say), the commit's time and hash are added, as
# in 0.1.0+git202612020047.2a34cab, so a newer build upgrades an older one.
# Set DEB_VERSION to choose the version yourself.
set -euo pipefail
umask 022
export LC_ALL=C

src=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$src/dist}
mkdir -p "$out"
out=$(cd "$out" && pwd)

for tool in meson cargo dpkg-deb dpkg-shlibdeps; do
    if ! command -v "$tool" >/dev/null; then
        echo "build-deb: $tool is needed (the README lists the build dependencies; dpkg-shlibdeps is in dpkg-dev)" >&2
        exit 1
    fi
done

version=$(sed -n "s/^ *version: *'\([^']*\)'.*/\1/p" "$src/meson.build" | head -n 1)
if git -C "$src" rev-parse --git-dir >/dev/null 2>&1; then
    commit=$(git -C "$src" rev-parse --short=7 HEAD)
    if ! git -C "$src" describe --exact-match --tags --match "v$version" >/dev/null 2>&1; then
        stamp=$(TZ=UTC git -C "$src" log -1 --format=%cd --date=format-local:%Y%m%d%H%M)
        version="$version+git$stamp.$commit"
    fi
    # File times in the package, and the changelog's date, are the commit's.
    export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git -C "$src" log -1 --format=%ct)}
fi
version=${DEB_VERSION:-$version}
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(date +%s)}
arch=$(dpkg --print-architecture)
maintainer="Matt Milano <matt@indomitusgroup.com>"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root

meson setup "$work/build" "$src" --prefix=/usr --buildtype=release
meson compile -C "$work/build"
DESTDIR="$root" meson install -C "$work/build" --no-rebuild
# Debian keeps manual pages compressed.
find "$root/usr/share/man" -type f -name '*.[0-9]' -exec gzip -9n {} +

doc=$root/usr/share/doc/indiedit
mkdir -p "$doc"
cat > "$doc/copyright" <<EOF
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: indiEdit
Upstream-Contact: $maintainer
Source: https://github.com/mattmilano/indiEdit

Files: *
Copyright: 2026 Indomitus Group, LLC
License: GPL-3.0+
 This program is free software: you can redistribute it and/or modify
 it under the terms of the GNU General Public License as published by
 the Free Software Foundation, either version 3 of the License, or
 (at your option) any later version.
 .
 This program is distributed in the hope that it will be useful,
 but WITHOUT ANY WARRANTY; without even the implied warranty of
 MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 GNU General Public License for more details.
 .
 On Debian systems, the complete text of the GNU General Public License
 version 3 can be found in /usr/share/common-licenses/GPL-3.
EOF
{
    echo "indiedit ($version) unstable; urgency=medium"
    echo
    echo "  * Built from ${commit:+commit $commit of }the indiEdit sources."
    echo
    echo " -- $maintainer  $(date -R -u -d "@$SOURCE_DATE_EPOCH")"
} | gzip -9n > "$doc/changelog.gz"

# The libraries the binary links to, as the packages that provide them.
mkdir -p "$work/shlibs/debian"
printf 'Source: indiedit\n\nPackage: indiedit\nArchitecture: any\n' > "$work/shlibs/debian/control"
depends=$(cd "$work/shlibs" && dpkg-shlibdeps -O -e "$root/usr/bin/indiedit" | sed -n 's/^shlibs:Depends=//p')
if [ -z "$depends" ]; then
    echo "build-deb: could not work out the package's dependencies" >&2
    exit 1
fi

mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<EOF
Package: indiedit
Version: $version
Architecture: $arch
Maintainer: $maintainer
Installed-Size: $(du -sk --apparent-size "$root/usr" | cut -f 1)
Depends: $depends
Recommends: git, gvfs-backends, hunspell-en-us | hunspell-dictionary
Suggests: gdb, clangd, python3-pylsp, python3-debugpy
Section: editors
Priority: optional
Homepage: https://github.com/mattmilano/indiEdit
Description: high-performance text and code editor
 indiEdit is a text editor for developers and power users, built with
 GTK 4 and GtkSourceView. It has syntax highlighting, tabs and split
 panes, a file browser and projects, search and replace across files,
 a built-in terminal, builds, language servers, Git, spell checking,
 snippets, macros, multiple cursors, a debugger, scripts, and editing
 of remote files over SFTP.
EOF
(cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum) > "$root/DEBIAN/md5sums"

deb=$out/indiedit_${version}_${arch}.deb
dpkg-deb --root-owner-group -Zxz --build "$root" "$deb"
echo
echo "Built $deb"
echo "Install it with: sudo apt install $deb"
