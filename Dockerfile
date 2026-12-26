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
# Stage 2: Native target architecture pure-static musl xcad-server builder
# Compiles 100% statically linked Linux binaries (0 DT_NEEDED, 0 glibc) with
# MIT-licensed mimalloc on x86_64/aarch64 so one binary runs natively across
# RHEL/Rocky/AlmaLinux 8+, CentOS 7+, Kylin V10, UOS, openEuler, Debian/Ubuntu,
# Alpine, and FROM scratch containers without OS package or GPL runtime deps.
# ---------------------------------------------------------------------------
FROM alpine:3.21 AS server-builder

ARG RUST_VERSION=1.100.0
ARG XCAD_GIT_SHA=unknown

ENV XCAD_GIT_SHA=${XCAD_GIT_SHA} \
    CARGO_HOME=/root/.cargo \
    RUSTUP_HOME=/root/.rustup \
    CFLAGS="-DMI_LIBC_MUSL=1" \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C target-feature=+crt-static" \
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C target-feature=+crt-static" \
    PATH="/root/.cargo/bin:${PATH}"

RUN apk add --no-cache \
      build-base clang cmake make perl pkgconf linux-headers \
      ca-certificates tzdata curl binutils

RUN curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs \
    | sh -s -- -y --profile minimal --default-toolchain "${RUST_VERSION}"

WORKDIR /src

COPY Cargo.toml Cargo.lock rust-toolchain.toml LICENSE ./
COPY crates ./crates
COPY assets ./assets

RUN set -eux; \
    ARCH="$(uname -m)"; \
    case "${ARCH}" in \
      x86_64)  MUSL_TARGET="x86_64-unknown-linux-musl" ;; \
      aarch64) MUSL_TARGET="aarch64-unknown-linux-musl" ;; \
      *) echo "Unsupported Alpine arch: ${ARCH}" >&2; exit 1 ;; \
    esac; \
    rustup target add "${MUSL_TARGET}" --toolchain "${RUST_VERSION}"; \
    cargo build --release --locked --target "${MUSL_TARGET}" -p xcad-server; \
    BIN="target/${MUSL_TARGET}/release/xcad-server"; \
    if readelf -d "${BIN}" 2>/dev/null | grep -q '(NEEDED)'; then \
      echo "ERROR: xcad-server has unexpected dynamic DT_NEEDED dependencies:" >&2; \
      readelf -d "${BIN}" >&2; \
      exit 1; \
    fi; \
    if readelf -l "${BIN}" 2>/dev/null | grep -q 'INTERP'; then \
      echo "ERROR: xcad-server requests a dynamic interpreter (PT_INTERP):" >&2; \
      readelf -l "${BIN}" >&2; \
      exit 1; \
    fi; \
    "${BIN}" --version; \
    mkdir -p /out /rootfs-base/app /rootfs-base/etc/ssl/certs /rootfs-base/usr/share /rootfs-base/tmp /rootfs-base/var/lib/xcad/data; \
    cp "${BIN}" /out/xcad-server; \
    chmod 0755 /out/xcad-server; \
    cp "${BIN}" /rootfs-base/app/xcad-server; \
    chmod 0755 /rootfs-base/app/xcad-server; \
    cp -R /src/assets /rootfs-base/app/assets; \
    cp /src/LICENSE /rootfs-base/app/LICENSE; \
    printf 'xcad:x:10001:10001:xCAD Server:/app:/sbin/nologin\n' > /rootfs-base/etc/passwd; \
    printf 'xcad:x:10001:\n' > /rootfs-base/etc/group; \
    cp /etc/ssl/certs/ca-certificates.crt /rootfs-base/etc/ssl/certs/ca-certificates.crt; \
    cp -R /usr/share/zoneinfo /rootfs-base/usr/share/zoneinfo; \
    chown -R 10001:10001 /rootfs-base/app /rootfs-base/var/lib/xcad; \
    chmod 0755 /rootfs-base/var/lib/xcad /rootfs-base/var/lib/xcad/data; \
    chmod 1777 /rootfs-base/tmp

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
# Stage 3: Zero-GPL / Zero-OS non-root FROM scratch production runtime image
# Contains ONLY the pure-static xcad-server binary, web-dist, open assets,
# compliance manifests, CA roots, tzdata, /tmp, and 1-line passwd/group.
# ---------------------------------------------------------------------------
FROM scratch AS runtime

WORKDIR /app

COPY --from=server-builder /rootfs-base /
COPY --from=web-wasm-builder --chown=10001:10001 /out/web-dist /app/web-dist
COPY --from=web-wasm-builder --chown=10001:10001 /out/legal/THIRD_PARTY_NOTICES.txt /app/THIRD_PARTY_NOTICES.txt
COPY --from=web-wasm-builder --chown=10001:10001 /out/legal/SBOM.cdx.json /app/SBOM.cdx.json

ENV XCAD_ADDR=0.0.0.0:8090 \
    XCAD_DATA_DIR=/var/lib/xcad/data \
    XCAD_STATIC_DIR=/app/web-dist \
    XCAD_ASSETS_DIR=/app/assets \
    XCAD_AUTH_MODE=open \
    XCAD_ALLOW_INSECURE_OPEN=1 \
    SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt \
    TZ=UTC

USER 10001:10001

EXPOSE 8090

HEALTHCHECK --interval=15s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/app/xcad-server", "--healthcheck"]

ENTRYPOINT ["/app/xcad-server"]
