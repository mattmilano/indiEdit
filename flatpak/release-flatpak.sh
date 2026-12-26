#!/bin/bash
# Build, test and publish indiEdit's Flatpak to the Indomitus Group repository.
#
#   ./release-flatpak.sh               build, let you try it, then publish if you say yes
#   ./release-flatpak.sh --no-publish  build and try it only
#   ./release-flatpak.sh --file FILE   try and publish a .flatpak already built, by
#                                      GitHub say (Actions > Flatpak > Artifacts)
#
# The version comes from meson.build, so there's nothing to edit here. This is
# the script of Indomitus Group's other applications, but for what is built:
# they repackage their .deb, and indiEdit is built from this source tree.
#
# Before running it: set the version in meson.build and Cargo.toml, add a
# <release> to data/com.indomitusgroup.indiedit.metainfo.xml.in, and commit.
# The script checks that.
set -euo pipefail

SERVER="${SERVER:-indomitus}"                      # the ssh name of the server
PUBLISH="${PUBLISH:-/opt/publish-flatpak.sh}"      # the publish script on it
REPO_URL="${REPO_URL:-https://downloads.indomitusgroup.com/flatpak/indomitus.flatpakrepo}"
REMOTE=indomitus
BRANCH=stable                                      # the branch IndomitusOS installs from
WORK="${WORK:-$HOME/flatpak-build}"                # kept outside git
APP=com.indomitusgroup.indiedit
PRODUCT=indiEdit

say()  { printf '\n\033[1m%s\033[0m\n' "$*"; }
ok()   { printf '  ok    %s\n' "$*"; }
note() { printf '  note  %s\n' "$*"; }
die()  { printf '\nStopped: %s\n' "$*" >&2; exit 1; }
ask()  { local a; read -r -p "$1 [y/N] " a || a=""; [[ "$a" == [yY] || "$a" == [yY][eE][sS] ]]; }

DO_PUBLISH=1
FILE=
while [[ $# -gt 0 ]]; do
    case "$1" in
        --no-publish) DO_PUBLISH=0 ;;
        --file) [[ -f "${2:-}" ]] || die "--file needs a .flatpak file."; FILE="$(realpath "$2")"; shift ;;
        -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
        *) die "unknown option '$1' (try --help)" ;;
    esac
    shift
done

for tool in flatpak git python3 ssh scp; do
    command -v "$tool" >/dev/null || die "$tool isn't installed."
done

# --- What are we releasing? -------------------------------------------------
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT="$(dirname "$HERE")"
MANIFEST="$HERE/$APP.yml"
VERSION="$(sed -nE "s/^ *version: *'([^']*)'.*/\1/p" "$PROJECT/meson.build" | head -n1)"
[[ -n "$VERSION" ]] || die "no version in meson.build."
say "$PRODUCT $VERSION  ($APP)"

# --- Checks -----------------------------------------------------------------
say "Checking"

grep -qE "^version *= *\"$VERSION\"" "$PROJECT/Cargo.toml" || die "Cargo.toml's version isn't meson.build's, $VERSION."
python3 - "$PROJECT/data/$APP.metainfo.xml.in" "$VERSION" <<'PY' || die "add <release version=\"$VERSION\" date=\"$(date +%F)\"> to data/$APP.metainfo.xml.in. Software centers show the version from there."
import sys, xml.etree.ElementTree as ET
sys.exit(sys.argv[2] not in [r.get("version") for r in ET.parse(sys.argv[1]).iter("release")])
PY
ok "$VERSION is listed in the metainfo file"

if [[ -z "$FILE" ]]; then
    # Flatpak Builder itself: the Flatpak from Flathub, or a regular package if that's all there is.
    if flatpak info org.flatpak.Builder >/dev/null 2>&1; then
        BUILDER=(flatpak run org.flatpak.Builder); BUILDER_NAME="Flatpak Builder (from Flathub)"
    elif command -v flatpak-builder >/dev/null; then
        BUILDER=(flatpak-builder); BUILDER_NAME="flatpak-builder (system package)"
    else
        die "Flatpak Builder isn't installed. Install it with:
  flatpak install flathub org.flatpak.Builder"
    fi
    ok "building with $BUILDER_NAME"

    commit="$(git -C "$PROJECT" rev-parse --short=7 HEAD)"
    if [[ -n "$(git -C "$PROJECT" status --porcelain)" ]]; then
        note "there are changes that aren't committed, and they would be built too:"
        git -C "$PROJECT" status --short | head -n 5 | sed 's/^/          /'
        ask "  Build them anyway?" || die "commit or undo them, then run this again."
    else
        ok "everything is committed ($commit)"
    fi
fi

# indiEdit is one program at a time: with it open, the new one would only
# hand over to it, and close.
while pgrep -u "$(id -u)" -x indiedit >/dev/null; do
    note "indiEdit is open. Close it, so that the new one can be tried."
    ask "  Closed?" || die "close indiEdit, then run this again."
done

# The version people can install right now (empty if there isn't one).
published_version() {
    flatpak remote-add --user --if-not-exists "$REMOTE" "$REPO_URL" >/dev/null 2>&1 || return 0
    flatpak update --user --appstream "$REMOTE" >/dev/null 2>&1 || true
    flatpak remote-ls --user "$REMOTE" --app --columns=application,branch,version 2>/dev/null \
        | awk -v a="$APP" -v b="$BRANCH" '$1==a && $2==b {print ($3==""?"unknown":$3); exit}'
}
if [[ $DO_PUBLISH -eq 1 ]]; then
    current="$(published_version)"
    if [[ -z "$current" ]]; then
        note "not in the repository yet: this will be its first release"
    elif [[ "$current" == "$VERSION" ]]; then
        note "$VERSION is already published. Two different builds shouldn't share a version number."
        ask "  Replace it anyway?" || die "raise the version first (meson.build, Cargo.toml, metainfo)."
    else
        ok "published now: $current"
    fi
fi

# --- Build ------------------------------------------------------------------
BUILD="$WORK/$APP"
mkdir -p "$BUILD"
cd "$BUILD"
if [[ -z "$FILE" ]]; then
    say "Building the Flatpak"
    flatpak remotes --user --columns=name | grep -qx flathub \
        || flatpak remote-add --user flathub https://dl.flathub.org/repo/flathub.flatpakrepo
    "${BUILDER[@]}" --user --install --force-clean --default-branch="$BRANCH" --install-deps-from=flathub \
        --state-dir="$BUILD/state" --repo="$BUILD/repo" "$BUILD/build" "$MANIFEST"
    ok "built, and installed on this computer"
    bundle="$BUILD/$PRODUCT-$VERSION.flatpak"
else
    say "Installing $(basename "$FILE")"
    flatpak install --user -y --noninteractive --reinstall "$FILE"
    bundle="$FILE"
fi
installed="$(flatpak info --user "$APP//$BRANCH" | sed -nE 's/^ *Version: *//p')"
[[ "$installed" == "$VERSION" ]] || die "that is version ${installed:-unknown}, but meson.build says $VERSION."

# --- Try it -----------------------------------------------------------------
say "Try it"
echo "  Opening $PRODUCT from the Flatpak. Use it for a minute, especially a build and"
echo "  a terminal, then close it."
flatpak run --user --branch="$BRANCH" "$APP" || note "$PRODUCT closed with an error (see above)"

if [[ $DO_PUBLISH -eq 0 ]]; then
    say "Done. Nothing was published."
    exit 0
fi
echo
ask "Did it work? Publish $PRODUCT $VERSION for everyone?" || die "nothing was published."

# --- Publish ----------------------------------------------------------------
say "Publishing"
if [[ -z "$FILE" ]]; then
    flatpak build-bundle repo "$bundle" "$APP" "$BRANCH" \
        --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo
fi
upload="$PRODUCT-$VERSION.flatpak"
scp "$bundle" "$SERVER:$upload"
# -t so sudo can ask for your password. The uploaded copy is removed once it's in the repository.
ssh -t "$SERVER" "sudo $PUBLISH \"\$HOME/$upload\" && rm -f \"\$HOME/$upload\""

say "Checking the repository"
current="$(published_version)"
[[ "$current" == "$VERSION" ]] || die "it was uploaded, but the repository offers '${current:-nothing}' instead of $VERSION.
Look at what the publish script printed above."
ok "$PRODUCT $VERSION is live"
echo
echo "  People install it with:"
echo "    flatpak remote-add --if-not-exists $REMOTE $REPO_URL"
echo "    flatpak install $REMOTE $APP"
