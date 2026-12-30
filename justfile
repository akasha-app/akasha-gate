# Run `nix develop` (or use direnv) first so every tool is on PATH.

set shell := ["bash", "-euo", "pipefail", "-c"]

# List the recipes.
default:
    @just --list

# Format every source.
fmt:
    cargo fmt --all
    nix fmt flake.nix

# Check formatting without changing files.
fmt-check:
    cargo fmt --all --check

# Lint with every warning as an error.
lint:
    cargo clippy --workspace --all-targets -- -D warnings
    cargo clippy --workspace --all-targets --all-features -- -D warnings

# Run the tests.
test:
    cargo test --workspace --all-features

# Stamp a copy of the manifests the way a release does, so a placeholder the
# release workflow would no longer find fails here, on every OS.
stamp-check:
    tmp=$(mktemp -d) && cp Cargo.toml Cargo.lock "$tmp" && perl scripts/stamp-version.pl 0.0.0-ci "$tmp"

# Build a release archive the way a release does, and try it.
package:
    bash scripts/package.sh v0.0.0-ci

# Build everything for macOS and pack its release archive without a Mac. Run it
# in `nix develop .#cross`. It starts nothing: the tests for macOS are run by
# `just ci` on a Mac.
darwin:
    cargo zigbuild --locked --workspace --all-targets --target aarch64-apple-darwin
    bash scripts/package.sh v0.0.0-ci aarch64-apple-darwin

# Everything CI runs.
ci: fmt-check lint test stamp-check package
