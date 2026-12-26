#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")"
cargo build --release --locked --target wasm32-unknown-unknown
rm -rf dist
wasm-bindgen --target web --no-typescript --remove-name-section \
    --out-dir dist --out-name veilgate target/wasm32-unknown-unknown/release/veilgate-dashboard.wasm
# Everything the page loads sits in a folder named after its contents, which
# the gateway lets browsers cache for good.
version=$(cat dist/veilgate_bg.wasm dist/veilgate.js boot.js style.css build.sh | sha256sum | cut -c1-16)
app="dist/app/$version"
mkdir -p "$app"
mv dist/veilgate.js dist/veilgate_bg.wasm dist/snippets "$app/"
cp boot.js style.css "$app/"
sed -E "s#/(boot\.js|style\.css)#/app/$version/\1#" index.html > dist/index.html
cp assets/favicon.svg assets/kiri-avatar.webp dist/
