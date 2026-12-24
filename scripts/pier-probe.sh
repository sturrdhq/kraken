#!/usr/bin/env bash
# Tests the playground sandbox on a real Pier server, once.
#
#   scripts/pier-probe.sh             build the probe and run it in local Docker
#   scripts/pier-probe.sh --deploy    deploy it to Pier, as a new project
#
# Only deploy with Jeremiah's approval. Afterwards, read the results and delete
# the project:
#
#   pier logs kraken-sandbox-probe --runtime --once --limit 500
#   pier delete kraken-sandbox-probe --yes
set -eu
cd "$(dirname "$0")/.."

project=kraken-sandbox-probe
case ${1:-} in
    "" | --deploy) ;;
    *)
        sed -n '2,/^set /s/^# \{0,1\}//p' "$0" >&2
        exit 2
        ;;
esac

folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
cp docker/pier-probe/Dockerfile docker/pier-probe/probe.sh "$folder/"
mkdir "$folder/sandbox"
cp docker/sandbox/sandbox.c docker/sandbox/attack.c docker/sandbox/test.sh "$folder/sandbox/"
for pair in arm64:aarch64 amd64:x86_64; do
    image=kraken-build:${pair%:*}
    docker build --quiet --platform "linux/${pair%:*}" --target build \
        -f docker/sandbox/Dockerfile -t "$image" . >/dev/null
    docker run --rm --platform "linux/${pair%:*}" "$image" cat target/release/kraken \
        >"$folder/kraken-${pair#*:}"
done

if [ "${1:-}" = --deploy ]; then
    if pier deployments "$project" >/dev/null 2>&1; then
        echo "The project $project already exists on Pier. Look at it, and delete it first." >&2
        exit 1
    fi
    pier deploy "$folder" --project "$project" --create --plain
    exit
fi

# The same settings as Pier: see StartWithOptions in Pier's internal/apphost/docker.go.
docker build --quiet -t kraken-pier-probe "$folder" >/dev/null
docker run --rm --name kraken-pier-probe --memory 1g --pids-limit 512 \
    --security-opt no-new-privileges -e PORT=8080 -p 127.0.0.1::8080 kraken-pier-probe
