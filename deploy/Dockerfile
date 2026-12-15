# Volery server image: server binary + web app + device downloads.
#   docker build -f deploy/Dockerfile -t volery .
#   docker run -p 7878:7878 -v volery-data:/data volery
# Put TLS in front (see deploy/Caddyfile).

FROM rust:1-bookworm AS rust
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang && rm -rf /var/lib/apt/lists/*
RUN rustup target add wasm32-unknown-unknown && cargo install wasm-bindgen-cli --version 0.2.130 --locked
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo build --release -p volery-server -p voleryd \
 && cargo build --release -p volery-core-wasm --target wasm32-unknown-unknown \
 && wasm-bindgen --target web --out-dir /out/pkg target/wasm32-unknown-unknown/release/volery_core_wasm.wasm

FROM node:22-bookworm AS ui
WORKDIR /src/ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci
COPY ui .
COPY crates/protocol/bindings /src/crates/protocol/bindings
COPY --from=rust /out/pkg src/core/pkg
RUN npm run build

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd --system --home /data volery && mkdir -p /data /srv/downloads && chown volery /data
COPY --from=rust /src/target/release/volery-server /usr/local/bin/
COPY --from=rust /src/target/release/voleryd /srv/downloads/voleryd-linux-x86_64
COPY deploy/install.sh /srv/downloads/install.sh
COPY --from=ui /src/ui/dist /srv/ui
ENV VOLERY_LISTEN=0.0.0.0:7878 VOLERY_DB=/data/volery.db VOLERY_UI_DIR=/srv/ui VOLERY_DOWNLOADS_DIR=/srv/downloads
USER volery
VOLUME /data
EXPOSE 7878
CMD ["volery-server"]
