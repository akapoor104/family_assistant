# syntax=docker/dockerfile:1
#
# The fa-server image: the server binary plus the built web app, and the
# fa-cli admin tool.
# Build from the repository root:
#   docker build -f deploy/Dockerfile -t family-assistant/fa-server:local .
#
# For a Raspberry Pi (ARM64), on the home server or any machine with buildx:
#   docker buildx build --platform linux/arm64 -f deploy/Dockerfile \
#       -t family-assistant/fa-server:local --output type=docker,dest=fa-server-arm64.tar .
# The web app and the Rust build run on the build machine's own architecture and
# cross-compile; only the short package install in the runtime stage runs under
# emulation (QEMU; see deploy/README.md section 12). The same file builds
# natively on the Pi too, only slowly.
#
# RUST_IMAGE must name the same toolchain as rust-toolchain.toml;
# deploy/smoke-test.sh checks this.

ARG RUST_IMAGE=rust:1.100.1-trixie
ARG NODE_IMAGE=node:24-trixie-slim
ARG RUNTIME_IMAGE=debian:trixie-slim

# --- Web app: static files ---------------------------------------------------
# The same files on every architecture, so always built natively.
FROM --platform=$BUILDPLATFORM ${NODE_IMAGE} AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

# --- Plugins: WebAssembly, the same on every architecture --------------------
# Built once on the build machine. The image carries them in /app/plugins with
# an index.json; nothing is installed until the admin runs
# `deploy/fa plugins install` (DECISIONS 920).
FROM --platform=$BUILDPLATFORM ${RUST_IMAGE} AS plugins
WORKDIR /src
RUN rustup target add wasm32-wasip2
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY plugins/ plugins/
COPY wit/ wit/
COPY schemas/ schemas/
COPY scripts/plugin-bundle.sh scripts/plugin-lib.sh scripts/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target-wasm \
    CARGO_TARGET_DIR=/src/target-wasm scripts/plugin-bundle.sh /out/plugins

# --- Server binary -----------------------------------------------------------
FROM --platform=$BUILDPLATFORM ${RUST_IMAGE} AS server
# Set by BuildKit: the architecture of the image being built, and of this machine.
ARG TARGETARCH
ARG BUILDARCH
# Parallel compile jobs, for example 2 when building on a Pi with 4 GB of memory;
# empty means one per CPU. (Not named CARGO_BUILD_JOBS: cargo would read an empty
# value of that as an error.)
ARG BUILD_JOBS=
WORKDIR /src
# The Rust target for TARGETARCH. When it is not this machine's architecture, add
# it to the toolchain, with a C cross-compiler for the crates that have C parts
# (SQLite, aws-lc); /cross.env tells cargo and those crates to use it.
RUN set -eu; \
    case "$TARGETARCH" in \
        amd64) triple=x86_64-unknown-linux-gnu; gnu=x86_64-linux-gnu; pkgs="gcc-x86-64-linux-gnu libc6-dev-amd64-cross" ;; \
        arm64) triple=aarch64-unknown-linux-gnu; gnu=aarch64-linux-gnu; pkgs="gcc-aarch64-linux-gnu libc6-dev-arm64-cross" ;; \
        *) echo "unsupported TARGETARCH '$TARGETARCH' (amd64 or arm64)" >&2; exit 1 ;; \
    esac; \
    echo "$triple" >/rust-target; \
    : >/cross.env; \
    if [ "$TARGETARCH" != "$BUILDARCH" ]; then \
        apt-get update; \
        apt-get install -y --no-install-recommends $pkgs; \
        rm -rf /var/lib/apt/lists/*; \
        rustup target add "$triple"; \
        upper=$(echo "$triple" | tr 'a-z-' 'A-Z_'); \
        lower=$(echo "$triple" | tr '-' '_'); \
        { echo "export CARGO_TARGET_${upper}_LINKER=$gnu-gcc"; \
          echo "export CC_${lower}=$gnu-gcc"; \
          echo "export AR_${lower}=$gnu-ar"; } >/cross.env; \
    fi
# rust-toolchain.toml is left out on purpose: the image already carries the
# pinned toolchain, and the file would make rustup fetch the wasm target too.
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
# Workspace members and contract files that crates read at build time.
COPY plugins/ plugins/
COPY wit/ wit/
COPY schemas/ schemas/
# --target is given even for a native build, so the binaries are always in
# target/<triple>/release.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eu; \
    . /cross.env; \
    triple=$(cat /rust-target); \
    cargo build --release --locked --target "$triple" \
        ${BUILD_JOBS:+--jobs "$BUILD_JOBS"} -p fa-server -p fa-cli; \
    install -D "target/$triple/release/fa-server" /out/fa-server; \
    install -D "target/$triple/release/fa-cli" /out/fa-cli

# --- Runtime -----------------------------------------------------------------
# For the target architecture: when that is not the build machine's, the RUN
# below runs under QEMU emulation (it only installs two packages).
FROM ${RUNTIME_IMAGE}
# Lets scripts/docker-tidy.sh find this project's images, and only these.
LABEL family-assistant.image=fa-server
# ca-certificates: TLS to Google uses the system roots.
# curl: the health check below.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o 10001 -g 10001 -m 700 /data

COPY --from=server /out/fa-server /usr/local/bin/fa-server
# Admin tool for setup, backup and restore; run through deploy/fa-cli.sh.
COPY --from=server /out/fa-cli /usr/local/bin/fa-cli
COPY --from=web /src/web/build /app/web
# Bundled plugins, read-only; `fa-cli plugin list` compares them with the host.
COPY --from=plugins /out/plugins /app/plugins

# Paths inside the container. FA_PUBLIC_URL and the rest come from Compose.
ENV FA_LISTEN=0.0.0.0:8080 \
    FA_DATA_DIR=/data \
    FA_WEB_DIR=/app/web \
    FA_PLUGIN_BUNDLE=/app/plugins \
    FA_MASTER_KEY_FILE=/run/secrets/master_key \
    RUST_LOG=info

USER 10001:10001
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
    CMD curl -fsS -o /dev/null http://127.0.0.1:8080/api/health || exit 1
ENTRYPOINT ["/usr/local/bin/fa-server"]
