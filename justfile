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
    # The browser talks to Vite on 5173, so its Origin must be the server public URL.
    cargo run -p ironpipe-cli -- serve --public-url http://localhost:5173 &
    bun run --bun --filter web dev

# Build the editor, then the binary that embeds it
build: install
    bun run --bun --filter web build
    cargo build --release --locked

# Run the Rust and web tests (Vitest/jsdom runs under Node 24)
test: install
    cargo test --workspace --all-features --locked
    bun run --filter web test

# Check formatting, lints, and types
lint: install
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
    bun run --bun --filter web lint
    bun run --bun --filter web typecheck

# Check documentation links, examples, templates, and generated reference
docs:
    cargo build -p ironpipe-cli --locked
    node docs/guide/check-docs.mjs

# Everything a change must pass
check: lint test docs
    bun run --bun --filter web build

# Run the browser tests against the real binary
e2e: build
    bun run --bun --filter e2e test
