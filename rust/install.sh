#!/usr/bin/env bash
# Per-user side-by-side installation. Never replace an existing Python release.
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd)
prefix=${PREFIX:-$HOME/.local/opt/server-ime-rust}
version=@VERSION@
target="$prefix/versions/$version"
verify_tree() {
    [[ -d "$1" && ! -L "$1" && -f "$1/bin/server-ime" && ! -L "$1/bin/server-ime" ]] || return 1
    [[ $(readlink "$1/bin/server-ime-engine") = server-ime ]] || return 1
    (cd "$1" && sha256sum --quiet --check SHA256SUMS)
}
if [ "${1:-}" = "--verify" ]; then
    [[ $(readlink "$prefix/current") = "versions/$version" ]]
    for name in server-ime server-ime-engine; do
        [[ $(readlink "$prefix/bin/$name") = "../current/bin/$name" ]]
    done
    cmp "$here/payload/SHA256SUMS" "$target/SHA256SUMS"
    verify_tree "$target"
    "$prefix/bin/server-ime" --version
    exit 0
fi
if [ $# -ne 0 ]; then echo 'Use ./install.sh or ./install.sh --verify' >&2; exit 1; fi
for tool in ibus-daemon dbus-daemon; do command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 1; }; done
verify_tree "$here/payload"
"$here/payload/bin/server-ime" --version
mkdir -p "$prefix/versions" "$prefix/bin"
if [[ -e "$prefix/current" || -L "$prefix/current" ]]; then
    [[ $(readlink "$prefix/current") =~ ^versions/[[:alnum:]][[:alnum:]._-]*$ ]] || {
        echo "Unmanaged file at $prefix/current" >&2; exit 1
    }
fi
for name in server-ime server-ime-engine; do
    file="$prefix/bin/$name"
    if [[ -e "$file" || -L "$file" ]]; then
        [[ $(readlink "$file") = "../current/bin/$name" ]] || { echo "Unmanaged file at $file" >&2; exit 1; }
    fi
done
if [[ -e "$target" || -L "$target" ]]; then
    cmp "$here/payload/SHA256SUMS" "$target/SHA256SUMS"
    verify_tree "$target"
else
    stage=$(mktemp -d "$prefix/versions/.new.XXXXXXXX")
    cp -a "$here/payload/." "$stage/"
    verify_tree "$stage"
    mv -T "$stage" "$target"
fi
# Test both dictionary loading and executable relocation before switching.
SERVER_IME_CONFIG="$target/.installer-check.json" "$target/bin/server-ime" decode nihao >/dev/null
ln -s "versions/$version" "$prefix/.current.$$"
mv -Tf "$prefix/.current.$$" "$prefix/current"
for name in server-ime server-ime-engine; do
    if [[ ! -L "$prefix/bin/$name" ]]; then ln -s "../current/bin/$name" "$prefix/bin/$name"; fi
done
echo "Installed $prefix/bin/server-ime"
echo "The current desktop session has not been changed."
