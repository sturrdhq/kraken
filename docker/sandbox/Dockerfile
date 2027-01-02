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
    && apt-get install -y --no-install-recommends clang git libc6-dev \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/kraken /usr/local/bin/kraken
COPY docker/sandbox /opt/sandbox
# Building SQLite and AWS-LC takes minutes, and a job has 10 seconds. So this keeps them where `kraken` looks for
# finished libraries, and also libdeflate for `std/compress`.
RUN mkdir /tmp/libraries \
    && XDG_CACHE_HOME=/tmp/libraries kraken build /opt/sandbox/libraries.kr -o /tmp/libraries/program \
    && install -D -m 644 -t /usr/local/lib/kraken \
        /tmp/libraries/kraken/sqlite3-*.o /tmp/libraries/kraken/libawslc-*.a \
        /tmp/libraries/kraken/libdeflate-*.o \
    && rm -r /tmp/libraries
RUN clang -std=c11 -O2 -Wall -Wextra -Werror -o /usr/local/bin/sandbox /opt/sandbox/sandbox.c \
    && for name in launcher ask-launcher; do \
        clang -std=c11 -O2 -Wall -Wextra -Werror -fstack-protector-strong -D_FORTIFY_SOURCE=2 -Wl,-z,relro,-z,now \
            -o /usr/local/bin/$name /opt/sandbox/$name.c || exit 1; \
    done
CMD ["/opt/sandbox/test.sh"]
