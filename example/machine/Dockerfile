FROM rust:1-bookworm AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends protobuf-compiler cmake pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

RUN cargo build --release -p brevity-cli

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        python3 \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /src/target/release/brevity /usr/local/bin/brevity
COPY example/machine/machine.toml /etc/brevity/machine.toml
COPY example/machine/start.sh /usr/local/bin/start-demo-machine.sh
RUN chmod 755 /usr/local/bin/start-demo-machine.sh

WORKDIR /tmp
ENTRYPOINT ["/usr/local/bin/start-demo-machine.sh"]
