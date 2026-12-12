#!/usr/bin/env bash
# 커밋 전 검사: fmt · clippy · 테스트 · CLI 종단
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --all -- --check
cargo clippy -q --all-targets -- -D warnings
cargo test -q
cargo build -q --release
scripts/e2e.sh
scripts/e2e-work.sh
