#!/usr/bin/env bash
# 마일스톤 검증: 서식 → 린트 → 테스트. CLI는 규칙만/NER 포함, GUI는 AI 포함/제외 빌드를 모두 검사한다.
# 하나라도 실패하면 종료 코드 1.
set -euo pipefail
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
cd "$(dirname "$0")"
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features tailredact/ner -- -D warnings
cargo clippy -p tailredact-gui --all-targets --no-default-features -- -D warnings
cargo test --workspace
cargo test --workspace --features tailredact/ner
cargo test -p tailredact-gui --no-default-features
echo "검증 통과"
