set shell := ["bash", "-euo", "pipefail", "-c"]

# List the recipes
default:
    @just --list

# Install the web dependencies from the lockfile
install:
    bun install --frozen-lockfile

# Run the server and the editor's dev server
dev: install
    #!/usr/bin/env bash
    set -euo pipefail
    trap 'kill 0' EXIT
    cargo run -p ironpipe-cli -- serve &
    bun run --filter web dev

# Build the editor, then the binary that embeds it
build: install
    bun run --filter web build
    cargo build --release --locked

# Run the Rust and web tests
test: install
    cargo test --workspace --all-features --locked
    bun run --filter web test

# Check formatting, lints, and types
lint: install
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
    bun run --filter web lint
    bun run --filter web typecheck

# Everything a change must pass
check: lint test
    bun run --filter web build

# Run the browser tests against the real binary
e2e: build
    bun run --filter e2e test
