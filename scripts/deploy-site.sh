#!/usr/bin/env bash
# Puts the website with the docs and the playground on Pier.
#
#   scripts/deploy-site.sh             a preview
#   scripts/deploy-site.sh --prod      production
#   scripts/deploy-site.sh --probe     a preview that only attacks the sandbox. Read the results with:
#                                      pier logs kraken --runtime --once --limit 500
#   scripts/deploy-site.sh --folder    only makes the folder, and says where it is
#
# Only deploy with Jeremiah's approval. It needs Rust, `pier login`, and what scripts/build-downloads.sh needs.
set -eu
cd "$(dirname "$0")/.."

project=${PIER_PROJECT:-kraken}
target=x86_64-unknown-linux-musl
stage=site
prod=
case ${1:-} in
    "" | --folder) ;;
    --prod) prod=--prod ;;
    --probe) stage=probe ;;
    *)
        sed -n '2,/^set /s/^# \{0,1\}//p' "$0" >&2
        exit 2
        ;;
esac

# Everybody can look up later what is online, and nothing goes there that nobody has reviewed.
changed=$(git status --porcelain -- Cargo.toml Cargo.lock src stdlib server site docs docker scripts ':!*__pycache__*')
if [ -n "$changed" ]; then
    echo "error: commit this first:" >&2
    echo "$changed" >&2
    exit 1
fi
echo "commit $(git rev-parse --short HEAD)"

python3 -B scripts/build-docs.py --check
if [ $stage = probe ]; then
    scripts/build-downloads.sh linux-x64
else
    scripts/build-downloads.sh
fi

folder=$(mktemp -d)
[ "${1:-}" = --folder ] || trap 'rm -rf "$folder"' EXIT
cp "target/$target/release/kraken" docker/pier-probe/probe.sh "$folder/"
mkdir "$folder/sandbox"
cp docker/sandbox/{sandbox.c,attack.c,test.sh,libraries.kr} "$folder/sandbox/"
cp -R server site docs "$folder/"
mkdir "$folder/download"
cp scripts/install.sh target/downloads/kraken-*.tar.gz{,.sha256} "$folder/download/"
# Pier builds the last stage of the file.
if [ $stage = probe ]; then
    sed '/^FROM base AS site$/,$d' docker/site/Dockerfile >"$folder/Dockerfile"
else
    cp docker/site/Dockerfile "$folder/"
fi

if [ "${1:-}" = --folder ]; then
    echo "$folder"
    exit
fi
# shellcheck disable=SC2086 # no word at all without --prod
pier deploy "$folder" --project "$project" --create --plain $prod
