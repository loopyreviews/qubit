# syntax=docker/dockerfile:1.7
#
# qubit-server image. Build from the repository root:
#
#   docker build -f deploy/docker/Dockerfile -t qubit-server .
#
# The final image is distroless (no shell, no package manager), runs as uid 65532 and only needs
# /data to be writable (SQLite). It works with a read-only root filesystem.

ARG RUST_VERSION=1

FROM rust:${RUST_VERSION}-bookworm AS builder
WORKDIR /src
# Only the crates the server needs: the app/UI crates (GPUI, macOS frameworks) are dropped from
# the workspace so they are never resolved or downloaded.
COPY Cargo.toml Cargo.lock ./
COPY crates/qubit-model crates/qubit-model
COPY crates/qubit-vault crates/qubit-vault
COPY crates/qubit-server crates/qubit-server
RUN sed -i -E '/"crates\/qubit-(ui|kube|ssh|app)"/d; /^qubit-(ui|kube|ssh) = /d' Cargo.toml
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --release -p qubit-server --bin qubit-server \
 && install -D -m 0755 target/release/qubit-server /out/qubit-server \
 && mkdir -p /out/data

FROM gcr.io/distroless/cc-debian12:nonroot
LABEL org.opencontainers.image.title="qubit-server" \
      org.opencontainers.image.description="Self-hostable, zero-knowledge sync server for the Qubit vault (orgs, SSH CA)" \
      org.opencontainers.image.source="https://github.com/loopyreviews/qubit" \
      org.opencontainers.image.url="https://usequbit.app" \
      org.opencontainers.image.licenses="MIT"
COPY --from=builder /out/qubit-server /usr/local/bin/qubit-server
COPY --from=builder --chown=65532:65532 /out/data /data
ENV QUBIT_LISTEN=0.0.0.0:8787 \
    QUBIT_METRICS_LISTEN=0.0.0.0:9787 \
    DATABASE_URL=sqlite:///data/qubit.db \
    RUST_LOG=info
USER 65532:65532
VOLUME ["/data"]
EXPOSE 8787 9787
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD ["/usr/local/bin/qubit-server", "healthcheck", "http://127.0.0.1:8787/healthz"]
ENTRYPOINT ["/usr/local/bin/qubit-server"]
CMD ["serve"]
