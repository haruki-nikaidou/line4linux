#!/usr/bin/env bash
# Runs every check CI and reviewers expect. Use inside the dev shell:
#   nix develop -c scripts/check.sh
set -euo pipefail

cd "$(dirname "$0")/.."

run() {
    printf '\n==> %s\n' "$*"
    "$@"
}

run cargo fmt --all --check
run cargo clippy --workspace --all-targets -- -D warnings
run cargo test --workspace
if [[ -d .sqlx ]]; then
    run cargo sqlx prepare --check --workspace
fi
printf '\n==> mdbook build docs\n'
mdbook_log=$(mdbook build docs 2>&1) || { printf '%s\n' "$mdbook_log"; exit 1; }
printf '%s\n' "$mdbook_log"
if grep -q 'WARN' <<<"$mdbook_log"; then
    echo 'mdbook printed warnings' >&2
    exit 1
fi
