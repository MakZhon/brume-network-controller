# Also find the optional per-user WSL toolchains described in the README.
export PATH := $(PATH):$(HOME)/.cargo/bin:$(HOME)/.local/node22/bin:$(HOME)/.local/bin
CARGO_MANIFEST := --manifest-path controller/Cargo.toml

.PHONY: dev lab internet manage brume test lint build web-build

manage: web-build
	BNC_MODE=manage-local cargo run $(CARGO_MANIFEST) --locked --features dashboard

dev: web-build
	BNC_MODE=mock cargo run $(CARGO_MANIFEST) --locked --features dashboard

lab: web-build
	BNC_MODE=lab cargo run $(CARGO_MANIFEST) --locked --features dashboard,lab

internet: web-build
	BNC_MODE=internet cargo run $(CARGO_MANIFEST) --locked --features dashboard

.PHONY: brume-live
brume-live: web-build
	CC_aarch64_unknown_linux_musl="$(CURDIR)/scripts/zig-cc" \
	AR_aarch64_unknown_linux_musl="$(CURDIR)/scripts/zig-ar" \
	cargo rustc $(CARGO_MANIFEST) --locked --release --features dashboard,probe-live --target aarch64-unknown-linux-musl \
		--target-dir controller/target/live --bin brume-controller -- -C linker=rust-lld
	grep -aq 'BNC_PROBE_LAN' controller/target/live/aarch64-unknown-linux-musl/release/brume-controller
	grep -aq '/api/v1/probe/start' controller/target/live/aarch64-unknown-linux-musl/release/brume-controller
	! grep -aEq 'probe-fixture|PRIVATE-PROBE-CHECK|sqlite3_open' controller/target/live/aarch64-unknown-linux-musl/release/brume-controller

brume: web-build
	CC_aarch64_unknown_linux_musl="$(CURDIR)/scripts/zig-cc" \
	AR_aarch64_unknown_linux_musl="$(CURDIR)/scripts/zig-ar" \
	cargo rustc $(CARGO_MANIFEST) --locked --release --features dashboard --target aarch64-unknown-linux-musl \
		--bin brume-controller -- -C linker=rust-lld

web-build:
	npm --prefix web run build

test:
	cargo test $(CARGO_MANIFEST) --locked --features lab
	npm --prefix web test

lint:
	cargo fmt $(CARGO_MANIFEST) --check
	cargo clippy $(CARGO_MANIFEST) --locked --features lab --all-targets -- -D warnings
	npm --prefix web run check

build: web-build
	cargo build $(CARGO_MANIFEST) --locked --release --features dashboard
