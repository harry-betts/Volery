# Volery server image: server binary + web app + device downloads.
#   docker build -f deploy/Dockerfile -t volery .
#   docker run -d --restart unless-stopped -p 127.0.0.1:7878:7878 -v volery-data:/data volery
# Put TLS in front (see deploy/Caddyfile and deploy/docker-compose.yml).
#
# The image serves voleryd for Linux devices of its own CPU architecture
# (build it with `docker buildx build --platform linux/arm64 …` for an arm64
# server). That voleryd is statically linked (musl), so it runs on any Linux
# distribution, old or new. For devices of other platforms (macOS, Windows),
# the installers download voleryd from the GitHub release of the server's
# version; see docs/self-hosting.md, "Devices on other platforms".

# ASSETS=source (the default) compiles everything here. The release workflow
# has already compiled it all, so it passes ASSETS=prebuilt and a prebuilt/
# folder holding bin/, downloads/ and ui/.
ARG ASSETS=source

FROM rust:1-bookworm AS rust
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang && rm -rf /var/lib/apt/lists/*
RUN rustup target add wasm32-unknown-unknown && cargo install wasm-bindgen-cli --version 0.2.130 --locked
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo build --release --locked -p volery-server \
 && cargo build --release --locked -p volery-core-wasm --target wasm32-unknown-unknown \
 && wasm-bindgen --target web --out-dir /out/pkg target/wasm32-unknown-unknown/release/volery_core_wasm.wasm

# voleryd for devices: a static musl build, named the way install.sh asks for
# it (voleryd-linux-x86_64 / voleryd-linux-aarch64), with both installers
# and their checksums.
FROM rust:1-alpine AS device
RUN apk add --no-cache musl-dev cmake clang perl make linux-headers
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY deploy/install.sh deploy/install.ps1 /out/
RUN cargo build --release --locked -p voleryd \
 && case "$(uname -m)" in \
      x86_64|amd64) arch=x86_64 ;; \
      aarch64|arm64) arch=aarch64 ;; \
      *) echo "unsupported build architecture: $(uname -m)" >&2; exit 1 ;; \
    esac \
 && cp target/release/voleryd "/out/voleryd-linux-$arch" \
 && cd /out && sha256sum voleryd-* install.sh install.ps1 > SHA256SUMS

FROM node:22-bookworm AS ui
WORKDIR /src/ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci
COPY ui .
COPY crates/protocol/bindings /src/crates/protocol/bindings
COPY --from=rust /out/pkg src/core/pkg
RUN npm run build

FROM debian:bookworm-slim AS assets-source
COPY --from=rust /src/target/release/volery-server /assets/bin/
COPY --from=device /out/ /assets/downloads/
COPY --from=ui /src/ui/dist /assets/ui/

FROM debian:bookworm-slim AS assets-prebuilt
COPY prebuilt /assets/

FROM assets-${ASSETS} AS assets

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd --system --home /data volery && mkdir -p /data /srv/downloads && chown volery /data
COPY --from=assets /assets/bin/volery-server /usr/local/bin/
COPY --from=assets /assets/downloads/ /srv/downloads/
COPY --from=assets /assets/ui/ /srv/ui/
ENV VOLERY_LISTEN=0.0.0.0:7878 VOLERY_DB=/data/volery.db VOLERY_UI_DIR=/srv/ui VOLERY_DOWNLOADS_DIR=/srv/downloads
USER volery
VOLUME /data
EXPOSE 7878
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s CMD ["volery-server", "health"]
CMD ["volery-server"]
