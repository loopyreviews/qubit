# syntax=docker/dockerfile:1.7
#
# qubit-app-web image: the Qubit app in a browser. Build from the repository root:
#
#   docker build -f deploy/docker/app-web.Dockerfile -t qubit-app-web .
#
# scripts/build-web.sh compiles crates/qubit-app to WebAssembly (gpui_web), and qubit-web
# (crates/qubit-web) serves it and runs its Kubernetes calls. The final image is distroless (no
# shell, no kubectl, helm or cloud CLIs), runs as uid 65532 and works with a read-only root
# filesystem. In a pod with no kubeconfig it uses the pod's ServiceAccount (an `in-cluster`
# context); elsewhere mount a kubeconfig and set KUBECONFIG.
#
#   docker run -p 8787:8787 -v ~/.kube/config:/kube/config:ro -e KUBECONFIG=/kube/config \
#     -e QUBIT_WEB_LOGIN_HEADER=x-forwarded-email qubit-app-web
#
# See website/src/content/docs/self-hosting/web-app.mdx.

ARG RUST_VERSION=1

# The browser build. Its output is the same on every architecture, so it runs once, natively.
FROM --platform=$BUILDPLATFORM rust:${RUST_VERSION}-bookworm AS wasm
ARG BUILDARCH
# Must match WASM_BINDGEN_VERSION in scripts/build-web.sh (and the crate's wasm-bindgen).
ARG WASM_BINDGEN_VERSION=0.2.130
ARG BINARYEN_VERSION=123
RUN apt-get update \
 && apt-get install -y --no-install-recommends brotli \
 && rm -rf /var/lib/apt/lists/*
RUN case "$BUILDARCH" in amd64) arch=x86_64 ;; arm64) arch=aarch64 ;; *) echo "no binaryen for $BUILDARCH" >&2; exit 1 ;; esac \
 && curl -fsSL "https://github.com/WebAssembly/binaryen/releases/download/version_${BINARYEN_VERSION}/binaryen-version_${BINARYEN_VERSION}-${arch}-linux.tar.gz" \
    | tar -xz -C /opt \
 && ln -s "/opt/binaryen-version_${BINARYEN_VERSION}/bin/wasm-opt" /usr/local/bin/wasm-opt \
 && wasm-opt --version
RUN rustup target add wasm32-unknown-unknown
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    cargo install --locked wasm-bindgen-cli --version "${WASM_BINDGEN_VERSION}"
WORKDIR /src
COPY Cargo.toml Cargo.lock VERSION ./
COPY .cargo .cargo
COPY vendor vendor
COPY assets assets
COPY crates crates
COPY website/public/apple-touch-icon.png website/public/apple-touch-icon.png
COPY scripts/build-web.sh scripts/build-web.sh
RUN grep -q "^WASM_BINDGEN_VERSION=${WASM_BINDGEN_VERSION}\$" scripts/build-web.sh \
 || { echo "WASM_BINDGEN_VERSION differs from scripts/build-web.sh" >&2; exit 1; }
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=qubit-app-web-wasm-target,target=/src/target,sharing=locked \
    sh scripts/build-web.sh /out/web

# qubit-web. Only qubit-kube and qubit-web stay in the workspace, so the app's crates (GPUI) are
# never resolved or downloaded.
FROM rust:${RUST_VERSION}-bookworm AS builder
ARG TARGETARCH
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/qubit-kube crates/qubit-kube
COPY crates/qubit-web crates/qubit-web
RUN sed -i -E '/"crates\/qubit-(ui|model|vault|ssh|server|app|wasm|agent|cli)"/d; /^(qubit-(ui|model|vault|ssh|agent)|gpui|gpui_platform) = /d' Cargo.toml
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=qubit-app-web-target-${TARGETARCH},target=/src/target,sharing=locked \
    CARGO_PROFILE_RELEASE_DEBUG=false CARGO_PROFILE_RELEASE_STRIP=symbols \
    cargo build --release -p qubit-web --bin qubit-web \
 && install -D -m 0755 target/release/qubit-web /out/qubit-web

FROM gcr.io/distroless/cc-debian12:nonroot
LABEL org.opencontainers.image.title="qubit-app-web" \
      org.opencontainers.image.description="The Qubit app in a browser: Kubernetes views served with the host's kubeconfig or the pod's ServiceAccount" \
      org.opencontainers.image.source="https://github.com/loopyreviews/qubit" \
      org.opencontainers.image.url="https://usequbit.app" \
      org.opencontainers.image.licenses="MIT"
COPY --from=builder /out/qubit-web /usr/local/bin/qubit-web
COPY --from=wasm /out/web /usr/share/qubit/app-web
ENV QUBIT_WEB_STATIC=/usr/share/qubit/app-web \
    QUBIT_WEB_LISTEN=0.0.0.0:8787
USER 65532:65532
EXPOSE 8787
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
  CMD ["/usr/local/bin/qubit-web", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/qubit-web"]
