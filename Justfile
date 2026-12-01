# spyc build recipes. Install `just` (https://github.com/casey/just) to use.

# Default: fast dev build.
default: build

build:
    cargo build

run:
    cargo run

test:
    cargo test

clippy:
    cargo clippy --all-targets -- -D warnings

fmt:
    cargo fmt --all

# --- Static release builds -------------------------------------------------

# Linux x86_64, statically linked against musl.
build-linux-x86:
    rustup target add x86_64-unknown-linux-musl
    cargo build --release --target x86_64-unknown-linux-musl
    @echo "==> target/x86_64-unknown-linux-musl/release/spyc"

# Linux aarch64 (ARM64), statically linked against musl.
build-linux-arm:
    rustup target add aarch64-unknown-linux-musl
    cargo build --release --target aarch64-unknown-linux-musl
    @echo "==> target/aarch64-unknown-linux-musl/release/spyc"

# macOS Apple Silicon (aarch64). Intel Macs are not supported.
build-macos-arm:
    rustup target add aarch64-apple-darwin
    cargo build --release --target aarch64-apple-darwin
    @echo "==> target/aarch64-apple-darwin/release/spyc"

# Build everything Linux and macOS release artifacts.
release-all: build-linux-x86 build-linux-arm build-macos-arm
