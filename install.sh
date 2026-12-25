#!/bin/sh
# Installs DeskHawk on macOS or Linux from a GitHub release.
#
# It downloads the archive for this system and SHA256SUMS.txt, checks the
# archive against the checksum, and copies `deskhawk` and `deskhawk-pilot`
# into ~/.local/bin. It changes nothing else and needs no root.
#
# Usage:  sh install.sh [VERSION]
#   VERSION               a release such as 0.2.2; the latest when left out
#   DESKHAWK_VERSION      the same, used when VERSION is left out
#   DESKHAWK_INSTALL_DIR  the folder to install into instead of ~/.local/bin
set -eu

repo="zakky8/deskhawk"
version="${1:-${DESKHAWK_VERSION:-}}"
dir="${DESKHAWK_INSTALL_DIR:-$HOME/.local/bin}"

fail() {
    echo "deskhawk install: $1" >&2
    exit 1
}

case "$(uname -s)" in
    Darwin) os=macos ;;
    Linux) os=linux ;;
    *) fail "this script covers macOS and Linux; on Windows use install.ps1" ;;
esac
case "$(uname -m)" in
    arm64 | aarch64) arch=arm64 ;;
    x86_64 | amd64) arch=x64 ;;
    *) fail "no release is built for $(uname -m)" ;;
esac
if [ "$os-$arch" = "linux-arm64" ]; then
    fail "no release is built for Linux on arm64; build from source with cargo"
fi

if [ -z "$version" ]; then
    # The page of the latest release redirects to its tag.
    latest=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$repo/releases/latest")
    version="${latest##*/tag/}"
fi
version="${version#v}"
case "$version" in
    "" | *[!0-9A-Za-z.+-]*) fail "cannot tell which release to install; pass a version such as 0.2.2" ;;
esac

name="deskhawk-$version-$os-$arch"
base="https://github.com/$repo/releases/download/v$version"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "Downloading $name.tar.gz"
curl -fsSL -o "$tmp/$name.tar.gz" "$base/$name.tar.gz" || fail "cannot download $base/$name.tar.gz"
curl -fsSL -o "$tmp/SHA256SUMS.txt" "$base/SHA256SUMS.txt" || fail "cannot download the checksums"

want=$(awk -v file="$name.tar.gz" '$2 == file { print $1 }' "$tmp/SHA256SUMS.txt")
if command -v sha256sum > /dev/null 2>&1; then
    got=$(sha256sum "$tmp/$name.tar.gz" | awk '{ print $1 }')
else
    got=$(shasum -a 256 "$tmp/$name.tar.gz" | awk '{ print $1 }')
fi
if [ -z "$want" ] || [ "$want" != "$got" ]; then
    fail "the download does not match its checksum; nothing was installed"
fi
echo "Checksum matches"

tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
mkdir -p "$dir"
for program in deskhawk deskhawk-pilot; do
    cp "$tmp/$name/$program" "$dir/$program.new"
    chmod 755 "$dir/$program.new"
    mv -f "$dir/$program.new" "$dir/$program"
done

echo "DeskHawk $version is installed in $dir"
case ":$PATH:" in
    *":$dir:"*) ;;
    *) echo "Add $dir to your PATH to run it as 'deskhawk'." ;;
esac
# The demo came with 0.2.0.
case "$version" in
    0.0.* | 0.1.*)
        echo "Next: 'deskhawk status', then 'deskhawk skill --install claude' (or codex)."
        ;;
    *)
        echo "Next: 'deskhawk --fake demo' works out a small sum on a pretend desktop. The real demo runs on Windows only."
        echo "Then: 'deskhawk skill --install claude' (or codex)."
        ;;
esac
