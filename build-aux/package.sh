#!/usr/bin/env bash
# Build indiEdit's packages from this source tree: a .deb (Debian, Ubuntu,
# Linux Mint), an .rpm (Fedora, openSUSE) and an AppImage (most others):
#
#   build-aux/package.sh [--out DIR] [--no-fetch] [--as-is] [deb] [rpm] [appimage]
#
# With no format named, it builds all three. They go in DIR, which is dist/
# in the source tree unless given.
#
# It builds the commit checked out, so it first fetches its branch from where
# it was cloned from, and if that has newer commits it says so and asks
# whether to build anyway (or, not run from a terminal, stops). --as-is
# builds without asking; --no-fetch skips the fetch.
#
# Building needs the build dependencies the README lists, plus, for each
# format:
#
#   deb       dpkg-dev
#   rpm       rpm (which has rpmbuild)
#   appimage  nothing: linuxdeploy is downloaded the first time, and checked
#             against its checksum, into ~/.cache/indiedit-packaging
#
# The packages need the library versions of the machine that built them (the
# AppImage brings its libraries, but still needs that machine's C library), so
# build on the oldest system they are to run on: Ubuntu 24.04 is the oldest
# with GTK 4.14, which indiEdit needs.
#
# The version is Meson's project version, and the packages are named for it
# as Indomitus Group's others are:
#
#   indiEdit_0.6.1_amd64.deb  indiEdit-0.6.1-1.x86_64.rpm  indiEdit_0.6.1_amd64.AppImage
#
# Built from any commit other than that version's tag (v0.6.1, say), the
# version inside the .deb and .rpm also has the commit's time and hash, as in
# 0.6.1+git202612080441.ce840f5, so a newer build upgrades an older one; the
# file names stay the same. Set DEB_VERSION to choose the .deb's version
# yourself.
set -euo pipefail
umask 022
export LC_ALL=C

src=$(cd "$(dirname "$0")/.." && pwd)
out=$src/dist
formats=()
fetch=yes
as_is=no
while [ $# -gt 0 ]; do
    case $1 in
        --out) out=$2; shift 2 ;;
        --out=*) out=${1#--out=}; shift ;;
        --no-fetch) fetch=no; shift ;;
        --as-is) as_is=yes; shift ;;
        deb|rpm|appimage) formats+=("$1"); shift ;;
        -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
        *) echo "package: unknown argument \"$1\" (formats: deb, rpm, appimage)" >&2; exit 1 ;;
    esac
done
[ ${#formats[@]} -gt 0 ] || formats=(deb rpm appimage)
mkdir -p "$out"
out=$(cd "$out" && pwd)
wants() { [[ " ${formats[*]} " == *" $1 "* ]]; }

need() {
    if ! command -v "$1" >/dev/null; then
        echo "package: $1 is needed$2 (the README lists the build dependencies)" >&2
        exit 1
    fi
}
need meson ""
need cargo ""
if wants deb; then need dpkg-deb " for a .deb"; need dpkg-shlibdeps " for a .deb: it is in dpkg-dev"; fi
if wants rpm; then need rpmbuild " for an .rpm: it is in the rpm package"; fi
if wants appimage; then need curl " for the AppImage"; need pkg-config " for the AppImage"; need glib-compile-schemas " for the AppImage"; fi

# The newest commit of the branch is what is wanted, nearly always: a build of
# an older one (forgetting to pull first) is easy to make and hard to notice.
check_checkout() {
    git -C "$src" rev-parse --git-dir >/dev/null 2>&1 || return 0
    local upstream
    upstream=$(git -C "$src" rev-parse --abbrev-ref --symbolic-full-name '@{upstream}' 2>/dev/null) || return 0
    if [ "$fetch" = yes ]; then
        echo "Checking $upstream for newer commits (--no-fetch skips this)"
        # Asking for no password: a fetch that needs one is skipped.
        if ! GIT_TERMINAL_PROMPT=0 timeout 60 git -C "$src" fetch --quiet 2>/dev/null; then
            echo "package: could not fetch $upstream; building what is here" >&2
        fi
    fi
    local behind
    behind=$(git -C "$src" rev-list --count 'HEAD..@{upstream}' 2>/dev/null || echo 0)
    if [ "$behind" -gt 0 ]; then
        local commits="$behind commits"
        [ "$behind" -ne 1 ] || commits="1 commit"
        echo "package: this checkout is $commits behind $upstream: \"git pull\" first to build the newest" >&2
        if [ "$as_is" = yes ]; then
            echo "package: building it as it is (--as-is)" >&2
        elif [ -t 0 ]; then
            local answer
            read -r -p "Build it as it is anyway? [y/N] " answer
            [[ $answer == [yY]* ]] || exit 1
        else
            echo "package: stopping (--as-is builds it anyway)" >&2
            exit 1
        fi
    fi
    if [ -n "$(git -C "$src" status --porcelain --untracked-files=no)" ]; then
        echo "package: note: changes not yet committed are built too, though the version names the last commit" >&2
    fi
}
check_checkout

base_version=$(sed -n "s/^ *version: *'\([^']*\)'.*/\1/p" "$src/meson.build" | head -n 1)
version=$base_version
snapshot=
commit=
if git -C "$src" rev-parse --git-dir >/dev/null 2>&1; then
    commit=$(git -C "$src" rev-parse --short=7 HEAD)
    if ! git -C "$src" describe --exact-match --tags --match "v$base_version" >/dev/null 2>&1; then
        stamp=$(TZ=UTC git -C "$src" log -1 --format=%cd --date=format-local:%Y%m%d%H%M)
        snapshot="git$stamp.$commit"
        version="$base_version+$snapshot"
    fi
    # File times in the packages, and the changelog's date, are the commit's.
    export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git -C "$src" log -1 --format=%ct)}
fi
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(date +%s)}
maintainer="Matt Milano <matt@indomitusgroup.com>"
summary="High-performance text and code editor"
description="indiEdit is a text editor for developers and power users, built with
GTK 4 and GtkSourceView. It has syntax highlighting, tabs and split
panes, a file browser and projects, search and replace across files,
a built-in terminal, builds, language servers, Git, spell checking,
snippets, macros, multiple cursors, a debugger, scripts, and editing
of remote files over SFTP."

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root

meson setup "$work/build" "$src" --prefix=/usr --buildtype=release
meson compile -C "$work/build"
DESTDIR="$root" meson install -C "$work/build" --no-rebuild
# Manual pages are kept compressed.
find "$root/usr/share/man" -type f -name '*.[0-9]' -exec gzip -9n {} +
built=()

# ---------------------------------------------------------------- .deb --
build_deb() {
    local version=${DEB_VERSION:-$version}
    local arch; arch=$(dpkg --print-architecture)
    local deb_root=$work/deb
    cp -a "$root" "$deb_root"
    local doc=$deb_root/usr/share/doc/indiedit
    mkdir -p "$doc"
    cat > "$doc/copyright" <<EOF
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: indiEdit
Upstream-Contact: $maintainer
Source: https://github.com/mattmilano/indiEdit
Comment: The program has Rust libraries built into it, under their own
 licenses (MIT, Apache-2.0, MPL-2.0 and others); their notices are in
 /usr/share/doc/indiedit/THIRD-PARTY-NOTICES.txt, and in About > License.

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
    local depends
    depends=$(cd "$work/shlibs" && dpkg-shlibdeps -O -e "$deb_root/usr/bin/indiedit" | sed -n 's/^shlibs:Depends=//p')
    if [ -z "$depends" ]; then
        echo "package: could not work out the .deb's dependencies" >&2
        exit 1
    fi

    mkdir -p "$deb_root/DEBIAN"
    cat > "$deb_root/DEBIAN/control" <<EOF
Package: indiedit
Version: $version
Architecture: $arch
Maintainer: $maintainer
Installed-Size: $(du -sk --apparent-size "$deb_root/usr" | cut -f 1)
Depends: $depends
Recommends: git, gvfs-backends, hunspell-en-us | hunspell-dictionary
Suggests: gdb, clangd, python3-pylsp, python3-debugpy
Section: editors
Priority: optional
Homepage: https://github.com/mattmilano/indiEdit
Description: ${summary,}
$(sed 's/^/ /' <<<"$description")
EOF
    (cd "$deb_root" && find usr -type f -print0 | sort -z | xargs -0 md5sum) > "$deb_root/DEBIAN/md5sums"
    local deb=$out/indiEdit_${DEB_VERSION:-$base_version}_${arch}.deb
    dpkg-deb --root-owner-group -Zxz --build "$deb_root" "$deb"
    built+=("$deb  (install: sudo apt install $deb)")
}

# ---------------------------------------------------------------- .rpm --
build_rpm() {
    # A snapshot's release sorts below the version's own release ("1").
    local release=1
    [ -z "$snapshot" ] || release="0.$snapshot"
    local top=$work/rpm
    mkdir -p "$top"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
    local files
    files=$(cd "$root" && find usr \( -type f -o -type l \) | sort | sed 's|^|/|')
    cat > "$top/SPECS/indiedit.spec" <<EOF
Name: indiedit
Version: $base_version
Release: $release
Summary: $summary
License: GPL-3.0-or-later
URL: https://github.com/mattmilano/indiEdit
Recommends: git
Recommends: gvfs
Suggests: gdb

# Built already, by Meson: packed as it is. The libraries it needs are
# found in the binary.
%global debug_package %{nil}
%global __os_install_post %{nil}
%define _build_id_links none

%description
$description

%install
mkdir -p %{buildroot}
cp -a "$root/." %{buildroot}/

%files
$files
EOF
    rpmbuild -bb --quiet --define "_topdir $top" "$top/SPECS/indiedit.spec"
    local rpm
    rpm=$(find "$top/RPMS" -name '*.rpm' | head -n 1)
    # rpmbuild names it indiedit-VERSION-RELEASE.ARCH.rpm.
    local rpm_arch=${rpm%.rpm}
    rpm_arch=${rpm_arch##*.}
    local name=indiEdit-$base_version-1.$rpm_arch.rpm
    cp "$rpm" "$out/$name"
    built+=("$out/$name  (install: sudo dnf install $out/$name)")
}

# ------------------------------------------------------------ AppImage --
# linuxdeploy gathers the libraries; the rest GTK finds by its environment.
linuxdeploy_release=1-alpha-20251107-1
linuxdeploy_sha256=c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d

# The copyright and license files of the system's packages the AppImage
# carries files of (its libraries, GtkSourceView's data, the icons), which
# their licenses ask to go with them, put in the AppDir as the system has
# them: /usr/share/doc/<package>/copyright (Debian, Ubuntu, Mint...) or
# /usr/share/licenses/<package>/ (Fedora, openSUSE...). Given the files, or
# for libraries their names.
bundle_notices() {
    local appdir=$1; shift
    local pkg
    if command -v dpkg-query >/dev/null && dpkg-query -W libc6 >/dev/null 2>&1; then
        for file in "$@"; do
            # (A file no package has, like one built here, has no notice.)
            case $file in /*) dpkg-query -S "$file" ;; *) dpkg-query -S "*/$file" ;; esac 2>/dev/null || true
        done | while IFS= read -r line; do
            # "package:arch, other: /path"
            tr ',' '\n' <<<"${line%%: *}" | sed 's/^ *//; s/:.*//'
        done | sort -u | while read -r pkg; do
            [ -e "/usr/share/doc/$pkg/copyright" ] || continue
            mkdir -p "$appdir/usr/share/doc/$pkg"
            cp -L "/usr/share/doc/$pkg/copyright" "$appdir/usr/share/doc/$pkg/"
        done
    elif command -v rpm >/dev/null; then
        for file in "$@"; do
            case $file in /*) ;; *) file=$(ldconfig -p | awk -v n="$file" '$1 == n { print $NF; exit }') ;; esac
            # (rpm says on its output when no package has the file.)
            local name
            if [ -n "$file" ] && name=$(rpm -qf --qf '%{NAME}\n' "$file" 2>/dev/null); then
                echo "$name"
            fi
        done | sort -u | while read -r pkg; do
            [ -d "/usr/share/licenses/$pkg" ] || continue
            mkdir -p "$appdir/usr/share/licenses/$pkg"
            cp -L "/usr/share/licenses/$pkg"/* "$appdir/usr/share/licenses/$pkg/"
        done
    fi
}

build_appimage() {
    if [ "$(uname -m)" != x86_64 ]; then
        echo "package: the AppImage is built on x86-64 only" >&2
        exit 1
    fi
    local tools=${XDG_CACHE_HOME:-$HOME/.cache}/indiedit-packaging
    local linuxdeploy=$tools/linuxdeploy-$linuxdeploy_release-x86_64.AppImage
    if [ ! -x "$linuxdeploy" ]; then
        mkdir -p "$tools"
        echo "Downloading linuxdeploy $linuxdeploy_release"
        curl -fL --proto '=https' -o "$linuxdeploy.part" \
            "https://github.com/linuxdeploy/linuxdeploy/releases/download/$linuxdeploy_release/linuxdeploy-x86_64.AppImage"
        if ! echo "$linuxdeploy_sha256  $linuxdeploy.part" | sha256sum -c --quiet; then
            rm -f "$linuxdeploy.part"
            echo "package: the downloaded linuxdeploy is not the one expected" >&2
            exit 1
        fi
        chmod +x "$linuxdeploy.part"
        mv "$linuxdeploy.part" "$linuxdeploy"
    fi

    local appdir=$work/AppDir
    mkdir -p "$appdir"
    cp -a "$root/usr" "$appdir/"
    local share; share=$(pkg-config --variable=prefix gtk4)/share
    local libdir; libdir=$(pkg-config --variable=libdir gtk4)

    # GtkSourceView's languages and colour schemes.
    cp -a "$(pkg-config --variable=prefix gtksourceview-5)/share/gtksourceview-5" "$appdir/usr/share/"
    # The symbolic icons of GTK's own theme, Adwaita, for systems without it
    # (not its cache, which lists icons left out).
    local adwaita=$share/icons/Adwaita
    if [ -d "$adwaita/symbolic" ]; then
        mkdir -p "$appdir/usr/share/icons/Adwaita"
        cp "$adwaita/index.theme" "$appdir/usr/share/icons/Adwaita/"
        cp -a "$adwaita/symbolic" "$appdir/usr/share/icons/Adwaita/"
        [ ! -d "$adwaita/symbolic-up-to-32" ] || cp -a "$adwaita/symbolic-up-to-32" "$appdir/usr/share/icons/Adwaita/"
    fi
    # GTK's settings (its file chooser's, say), with indiEdit's.
    cp "$share"/glib-2.0/schemas/org.gtk.gtk4.*.gschema.xml "$appdir/usr/share/glib-2.0/schemas/"
    glib-compile-schemas "$appdir/usr/share/glib-2.0/schemas"
    # The gdk-pixbuf loaders (SVG icons, among others) go beside the
    # libraries, where they are found by name from their list.
    local loaders; loaders=$(pkg-config --variable=gdk_pixbuf_moduledir gdk-pixbuf-2.0)
    local query; query=$(pkg-config --variable=gdk_pixbuf_query_loaders gdk-pixbuf-2.0)
    local loader_args=()
    for loader in "$loaders"/*.so; do loader_args+=(--library "$loader"); done
    mkdir -p "$appdir/usr/lib"
    "$query" "$loaders"/*.so | sed "s|$loaders/||" > "$appdir/usr/lib/gdk-pixbuf-loaders.cache"
    # GTK's print backends (printing to a printer or a file).
    local backends=$libdir/gtk-4.0/4.0.0/printbackends
    local backend_args=()
    if [ -d "$backends" ]; then
        mkdir -p "$appdir/usr/lib/gtk-4.0/4.0.0"
        cp -a "$backends" "$appdir/usr/lib/gtk-4.0/4.0.0/"
        backend_args=(--deploy-deps-only "$appdir/usr/lib/gtk-4.0/4.0.0/printbackends")
    fi
    mkdir -p "$appdir/apprun-hooks"
    cat > "$appdir/apprun-hooks/indiedit-environment.sh" <<'EOF'
# What indiEdit brings with it, ahead of the system's own. (APPDIR is the
# AppImage's folder; AppRun's own, when run unpacked.)
APPDIR=${APPDIR:-$this_dir}
export XDG_DATA_DIRS="$APPDIR/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
export GDK_PIXBUF_MODULE_FILE="$APPDIR/usr/lib/gdk-pixbuf-loaders.cache"
export GTK_PATH="$APPDIR/usr/lib/gtk-4.0"
EOF

    local deploy_args=(
        --appdir "$appdir"
        --executable "$appdir/usr/bin/indiedit"
        --desktop-file "$appdir/usr/share/applications/com.indomitusgroup.indiedit.desktop"
        --icon-file "$appdir/usr/share/icons/hicolor/scalable/apps/com.indomitusgroup.indiedit.svg"
        "${loader_args[@]}" "${backend_args[@]}"
    )
    # The libraries first, then their notices, then the AppImage.
    (cd "$work" && APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 "$linuxdeploy" "${deploy_args[@]}")
    local carried=()
    while IFS= read -r -d '' lib; do carried+=("$(basename "$lib")"); done \
        < <(find "$appdir/usr/lib" -name '*.so*' -type f -print0)
    carried+=("$loaders"/*.so "$share"/glib-2.0/schemas/org.gtk.gtk4.*.gschema.xml)
    [ ! -d "$backends" ] || carried+=("$backends"/*.so)
    [ ! -e "$adwaita/index.theme" ] || carried+=("$adwaita/index.theme")
    carried+=("$(pkg-config --variable=prefix gtksourceview-5)/share/gtksourceview-5")
    bundle_notices "$appdir" "${carried[@]}"
    (
        cd "$work"
        APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 LINUXDEPLOY_OUTPUT_VERSION=$version \
            "$linuxdeploy" "${deploy_args[@]}" --output appimage
    )
    local image
    image=$(find "$work" -maxdepth 1 -name '*.AppImage' | head -n 1)
    local name=indiEdit_${base_version}_amd64.AppImage
    mv "$image" "$out/$name"
    built+=("$out/$name  (run: chmod +x it, then open it)")
}

for format in "${formats[@]}"; do
    "build_$format"
done
echo
echo "Built:"
printf '  %s\n' "${built[@]}"
