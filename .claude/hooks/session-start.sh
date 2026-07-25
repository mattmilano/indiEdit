#!/bin/bash
#
# SessionStart hook for Claude Code on the web.
#
# indiText is a GTK4 application, so it cannot be compiled without the GTK
# development libraries. Remote containers start from a fresh clone with none of
# them installed, which means `cargo build`, `cargo test`, and `cargo clippy`
# all fail until they are. This hook installs them and warms the build.
#
set -euo pipefail

# Local machines already have a working dev setup; only fix up remote containers.
if [ "${CLAUDE_CODE_REMOTE:-}" != "true" ]; then
  exit 0
fi

SUDO=""
if [ "$(id -u)" -ne 0 ]; then
  SUDO="sudo"
fi

# Build dependencies from the README, plus xvfb so the GUI can be launched
# headlessly to smoke-test changes. gettext and desktop-file-utils are only
# needed by `meson setup`, which configures the translations and the desktop
# entry, but a cargo-only build works without them.
PACKAGES="libgtk-4-dev libgtksourceview-5-dev libvte-2.91-gtk4-dev meson xvfb \
  gettext desktop-file-utils"

# Idempotent: skip the apt work entirely when everything is already present, so
# resume/clear/compact sessions start immediately.
needs_install=0
for module in gtk4 gtksourceview-5 vte-2.91-gtk4; do
  pkg-config --exists "$module" 2>/dev/null || needs_install=1
done
for tool in meson xvfb-run msgfmt update-desktop-database; do
  command -v "$tool" >/dev/null 2>&1 || needs_install=1
done

if [ "$needs_install" -eq 1 ]; then
  echo "Installing GTK4 build dependencies..."
  # Several third-party PPAs baked into the base image are unreachable behind
  # the network proxy, which makes apt-get update exit non-zero even though the
  # main Ubuntu archive refreshes correctly. Don't let that abort the hook, and
  # keep its warnings out of the session log.
  $SUDO apt-get update -qq >/dev/null 2>&1 || true
  # Set the frontend via `env` rather than an inline assignment: $SUDO is empty
  # when already root, and bash only treats a leading VAR=value as an
  # assignment at parse time, so it would be run as a command name instead.
  $SUDO env DEBIAN_FRONTEND=noninteractive apt-get install -y \
    --no-install-recommends $PACKAGES
else
  echo "GTK4 build dependencies already present."
fi

# Warm the build. Cargo.lock is not committed, so a fresh container has to
# resolve and compile every dependency (the gtk4 bindings take a while). Doing
# it here means tests and clippy are instant once the session starts, and the
# result is captured in the cached container state.
cd "${CLAUDE_PROJECT_DIR:-$(dirname "$0")/../..}"

echo "Warming the cargo build..."
# The build is an optimisation, not a hard requirement, so a failure here must
# not stop the session from starting. Keep the (very noisy) output in a log and
# surface only what matters.
build_log="$(mktemp)"
if cargo build --bin inditext >"$build_log" 2>&1; then
  echo "Build ready. Run tests with: cargo test --bin inditext"
else
  echo "warning: initial cargo build failed; last lines follow"
  tail -20 "$build_log"
fi
rm -f "$build_log"
