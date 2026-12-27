FROM rust:1-bookworm AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends protobuf-compiler cmake pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates

RUN cargo build --release -p brevityd

FROM pgvector/pgvector:pg16

RUN apt-get update \
    && apt-get install -y --no-install-recommends pgbackrest ca-certificates curl git \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -m -u 10001 -s /bin/sh brevity \
    && mkdir -p /var/lib/brevity/fs /var/lib/brevity/git /var/lib/brevity/recovery \
    && chown -R brevity:brevity /var/lib/brevity \
    && chmod 700 /var/lib/brevity/fs /var/lib/brevity/git /var/lib/brevity/recovery

COPY --from=builder /src/target/release/brevityd /usr/local/bin/brevityd

USER brevity
WORKDIR /var/lib/brevity

ENV BREVITY_BIND_ADDR=0.0.0.0:8080
ENV BREVITY_PGPROXY_BIND_ADDR=0.0.0.0:5433
ENV BREVITY_S3_GATEWAY_BIND_ADDR=0.0.0.0:9001
ENV BREVITY_FS_GRPC_BIND_ADDR=0.0.0.0:50051
ENV BREVITY_FS_ROOT=/var/lib/brevity/fs
ENV BREVITY_GIT_ROOT=/var/lib/brevity/git
ENV BREVITY_RECOVERY_DIR=/var/lib/brevity/recovery
ENV BREVITY_PG_BIN_DIR=/usr/lib/postgresql/16/bin

EXPOSE 8080 5433 9001 50051

ENTRYPOINT ["/usr/local/bin/brevityd"]
