#!/bin/sh
# Installs the latest prebuilt trug into ${TRUG_INSTALL_DIR:-$HOME/.local/bin}.
#
#   curl -fsSL https://udoprog.github.io/trug/install.sh | sh
#
# TRUG_VERSION pins a release (e.g. 0.1.5 or its tag, trug-0.1.5) instead of
# the latest. Releases are tagged trug-<version>; older ones, <version>.
# Windows is not supported by this script; download the zip from the releases.

set -eu

repo="udoprog/trug"
api="https://api.github.com/repos/$repo/releases"

say() {
    printf '%s\n' "trug-install: $*"
}

die() {
    printf '%s\n' "trug-install: error: $*" >&2
    exit 1
}

# Prints the <arch>-<os> pair for this machine, or fails.
detect_platform() {
    os=$(uname -s)
    machine=$(uname -m)

    case "$os" in
    Linux) os=linux ;;
    Darwin) os=macos ;;
    MINGW* | MSYS* | CYGWIN*) die "this script does not support Windows; use the zip from https://github.com/$repo/releases" ;;
    *) die "no prebuilt trug for $machine-$os" ;;
    esac

    case "$machine" in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) die "no prebuilt trug for $machine-$os" ;;
    esac

    # The platforms releases are built for.
    case "$arch-$os" in
    x86_64-linux | aarch64-macos) ;;
    *) die "no prebuilt trug for $arch-$os" ;;
    esac

    printf '%s\n' "$arch-$os"
}

# Reads a URL to stdout, or to the file given as the second argument.
fetch() {
    if command -v curl >/dev/null 2>&1; then
        if [ $# -gt 1 ]; then
            curl -fsSL -o "$2" "$1"
        else
            curl -fsSL "$1"
        fi
    elif command -v wget >/dev/null 2>&1; then
        if [ $# -gt 1 ]; then
            wget -q -O "$2" "$1"
        else
            wget -q -O - "$1"
        fi
    else
        die "need curl or wget"
    fi
}

# Picks the first trug download URL ending in -<platform>.tar.gz from release
# JSON on stdin, from a trug-<version> or bare <version> tag, so other
# packages' releases in the list (such as trug-module-*) are skipped.
pick_asset() {
    grep -o '"browser_download_url": *"[^"]*"' |
        sed 's/^[^:]*: *"//; s/"$//' |
        grep -e "/download/\\(trug-\\)\\{0,1\\}v\\{0,1\\}[0-9][^/]*/trug-[^/]*-$1\\.tar\\.gz\$" |
        head -n 1
}

# main
command -v tar >/dev/null 2>&1 || die "need tar"

platform=$(detect_platform)
dir=${TRUG_INSTALL_DIR:-$HOME/.local/bin}

say "looking up release ${TRUG_VERSION:-latest}"
case "${TRUG_VERSION:-}" in
"")
    # Newest first; the latest release may be another package's.
    release_url="$api?per_page=100"
    release=$(fetch "$release_url") || die "could not read $release_url"
    ;;
trug-*)
    release_url="$api/tags/$TRUG_VERSION"
    release=$(fetch "$release_url") || die "could not read $release_url"
    ;;
*)
    # A bare version: trug-<version>, else a legacy <version> tag.
    release_url="$api/tags/trug-$TRUG_VERSION"
    release=$(fetch "$release_url" 2>/dev/null) || {
        release_url="$api/tags/$TRUG_VERSION"
        release=$(fetch "$release_url") || die "could not read $release_url"
    }
    ;;
esac
url=$(printf '%s\n' "$release" | pick_asset "$platform") || true
[ -n "$url" ] || die "no prebuilt trug for $platform in release ${TRUG_VERSION:-latest}"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

say "downloading $url"
fetch "$url" "$tmp/trug.tar.gz" || die "download failed"
tar -xzf "$tmp/trug.tar.gz" -C "$tmp" trug || die "archive has no trug binary"

mkdir -p "$dir"
mv "$tmp/trug" "$dir/trug"
chmod +x "$dir/trug"
say "installed $dir/trug"

case ":$PATH:" in
*":$dir:"*) ;;
*) say "warning: $dir is not on your PATH; add it to your shell profile" ;;
esac
