#!/usr/bin/env bash
# Builds the playground sandbox and attacks it in local Docker, with the same
# container settings that Pier gives an app: 1 GB of memory, 512 processes, no
# new privileges and Docker's normal limits. It never contacts Pier.
set -eu
cd "$(dirname "$0")/.."

if ! docker info >/dev/null 2>&1; then
    echo "Docker is not running. Start it and try again." >&2
    exit 1
fi
docker build --quiet -f docker/sandbox/Dockerfile -t kraken-sandbox . >/dev/null
docker run --rm --init --memory 1g --pids-limit 512 --security-opt no-new-privileges \
    kraken-sandbox "$@"
