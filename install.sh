#!/bin/sh
# Installs the latest Orbit release:
#   curl -fsSL https://orbit-editor.pages.dev/install.sh | sh
# The binary goes to ~/.local/bin and its runtime to ~/.local/share/orbit
# (where orbit looks for it). Settings:
#   ORBIT_PREFIX=/usr/local   install somewhere else (prefix/bin, prefix/share)
#   ORBIT_VERSION=v0.5.0      a given release instead of the latest
set -eu

repo="https://github.com/lubabs770/orbit"
prefix="${ORBIT_PREFIX:-$HOME/.local}"

fail() { echo "orbit install: $*" >&2; exit 1; }

case "$(uname -s)/$(uname -m)" in
  Linux/x86_64 | Linux/amd64) target=x86_64-unknown-linux-musl ;;
  Linux/aarch64 | Linux/arm64) target=aarch64-unknown-linux-musl ;;
  Darwin/arm64) target=aarch64-apple-darwin ;;
  *) fail "no build for $(uname -s) $(uname -m) yet; build from source: $repo#install-from-source" ;;
esac
target="${ORBIT_TARGET:-$target}"

command -v curl >/dev/null || fail "needs curl"
command -v tar >/dev/null || fail "needs tar"

version="${ORBIT_VERSION:-}"
if [ -z "$version" ]; then
  # the latest release's page redirects to .../releases/tag/vX.Y.Z
  url=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$repo/releases/latest") ||
    fail "couldn't reach GitHub"
  version="${url##*/}"
  case "$version" in v*) ;; *) fail "no release found at $repo/releases" ;; esac
fi

name="orbit-$version-$target"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "Downloading Orbit $version for $target"
if ! curl -fSL --progress-bar "$repo/releases/download/$version/$name.tar.gz" -o "$tmp/orbit.tar.gz"; then
  # releases before the static builds have only the glibc one
  [ "$target" = x86_64-unknown-linux-musl ] && [ -z "${ORBIT_TARGET:-}" ] ||
    fail "$version has no build for $target yet; see $repo/releases"
  target=x86_64-unknown-linux-gnu
  name="orbit-$version-$target"
  echo "No static build in $version; trying $target"
  curl -fSL --progress-bar "$repo/releases/download/$version/$name.tar.gz" -o "$tmp/orbit.tar.gz" ||
    fail "$version has no build for $target yet; see $repo/releases"
fi
tar -xzf "$tmp/orbit.tar.gz" -C "$tmp"
[ -x "$tmp/$name/orbit" ] || fail "the download didn't contain orbit"

mkdir -p "$prefix/bin" "$prefix/share/orbit"
rm -rf "$prefix/share/orbit/runtime"
cp -R "$tmp/$name/runtime" "$prefix/share/orbit/runtime"
# replace, not overwrite: a running orbit keeps its old file
rm -f "$prefix/bin/orbit"
cp "$tmp/$name/orbit" "$prefix/bin/orbit"
chmod +x "$prefix/bin/orbit"

echo "Installed $prefix/bin/orbit"
case ":$PATH:" in
  *":$prefix/bin:"*) echo "Run: orbit" ;;
  *) echo "Add $prefix/bin to your PATH, e.g.: echo 'export PATH=\"$prefix/bin:\$PATH\"' >> ~/.profile" ;;
esac
