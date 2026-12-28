# The tools needed to test Kraken on Linux. The source is mounted when it runs,
# so this only has to be built again when the tools change.
FROM rust:1.93-slim-trixie

RUN apt-get update \
    && apt-get install -y --no-install-recommends clang libclang-rt-19-dev llvm python3 valgrind libc6-dbg git curl \
    && rm -rf /var/lib/apt/lists/* \
    && rustup component add clippy

# Compiled test programs should not run as root.
RUN useradd --create-home kraken && install -d -o kraken /target
USER kraken

ENV CARGO_TARGET_DIR=/target CARGO_NET_OFFLINE=true
WORKDIR /src
