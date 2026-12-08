#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")"
cargo build --release --locked --target wasm32-unknown-unknown
rm -rf dist
wasm-bindgen --target web --no-typescript --out-dir dist --out-name veilgate target/wasm32-unknown-unknown/release/veilgate-dashboard.wasm
cp index.html boot.js dist/
cp assets/* dist/
