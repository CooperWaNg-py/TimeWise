#!/bin/sh
# Build dependencies for TimeWise (Tauri 2 / WebKitGTK 4.1) on Debian/Ubuntu
# (apt) and Fedora (dnf). Extra package names may be passed as arguments.
# Runs as root in distro containers, through sudo on GitHub's Ubuntu runners.
set -eu

SUDO=""
[ "$(id -u)" -eq 0 ] || SUDO="sudo"

if command -v apt-get >/dev/null 2>&1; then
    export DEBIAN_FRONTEND=noninteractive
    $SUDO apt-get update
    $SUDO apt-get install -y --no-install-recommends \
        build-essential pkg-config curl ca-certificates git file tar xz-utils zstd \
        libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev patchelf \
        "$@"
elif command -v dnf >/dev/null 2>&1; then
    $SUDO dnf install -y \
        gcc gcc-c++ make pkgconf-pkg-config curl ca-certificates git file tar xz zstd \
        webkit2gtk4.1-devel libayatana-appindicator-gtk3-devel librsvg2-devel \
        "$@"
else
    echo "unsupported distribution: neither apt-get nor dnf found" >&2
    exit 1
fi
