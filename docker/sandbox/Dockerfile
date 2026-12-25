# The two-stage playground sandbox. Build it from the top folder:
#
#   docker build -f docker/sandbox/Dockerfile -t kraken-sandbox .
#
# This has no server. It only has the compiler, the sandbox and its tests.
FROM rust:1.93-slim-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
COPY stdlib ./stdlib
RUN cargo build --release --locked

FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends clang libc6-dev \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/kraken /usr/local/bin/kraken
COPY docker/sandbox /opt/sandbox
RUN clang -std=c11 -O2 -Wall -Wextra -Werror -o /usr/local/bin/sandbox /opt/sandbox/sandbox.c
CMD ["/opt/sandbox/test.sh"]
