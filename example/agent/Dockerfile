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
        fuse3 \
        git \
        jq \
        postgresql-client \
        python3 \
        python3-boto3 \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /src/target/release/brevity /usr/local/bin/brevity
COPY example/crm.brevity /example/crm.brevity
COPY example/agent/run_demo.sh /example/run_demo.sh
RUN chmod 755 /example/run_demo.sh

WORKDIR /example
ENTRYPOINT ["/example/run_demo.sh"]
