#!/usr/bin/env sh
# Build the core with KATs compiled in, then run them under Node's WebAssembly engine.
set -eu
cd "$(dirname "$0")/.."
cargo build -q -p volery-core-wasm --features kat --target wasm32-unknown-unknown --release
out=target/wasm-kat
wasm-bindgen --target web --out-dir "$out" target/wasm32-unknown-unknown/release/volery_core_wasm.wasm
node scripts/wasm-kat.mjs "$PWD/$out"
