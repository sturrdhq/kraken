# A one-off test of the playground sandbox on a real Pier server. Use
# scripts/pier-probe.sh, which puts the files in place. `kraken` is built
# beforehand, so that the server does not have to compile Rust.
FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends clang libc6-dev \
    && rm -rf /var/lib/apt/lists/*
COPY kraken-aarch64 kraken-x86_64 /opt/
COPY sandbox /opt/sandbox
COPY probe.sh /opt/probe.sh
RUN install -m 755 "/opt/kraken-$(uname -m)" /usr/local/bin/kraken \
    && clang -std=c11 -O2 -Wall -Wextra -Werror -o /usr/local/bin/sandbox /opt/sandbox/sandbox.c
EXPOSE 8080
CMD ["/opt/probe.sh"]
