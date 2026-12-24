#!/bin/sh
# Prepares the Kraken extension for Zed in `target/zed-extension`.
#
# Zed downloads the grammar with git. This repository doesn't have a public address yet, so the
# copy points Zed to this folder and to the current commit.
set -e
here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
commit=$(git -C "$repo" rev-parse HEAD)
out="$repo/target/zed-extension"

if ! git -C "$repo" diff --quiet HEAD -- editors/zed/tree-sitter-kraken; then
    echo "note: the grammar has changes that aren't committed, so Zed won't get them"
fi

mkdir -p "$out"
rm -rf "$out/src" "$out/languages"
cp -R "$here/src" "$here/languages" "$here/Cargo.toml" "$here/Cargo.lock" "$out"
sed -e "s|KRAKEN_REPOSITORY|file://$repo|" -e "s|KRAKEN_COMMIT|$commit|" \
    "$here/extension.toml" > "$out/extension.toml"

echo "In Zed, run \`zed: install dev extension\` and choose this folder:"
echo "$out"
