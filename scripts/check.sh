#!/bin/bash
# All interactions and network fixtures under this command use fictional mail.
# The desktop test uses an offscreen WebKit view. No real profile is ever opened.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
SUPERMAIL_PERF_GATE=1 SUPERMAIL_BENCH_MIXED=1 cargo run --locked --release --bin bench -- "${1:-20000}"
if [[ "$(uname -s)" == Darwin ]]; then
  cargo run --locked --release --bin supermail -- --smoke
fi
