# The website with the docs and the playground, for Pier. Use scripts/deploy-site.sh, which puts the files in
# place. `kraken` is built beforehand, so that the server does not have to compile Rust.
#
# The builds here use two processor cores, because other apps live on the same server.
FROM debian:trixie-slim AS base
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates clang git libc6-dev \
    && rm -rf /var/lib/apt/lists/*
COPY kraken /usr/local/bin/kraken
COPY sandbox /opt/sandbox
# Building SQLite and AWS-LC takes minutes, and a job has 10 seconds. So this keeps them where `kraken` looks for
# finished libraries, and also libdeflate for `std/compress`.
RUN mkdir /tmp/libraries \
    && XDG_CACHE_HOME=/tmp/libraries taskset -c 0,1 kraken build /opt/sandbox/libraries.kr -o /tmp/libraries/program \
    && install -D -m 644 -t /usr/local/lib/kraken \
        /tmp/libraries/kraken/sqlite3-*.o /tmp/libraries/kraken/libawslc-*.a \
        /tmp/libraries/kraken/libdeflate-*.o \
    && rm -r /tmp/libraries
RUN clang -std=c11 -O2 -Wall -Wextra -Werror -o /usr/local/bin/sandbox /opt/sandbox/sandbox.c \
    && for name in launcher ask-launcher; do \
        clang -std=c11 -O2 -Wall -Wextra -Werror -fstack-protector-strong -D_FORTIFY_SOURCE=2 -Wl,-z,relro,-z,now \
            -o /usr/local/bin/$name /opt/sandbox/$name.c || exit 1; \
    done

# Attacks the sandbox on the server, once. It has no website.
FROM base AS probe
COPY probe.sh /opt/probe.sh
EXPOSE 8080
CMD ["/opt/probe.sh"]

FROM base AS site
WORKDIR /app
COPY server ./server
RUN taskset -c 0,1 kraken build --release server/main.kr -o kraken-site && rm -r server
COPY site ./site
COPY docs ./docs
COPY download ./download
# glibc gives a freed block of this size or more back to Linux at once. Without this line, each thread keeps some of them, and
# many visitors at once need up to twice the memory. The sandbox has its own environment, so no program of a visitor gets it.
ENV MALLOC_MMAP_THRESHOLD_=262144
ENV KRAKEN_HOST=0.0.0.0 \
    KRAKEN_DB_PATH=/var/lib/kraken-site/site.db \
    KRAKEN_BIN=/usr/local/bin/kraken \
    KRAKEN_DOWNLOAD_DIR=/app/download \
    KRAKEN_VISITOR_HEADER=x-forwarded-for \
    KRAKEN_SANDBOX=/usr/local/bin/ask-launcher
EXPOSE 8080
# Only the launcher runs as root, because only root can give each playground job a user of its own. It starts the
# website as a user without any rights.
CMD ["/usr/local/bin/launcher", "/app/kraken-site"]
