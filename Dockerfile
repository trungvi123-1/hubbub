# One small image with the server, the web app and the plugin sandbox inside a single executable.

FROM rust:1.101-slim-trixie AS build
# aws-lc-rs, which does the encryption, compiles some C.
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY rust-toolchain.toml Cargo.toml Cargo.lock ./
RUN rustup toolchain install
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo xtask web && \
    cargo build --release --locked -p hubbub-server && \
    cp target/release/hubbub-server /hubbub-server

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --home-dir /data --create-home hubbub
COPY --from=build /hubbub-server /usr/local/bin/hubbub-server
USER hubbub
WORKDIR /data
ENV HUBBUB_LISTEN=0.0.0.0:8080 HUBBUB_DATA_DIR=/data
VOLUME /data
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s CMD curl --fail --silent http://127.0.0.1:8080/readyz
CMD ["hubbub-server"]
