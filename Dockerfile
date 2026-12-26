# syntax=docker/dockerfile:1.7

ARG RUST_VERSION=1.100.0
ARG BINARYEN_VERSION=version_133
ARG WASM_BINDGEN_VERSION=0.2.130

# ---------------------------------------------------------------------------
# Stage 1: Platform-independent WASM core + @xcad/web + @xcad/sdk UMD builder
# Runs natively on $BUILDPLATFORM to avoid QEMU overhead for JS/WASM builds.
# ---------------------------------------------------------------------------
FROM --platform=$BUILDPLATFORM node:24-bookworm-slim AS web-wasm-builder

ARG BUILDARCH
ARG RUST_VERSION=1.100.0
ARG BINARYEN_VERSION=version_133
ARG WASM_BINDGEN_VERSION=0.2.130

ENV CARGO_HOME=/root/.cargo \
    RUSTUP_HOME=/root/.rustup \
    PATH="/root/.cargo/bin:${PATH}"

RUN apt-get update \
    && apt-get install -y --no-install-recommends curl ca-certificates xz-utils build-essential \
    && rm -rf /var/lib/apt/lists/*

# Install pinned Rust toolchain + wasm32 target matching rust-toolchain.toml
RUN curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs \
    | sh -s -- -y --profile minimal --default-toolchain "${RUST_VERSION}" \
    && rustup target add wasm32-unknown-unknown --toolchain "${RUST_VERSION}"

# Install pinned Binaryen (wasm-opt) for $BUILDARCH
RUN set -eux; \
    case "${BUILDARCH}" in \
      amd64) BINARYEN_ARCH="x86_64-linux" ;; \
      arm64) BINARYEN_ARCH="aarch64-linux" ;; \
      *) echo "Unsupported BUILDARCH: ${BUILDARCH}" >&2; exit 1 ;; \
    esac; \
    ASSET="binaryen-${BINARYEN_VERSION}-${BINARYEN_ARCH}.tar.gz"; \
    curl -fsSL "https://github.com/WebAssembly/binaryen/releases/download/${BINARYEN_VERSION}/${ASSET}" -o "/tmp/${ASSET}"; \
    tar -xzf "/tmp/${ASSET}" -C /tmp; \
    install -m 0755 "/tmp/binaryen-${BINARYEN_VERSION}/bin/wasm-opt" /usr/local/bin/wasm-opt; \
    rm -rf "/tmp/${ASSET}" "/tmp/binaryen-${BINARYEN_VERSION}"; \
    wasm-opt --version

# Install pinned wasm-bindgen-cli matching Cargo.lock (use static musl binaries on both amd64 & arm64 so Debian bookworm glibc 2.36 never hits GLIBC_2.38 mismatch)
RUN set -eux; \
    case "${BUILDARCH}" in \
      amd64) WB_TRIPLE="x86_64-unknown-linux-musl" ;; \
      arm64) WB_TRIPLE="aarch64-unknown-linux-musl" ;; \
      *) echo "Unsupported BUILDARCH: ${BUILDARCH}" >&2; exit 1 ;; \
    esac; \
    WB_ASSET="wasm-bindgen-${WASM_BINDGEN_VERSION}-${WB_TRIPLE}.tar.gz"; \
    if curl -fsSL "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/${WASM_BINDGEN_VERSION}/${WB_ASSET}" -o "/tmp/${WB_ASSET}" \
      && tar -xzf "/tmp/${WB_ASSET}" -C /tmp \
      && "/tmp/wasm-bindgen-${WASM_BINDGEN_VERSION}-${WB_TRIPLE}/wasm-bindgen" --version; then \
      install -m 0755 "/tmp/wasm-bindgen-${WASM_BINDGEN_VERSION}-${WB_TRIPLE}/wasm-bindgen" /usr/local/bin/wasm-bindgen; \
      rm -rf "/tmp/${WB_ASSET}" "/tmp/wasm-bindgen-${WASM_BINDGEN_VERSION}-${WB_TRIPLE}"; \
    else \
      rm -rf "/tmp/${WB_ASSET}" "/tmp/wasm-bindgen-${WASM_BINDGEN_VERSION}-${WB_TRIPLE}"; \
      cargo install --locked wasm-bindgen-cli --version "${WASM_BINDGEN_VERSION}"; \
    fi; \
    wasm-bindgen --version

RUN corepack enable

WORKDIR /src

COPY LICENSE package.json pnpm-lock.yaml pnpm-workspace.yaml tsconfig.base.json rust-toolchain.toml Cargo.toml Cargo.lock ./
COPY packages/xcad-wasm-worker/package.json ./packages/xcad-wasm-worker/package.json
COPY packages/xcad-sdk/package.json ./packages/xcad-sdk/package.json
COPY packages/xcad-web/package.json ./packages/xcad-web/package.json

RUN mkdir -p .verify && : > .verify/setup_git_hooks.mjs && pnpm install --frozen-lockfile && rm -rf .verify

COPY crates ./crates
COPY packages ./packages
COPY scripts ./scripts
COPY assets ./assets

RUN cargo fetch --locked \
    && pnpm build:wasm \
    && pnpm -r build \
    && node scripts/generate-third-party-notices.mjs --out-dir /out/legal \
    && mkdir -p /out/web-dist/statics \
    && cp -R packages/xcad-web/dist/. /out/web-dist/ \
    && cp packages/xcad-sdk/dist/umd/XCadSDK.js /out/web-dist/statics/XCadSDK.js \
    && cp packages/xcad-sdk/dist/umd/XCadSDK.js.LEGAL.txt /out/web-dist/statics/XCadSDK.js.LEGAL.txt \
    && cp /out/legal/THIRD_PARTY_NOTICES.txt /out/web-dist/THIRD_PARTY_NOTICES.txt \
    && node -e '\
      const fs = require("node:fs"); \
      const path = require("node:path"); \
      const zlib = require("node:zlib"); \
      const exts = new Set([".js", ".mjs", ".css", ".wasm", ".svg", ".json"]); \
      function walk(dir) { \
        for (const e of fs.readdirSync(dir, { withFileTypes: true })) { \
          const p = path.join(dir, e.name); \
          if (e.isDirectory()) walk(p); \
          else if (e.isFile() && !e.name.endsWith(".gz") && exts.has(path.extname(e.name).toLowerCase())) { \
            fs.writeFileSync(p + ".gz", zlib.gzipSync(fs.readFileSync(p), { level: 9 })); \
          } \
        } \
      } \
      walk("/out/web-dist");'

# ---------------------------------------------------------------------------
# Stage 2: Native target architecture xcad-server Rust release builder
# Uses AlmaLinux 8 (glibc 2.28 + gcc-toolset-13) so exported bare-metal Linux
# binaries run on RHEL/Rocky/AlmaLinux 8+, Kylin V10, UOS, openEuler 20.03+,
# Debian 10+, and Ubuntu 20.04+ without GLIBC_2.29+ symbol dependencies.
# ---------------------------------------------------------------------------
FROM almalinux:8 AS server-builder

ARG RUST_VERSION=1.100.0
ARG XCAD_GIT_SHA=unknown

ENV XCAD_GIT_SHA=${XCAD_GIT_SHA} \
    CARGO_HOME=/root/.cargo \
    RUSTUP_HOME=/root/.rustup \
    CC=/opt/rh/gcc-toolset-13/root/usr/bin/gcc \
    CXX=/opt/rh/gcc-toolset-13/root/usr/bin/g++ \
    AR=/opt/rh/gcc-toolset-13/root/usr/bin/ar \
    PATH="/opt/rh/gcc-toolset-13/root/usr/bin:/root/.cargo/bin:${PATH}"

RUN dnf install -y --setopt=install_weak_deps=False \
      ca-certificates curl cmake make perl pkgconf-pkg-config gcc \
      gcc-toolset-13-gcc gcc-toolset-13-gcc-c++ gcc-toolset-13-binutils \
    && ln -sf /opt/rh/gcc-toolset-13/root/usr/bin/gcc /opt/rh/gcc-toolset-13/root/usr/bin/cc \
    && dnf clean all \
    && rm -rf /var/cache/dnf

RUN curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs \
    | sh -s -- -y --profile minimal --default-toolchain "${RUST_VERSION}"

WORKDIR /src

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
COPY assets ./assets

RUN cargo build --release --locked -p xcad-server \
    && mkdir -p /out \
    && cp target/release/xcad-server /out/xcad-server \
    && chmod 0755 /out/xcad-server

# ---------------------------------------------------------------------------
# Stage 2a: Server-only binary export stage (avoids duplicate web-wasm builds)
# ---------------------------------------------------------------------------
FROM scratch AS server-binary-export

COPY --from=server-builder /out/xcad-server /xcad-server

# ---------------------------------------------------------------------------
# Stage 2b: Binary & web-dist export stage for cross-OS local release builds
# ---------------------------------------------------------------------------
FROM scratch AS binary-export

COPY --from=server-builder /out/xcad-server /xcad-server
COPY --from=web-wasm-builder /out/web-dist /web-dist
COPY --from=web-wasm-builder /out/legal /legal

# ---------------------------------------------------------------------------
# Stage 3: Minimal non-root production runtime image
# ---------------------------------------------------------------------------
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 xcad \
    && useradd --uid 10001 --gid 10001 --no-create-home --shell /usr/sbin/nologin xcad \
    && mkdir -p /app /var/lib/xcad/data \
    && chown -R 10001:10001 /app /var/lib/xcad

WORKDIR /app

COPY --from=server-builder --chown=10001:10001 /out/xcad-server /app/xcad-server
COPY --from=web-wasm-builder --chown=10001:10001 /out/web-dist /app/web-dist
COPY --from=web-wasm-builder --chown=10001:10001 /out/legal/THIRD_PARTY_NOTICES.txt /app/THIRD_PARTY_NOTICES.txt
COPY --from=web-wasm-builder --chown=10001:10001 /out/legal/SBOM.cdx.json /app/SBOM.cdx.json
COPY --chown=10001:10001 assets /app/assets
COPY --chown=10001:10001 LICENSE /app/LICENSE

ENV XCAD_ADDR=0.0.0.0:8090 \
    XCAD_DATA_DIR=/var/lib/xcad/data \
    XCAD_STATIC_DIR=/app/web-dist \
    XCAD_ASSETS_DIR=/app/assets \
    XCAD_AUTH_MODE=open \
    XCAD_ALLOW_INSECURE_OPEN=1

USER 10001:10001

EXPOSE 8090

HEALTHCHECK --interval=15s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/app/xcad-server", "--healthcheck"]

ENTRYPOINT ["/app/xcad-server"]
