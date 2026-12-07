# syntax=docker/dockerfile:1
#
# The fa-server image: the server binary plus the built web app, and the
# fa-cli admin tool.
# Build from the repository root:
#   docker build -f deploy/Dockerfile -t family-assistant/fa-server:local .
#
# RUST_IMAGE must name the same toolchain as rust-toolchain.toml;
# deploy/smoke-test.sh checks this.

ARG RUST_IMAGE=rust:1.100.1-trixie
ARG NODE_IMAGE=node:24-trixie-slim
ARG RUNTIME_IMAGE=debian:trixie-slim

# --- Web app: static files ---------------------------------------------------
FROM ${NODE_IMAGE} AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

# --- Server binary -----------------------------------------------------------
FROM ${RUST_IMAGE} AS server
WORKDIR /src
# rust-toolchain.toml is left out on purpose: the image already carries the
# pinned toolchain, and the file would make rustup fetch the wasm target too.
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
# Workspace members and contract files that crates read at build time.
COPY plugins/ plugins/
COPY wit/ wit/
COPY schemas/ schemas/
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p fa-server -p fa-cli \
    && install -D target/release/fa-server /out/fa-server \
    && install -D target/release/fa-cli /out/fa-cli

# --- Runtime -----------------------------------------------------------------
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

# Paths inside the container. FA_PUBLIC_URL and the rest come from Compose.
ENV FA_LISTEN=0.0.0.0:8080 \
    FA_DATA_DIR=/data \
    FA_WEB_DIR=/app/web \
    FA_MASTER_KEY_FILE=/run/secrets/master_key \
    RUST_LOG=info

USER 10001:10001
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
    CMD curl -fsS -o /dev/null http://127.0.0.1:8080/api/health || exit 1
ENTRYPOINT ["/usr/local/bin/fa-server"]
