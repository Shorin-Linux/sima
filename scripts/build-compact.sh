#!/usr/bin/env bash
# Optional Linux x86-64 size build. Requires nightly + rust-src, clang and lld.
# Panic diagnostics and unwind metadata are omitted. Default release settings are untouched.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$(mktemp -d)"
trap 'rm -rf -- "$CARGO_TARGET_DIR"' EXIT
export RUSTFLAGS="-C linker=clang -C link-arg=-fuse-ld=lld -C link-arg=-Wl,--icf=safe,-z,pack-relative-relocs,--build-id=none -C force-unwind-tables=no -Zlocation-detail=none -Zunstable-options -C panic=immediate-abort"
cargo +nightly build --offline --locked --release --target x86_64-unknown-linux-gnu -Zbuild-std=std,panic_abort -Zbuild-std-features=optimize_for_size
install -D -m 755 "$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release/sima" target/compact/sima
