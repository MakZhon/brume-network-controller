# Also find the optional per-user WSL toolchains described in the README.
export PATH := $(PATH):$(HOME)/.cargo/bin:$(HOME)/.local/node22/bin
CARGO_MANIFEST := --manifest-path controller/Cargo.toml

.PHONY: dev test lint build web-build

dev: web-build
	cargo run $(CARGO_MANIFEST) --locked --features dashboard

web-build:
	npm --prefix web run build

test:
	cargo test $(CARGO_MANIFEST) --locked
	npm --prefix web test

lint:
	cargo fmt $(CARGO_MANIFEST) --check
	cargo clippy $(CARGO_MANIFEST) --locked --all-targets -- -D warnings
	npm --prefix web run check

build: web-build
	cargo build $(CARGO_MANIFEST) --locked --release --features dashboard
