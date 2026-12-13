# syntax=docker/dockerfile:1.7
#
# qubit-server image. Build from the repository root:
#
#   docker build -f deploy/docker/Dockerfile -t qubit-server .
#
# The final image is distroless (no shell, no package manager), runs as uid 65532 and only needs
# /data to be writable (SQLite). It works with a read-only root filesystem.
#
# It includes the web dashboard (website/src/dashboard, built standalone by Vite) at /usr/share/qubit/web (QUBIT_WEB_DIR), so a
# self-hosted server has first-run setup, email sign-in and the Server page with nothing else to
# run. The dashboard creates accounts with the vault's own Rust code compiled to WebAssembly
# (crates/qubit-wasm).

ARG RUST_VERSION=1

# crates/qubit-wasm -> website/src/dashboard/wasm (website/scripts/build-wasm.sh), as in
# website/Dockerfile. The output is the same on every architecture.
FROM --platform=$BUILDPLATFORM rust:${RUST_VERSION}-bookworm AS wasm
WORKDIR /src
RUN rustup target add wasm32-unknown-unknown
# Must match WASM_BINDGEN_VERSION in website/scripts/build-wasm.sh (and the crate's wasm-bindgen).
ARG WASM_BINDGEN_VERSION=0.2.130
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    cargo install --locked wasm-bindgen-cli --version "${WASM_BINDGEN_VERSION}"
COPY Cargo.toml Cargo.lock ./
COPY crates/qubit-model crates/qubit-model
COPY crates/qubit-vault crates/qubit-vault
COPY crates/qubit-wasm crates/qubit-wasm
COPY website/scripts/build-wasm.sh website/scripts/build-wasm.sh
RUN sed -i -E '/"crates\/qubit-(ui|kube|ssh|app|server|agent|cli|web)"/d; /^qubit-(ui|kube|ssh|agent) = /d' Cargo.toml
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    sh website/scripts/build-wasm.sh

# The dashboard: app.html and app-assets/ (Vite), plus the site's icons it links from the root.
FROM --platform=$BUILDPLATFORM node:24-bookworm-slim AS web
WORKDIR /src/website
COPY website/package.json website/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --no-audit --no-fund
COPY website/dashboard dashboard
COPY website/scripts scripts
COPY website/src/dashboard src/dashboard
COPY website/src/styles/account-menu.css src/styles/account-menu.css
COPY website/public public
COPY --from=wasm /src/website/src/dashboard/wasm src/dashboard/wasm
ENV QUBIT_WASM_PREBUILT=1
RUN npm run build:dashboard \
 && mkdir -p /out/web \
 && cp -r dist/app.html dist/app-assets /out/web/ \
 && cp public/favicon.ico public/favicon-32.png public/icon.svg public/apple-touch-icon.png /out/web/

FROM rust:${RUST_VERSION}-bookworm AS builder
WORKDIR /src
# Only the crates the server needs: the app/UI crates (GPUI, macOS frameworks) are dropped from
# the workspace so they are never resolved or downloaded.
COPY Cargo.toml Cargo.lock ./
COPY crates/qubit-model crates/qubit-model
COPY crates/qubit-vault crates/qubit-vault
COPY crates/qubit-server crates/qubit-server
RUN sed -i -E '/"crates\/qubit-(ui|kube|ssh|app|wasm|agent|cli|web)"/d; /^qubit-(ui|kube|ssh|agent) = /d' Cargo.toml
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
COPY --from=web /out/web /usr/share/qubit/web
ENV QUBIT_LISTEN=0.0.0.0:8787 \
    QUBIT_WEB_DIR=/usr/share/qubit/web \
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
