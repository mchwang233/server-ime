#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build locally or create an offline runtime and source distribution.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
if ! command -v cargo >/dev/null && test -x engine/build/rust-toolchain/bin/cargo; then
    export PATH="$root/engine/build/rust-toolchain/bin:$PATH"
    export CARGO_HOME="$root/engine/build/cargo-home"
fi
export CARGO_TARGET_DIR="$root/rust/target"
# Keep local checkout and dependency cache paths out of panic locations.
# rustc tries prefix mappings in reverse order. Map the registry layout to
# the same directory as the vendored crates in our offline source archive.
if [[ -z ${CARGO_ENCODED_RUSTFLAGS+x} ]]; then
    read -r -a flags <<< "${RUSTFLAGS:-}"
    printf -v CARGO_ENCODED_RUSTFLAGS '%s\037' "${flags[@]}"
    CARGO_ENCODED_RUSTFLAGS=${CARGO_ENCODED_RUSTFLAGS%$'\037'}
fi
CARGO_ENCODED_RUSTFLAGS+=${CARGO_ENCODED_RUSTFLAGS:+$'\037'}"--remap-path-prefix=$root=/server-ime"
for registry in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*; do
    [[ -d "$registry" ]] || continue
    CARGO_ENCODED_RUSTFLAGS+=$'\037'"--remap-path-prefix=$registry=/server-ime/vendor-rust"
done
export CARGO_ENCODED_RUSTFLAGS
manifest=rust/Cargo.toml
case "${1:-}" in
    --test) exec cargo test --locked --release --manifest-path "$manifest";;
    --package|"") ;;
    *) echo 'Use rust/build.sh [--test|--package [out-dir]]' >&2; exit 1;;
esac
cargo build --locked --release --manifest-path "$manifest"
binary=$CARGO_TARGET_DIR/release/server-ime
ln -sfn server-ime "$CARGO_TARGET_DIR/release/server-ime-engine"
if [ "${1:-}" != --package ]; then
    "$binary" --version
    exit 0
fi
version=$("$binary" --version | cut -d' ' -f2)
out=${2:-delivery/build/rust-preview6}
mkdir -p "$out"/{el9,dist}
out=$(cd "$out" && pwd)
work=$(mktemp -d "$out/assembly.XXXXXXXX")
name=server-ime-el9-$version
source=server-ime-$version-sources
payload="$work/$name/payload"
src="$work/$source"
mkdir -p "$src"/{.cargo,rust} "$payload"/{bin,licenses}
# Vendor registry dependencies for network-free Cargo tests and release builds.
if [[ -d vendor-rust && -f .cargo/config.toml ]]; then
    cp -a vendor-rust "$src/"
else
    cargo vendor --locked --offline --versioned-dirs --manifest-path "$manifest" "$src/vendor-rust" >/dev/null
fi
cat >"$src/.cargo/config.toml" <<'TOML'
[source.crates-io]
replace-with = "packaged"
[source.packaged]
directory = "vendor-rust"
[net]
offline = true
TOML
for dir in "$src"/vendor-rust/*; do
    crate=${dir##*/}
    dest="$payload/licenses/${crate%-[0-9]*}"
    if [[ -d "$dest" ]]; then dest="$payload/licenses/$crate"; fi
    mkdir -p "$dest"
    find "$dir" -maxdepth 1 -type f \( -iname 'license*' -o -iname 'copying*' -o -iname 'copyright*' \) -exec cp '{}' "$dest/" \;
done
install -m755 "$binary" "$payload/bin/server-ime"
ln -s server-ime "$payload/bin/server-ime-engine"
cp -a --parents engine/vendor/{libime,runtime} engine/data lexicon/{data/base,corpus/eval} platform/server_ime/icons "$payload/"
for tree in "$payload" "$src"; do
    cp -a --parents LICENSE engine/{LICENSE,docs/MIXED-INPUT.md} platform/LICENSE integration/LICENSE \
        lexicon/{SOURCES.md,LICENSE,licenses} \
        interface/{LICENSE,SOURCES.md} delivery/docs/licenses.md "$tree/"
done
cp rust/README.md "$payload/README.md"
sha256sum -c --quiet rust/upstream.sha256
while read -r hash archive; do
    cp --parents "$archive" "$src/"
done < rust/upstream.sha256
cp -a --parents engine/vendor/{libime,runtime} rust/{upstream.sha256,UPSTREAM.md} \
    engine/{data,dependencies.json,vendor.lock.json} lexicon/{data/base,corpus/eval} platform/server_ime/icons \
    engine/native/sime_libime.cpp engine/native/rust/src/{boundaries,embedded,keys}.rs \
    engine/examples/requests.jsonl engine/api-v1.schema.json rust/{Cargo.lock,Cargo.toml,src,build.sh,install.sh,README.md} "$src/"
cp rust/README.md "$src/README.md"
sed "s/@VERSION@/$version/g" rust/install.sh >"$work/$name/install.sh"
chmod +x "$work/$name/install.sh"
cp rust/README.md "$work/$name/README.md"
if find "$payload" -iname '*.py' -o -name '*.pyc' | grep -q .; then
    echo "Unexpected Python files in native payload" >&2; exit 1
fi
(cd "$payload" && find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum >SHA256SUMS)
for dest in "$out/el9/$name" "$out/dist/$source"; do
    base=$(basename "$dest")
    tar -C "$work" --sort=name --mtime="@${SOURCE_DATE_EPOCH:-0}" --owner=0 --group=0 -cf - "$base" | gzip -1n >"$dest.tar.gz.new"
    mv "$dest.tar.gz.new" "$dest.tar.gz"
    (cd "$(dirname "$dest")" && sha256sum "$base.tar.gz" > "$base.tar.gz.sha256")
    echo "$dest.tar.gz"
done
