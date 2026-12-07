# syntax=docker/dockerfile:1.7
#
# usequbit.app: one Next.js app serving the marketing site, the docs (/docs) and the dashboard, and
# proxying the dashboard's /api calls to the Qubit server. Build from the repository root (the
# dashboard's account creation is the vault's Rust code, compiled to WebAssembly from crates/):
#
#   docker build -f website/Dockerfile -t qubit-web .
#
# Next's standalone output on distroless Node, nonroot, read-only root filesystem friendly.

ARG RUST_VERSION=1

# crates/qubit-wasm -> website/src/dashboard/wasm (scripts/build-wasm.sh). Only the crates it needs:
# the app, UI and server crates are dropped from the workspace so they are never resolved.
FROM rust:${RUST_VERSION}-bookworm AS wasm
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

FROM node:24-bookworm-slim AS build
WORKDIR /src/website
COPY website/package.json website/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --no-audit --no-fund
COPY website/ ./
COPY --from=wasm /src/website/src/dashboard/wasm src/dashboard/wasm
ENV QUBIT_WASM_PREBUILT=1 NEXT_TELEMETRY_DISABLED=1
RUN npm run build

FROM gcr.io/distroless/nodejs24-debian12:nonroot
LABEL org.opencontainers.image.title="qubit-web" \
      org.opencontainers.image.description="usequbit.app: Qubit's website, docs and web dashboard" \
      org.opencontainers.image.source="https://github.com/loopyreviews/qubit" \
      org.opencontainers.image.url="https://usequbit.app" \
      org.opencontainers.image.licenses="MIT"
WORKDIR /srv
COPY --from=build /src/website/.next/standalone ./
ENV PORT=8080 HOSTNAME=0.0.0.0 NODE_ENV=production NEXT_TELEMETRY_DISABLED=1
EXPOSE 8080
USER 65532:65532
CMD ["server.js"]
